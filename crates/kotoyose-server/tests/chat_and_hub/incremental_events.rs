use super::*;

#[tokio::test]
async fn events_visible_before_turn_finishes() {
    check_running_events(StoragePool::memory()).await;
    if let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") {
        check_running_events(StoragePool::connect(Some(&url)).await.unwrap()).await;
    }
}

async fn check_running_events(pool: StoragePool) {
    let mut config = config();
    config.aliases.get_mut("hang").unwrap().model = "batch-hang".into();
    let state = AppState::with_drivers(
        config,
        None,
        pool,
        AdminAuthConfig::new("admin", None),
        None,
        HashMap::from([(
            "local".into(),
            Arc::new(Mock {
                approval: false,
                dropped: Arc::default(),
            }) as Arc<dyn AgentDriver>,
        )]),
    );
    let app = build_router(state.clone());
    let key = uuid::Uuid::new_v4().to_string();
    let mut req = chat("/admin/chat/completions", "hang", true, None);
    req.headers_mut()
        .insert("x-conversation-key", key.parse().unwrap());
    let response = send(&app, req).await;
    assert_eq!(response.status(), StatusCode::OK);
    let reader = tokio::spawn(response.into_body().collect());

    let (id, events) = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(detail) = state
                .sessions
                .get_session_detail(&key, None, None, Some("admin"))
                .await
                .unwrap()
            {
                let row = &detail.interactions[0];
                assert_eq!(row.status, "in_progress");
                let response = send(
                    &app,
                    request(
                        "GET",
                        &format!("/admin/interactions/{}/events?after_seq=0", row.id),
                        json!({}),
                        None,
                    ),
                )
                .await;
                assert_eq!(response.status(), StatusCode::OK);
                let body = json_body(response).await;
                let events = body["events"].as_array().unwrap();
                if events.len() >= 29 {
                    break (row.id, events.clone());
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("running turn events should be visible");
    assert!(!reader.is_finished());
    assert_eq!(
        events
            .iter()
            .map(|event| event["seq"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        (1..30).collect::<Vec<_>>()
    );

    reader.abort();
    let _ = reader.await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let row = state.sessions.find_by_id(id).await.unwrap().unwrap();
            if row.status == "failed" {
                assert_eq!(
                    row.error_message.as_deref(),
                    Some("turn cancelled or incomplete")
                );
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cancelled turn should be recorded");
}
