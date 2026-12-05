use super::*;

async fn rewind_seed(state: &AppState, key: &str, owner: &str, model: &str, prompt: &str) -> i64 {
    let config = state.config.read().await;
    let alias = &config.aliases[model];
    let target = json!({"driver": config.connections[&alias.connection].driver, "model": alias.model, "cwd": alias.cwd});
    drop(config);
    let id = state
        .sessions
        .record_received(kotoyose_storage::InteractionRecord {
            conversation_key: Some(key.into()),
            api_key_name: Some(owner.into()),
            model: model.into(),
            prompt: prompt.into(),
            metadata: json!({"rewind_target": target}),
            ..Default::default()
        })
        .await
        .unwrap();
    state
        .sessions
        .record_live_completion_with_reference(
            id,
            "reply",
            None,
            None,
            kotoyose_storage::RuntimeCompletion {
                session_id: Some("source-runtime"),
                turn_ref: Some("rewind-point"),
            },
        )
        .await
        .unwrap();
    id
}

fn rewind_body(model: &str, id: i64) -> Value {
    json!({
        "model":model, "messages":[{"role":"user","content":"edited"}],
        "rewind":{"source_session":"rewind-source","before_interaction":id}
    })
}

fn rewind_turn(key: &str, model: &str, id: i64) -> Request<Body> {
    let mut turn = request(
        "POST",
        "/admin/chat/completions",
        rewind_body(model, id),
        None,
    );
    turn.headers_mut()
        .insert("x-conversation-key", key.parse().unwrap());
    turn
}

#[tokio::test]
async fn rewind_retries_native_once_and_preserves_only_kept_turns() {
    let (state, capture, app) = setup();
    rewind_seed(&state, "rewind-source", "admin", "fast", "kept").await;
    let cut = rewind_seed(&state, "rewind-source", "admin", "fast", "discarded").await;
    let foreign = rewind_seed(&state, "unrelated", "other-owner", "fast", "private").await;
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    assert_eq!(
        send(
            &app,
            request(
                "POST",
                "/v1/chat/completions",
                rewind_body("fast", cut),
                Some(&token)
            )
        )
        .await
        .0,
        StatusCode::OK
    );
    {
        let mut requests = capture.0.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].fork_from.is_none());
        assert!(requests[0].system_prompt.is_none());
        requests.clear();
    }
    assert_eq!(
        send(&app, rewind_turn("fork", "fast", foreign)).await.0,
        StatusCode::BAD_REQUEST
    );
    let (status, body) = send(&app, rewind_turn("fork", "fast", cut)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        send(&app, rewind_turn("fork", "fast", cut)).await.0,
        StatusCode::BAD_REQUEST
    );
    {
        let requests = capture.0.lock().unwrap();
        assert_eq!(requests.len(), 2);
        let fork = requests[0].fork_from.as_ref().unwrap();
        assert_eq!(
            (&*fork.session_id, &*fork.at),
            ("source-runtime", "rewind-point")
        );
        assert!(requests[1].fork_from.is_none());
        assert!(requests[1].resume_session_id.is_none());
        let context = requests[1].system_prompt.as_deref().unwrap();
        assert!(context.contains("kept") && !context.contains("discarded"));
    }
    let (status, detail) = send(
        &app,
        request("GET", "/admin/sessions/fork", Value::Null, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["handoff"]["kind"], "rewind");
    assert_eq!(detail["handoff"]["mode"], "handoff");
    assert_eq!(detail["rewind_context"].as_array().unwrap().len(), 1);
    assert_eq!(
        send(
            &app,
            request("DELETE", "/admin/sessions/fork", Value::Null, None)
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert!(
        state
            .sessions
            .handoff("fork", "admin")
            .await
            .unwrap()
            .is_none()
    );
    let (_, original) = send(
        &app,
        request("GET", "/admin/sessions/rewind-source", Value::Null, None),
    )
    .await;
    assert_eq!(original["turns"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn rewind_openai_reconstructs_history_and_keeps_it_on_follow_up() {
    let (_, capture, _) = setup();
    let state = AppState::with_drivers(
        ConfigV2::from_yaml_str(
            &YAML
                .replace("driver: claude", "driver: openai")
                .replace("claude/", "openai/")
                .replace(
                    "kind: subscription",
                    "kind: local_llm, base_url: 'https://example.test'",
                ),
        )
        .unwrap(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        HashMap::from([("cli".into(), capture.clone() as Arc<dyn AgentDriver>)]),
    );
    let app = build_router(state.clone());
    rewind_seed(&state, "rewind-source", "admin", "fast", "kept").await;
    let cut = rewind_seed(&state, "rewind-source", "admin", "fast", "discarded").await;
    state
        .sessions
        .record_received(kotoyose_storage::InteractionRecord {
            conversation_key: Some("rewind-source".into()),
            api_key_name: Some("admin".into()),
            runtime_session_id: Some("different-group".into()),
            prompt: "separate group".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let mut multiple = rewind_body("fast", cut);
    multiple["messages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"user","content":"duplicate"}));
    assert_eq!(
        send(
            &app,
            request("POST", "/admin/chat/completions", multiple, None)
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (status, body) = send(&app, rewind_turn("branch", "fast", cut)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        state
            .sessions
            .handoff("branch", "admin")
            .await
            .unwrap()
            .unwrap()
            .mode,
        kotoyose_storage::ForkMode::Native
    );
    for source in [
        "/admin/sessions/rewind-source?runtime_session_id=source-runtime",
        "/admin/sessions/rewind-source",
    ] {
        assert_eq!(
            send(&app, request("DELETE", source, Value::Null, None))
                .await
                .0,
            StatusCode::NO_CONTENT
        );
        let (status, detail) = send(
            &app,
            request("GET", "/admin/sessions/branch", Value::Null, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(detail["rewind_context"][0]["prompt"], "kept");
        if source.contains('?') {
            let (_, remaining) = send(
                &app,
                request("GET", "/admin/sessions/rewind-source", Value::Null, None),
            )
            .await;
            assert_eq!(remaining["turns"][0]["prompt"], "separate group");
        }
    }
    let mut duplicated = request(
        "POST",
        "/admin/chat/completions",
        json!({
            "model":"fast","messages":[{"role":"user","content":"kept"},{"role":"user","content":"follow up"}]
        }),
        None,
    );
    duplicated
        .headers_mut()
        .insert("x-conversation-key", "branch".parse().unwrap());
    assert_eq!(send(&app, duplicated).await.0, StatusCode::BAD_REQUEST);
    let mut follow = request(
        "POST",
        "/admin/chat/completions",
        json!({
            "model":"fast","messages":[{"role":"user","content":"follow up"}]
        }),
        None,
    );
    follow
        .headers_mut()
        .insert("x-conversation-key", "branch".parse().unwrap());
    assert_eq!(send(&app, follow).await.0, StatusCode::OK);
    let requests = capture.0.lock().unwrap();
    assert_eq!(
        serde_json::to_value(&requests[0].messages).unwrap(),
        json!([
            {"role":"user","content":"kept"},{"role":"assistant","content":"reply"},{"role":"user","content":"edited"}
        ])
    );
    assert_eq!(
        serde_json::to_value(&requests[1].messages).unwrap(),
        json!([
            {"role":"user","content":"kept"},{"role":"assistant","content":"reply"},{"role":"user","content":"edited"},
            {"role":"assistant","content":"hello"},{"role":"user","content":"follow up"}
        ])
    );
}

#[tokio::test]
async fn rewind_on_old_child_carries_context_without_resuming_the_source() {
    use kotoyose_domain::Placement;
    let mut config = ConfigV2::from_yaml_str(YAML).unwrap();
    let place = Placement::Child("legacy".into());
    config.connections.get_mut("cli").unwrap().on = place.clone();
    config.aliases.get_mut("fast").unwrap().place = place;
    let state = AppState::with_drivers(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        HashMap::new(),
    );
    let app = build_router(state.clone());
    rewind_seed(&state, "rewind-source", "admin", "fast", "kept").await;
    let cut = rewind_seed(&state, "rewind-source", "admin", "fast", "discarded").await;
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    state
        .child_hub
        .register_child_with_info("legacy", tx, Some(Default::default()));
    let hub = state.child_hub.clone();
    let child = async {
        let start = rx.recv().await.unwrap();
        assert_eq!(start.kind, "turn");
        assert!(start.payload.get("fork_from").is_none());
        assert!(start.payload["resume_session_id"].is_null());
        let prompts = start.payload["prompts"].to_string();
        assert!(prompts.contains("kept") && !prompts.contains("discarded"));
        hub.handle_incoming_frame(
            "legacy",
            kotoyose_protocol::Frame {
                stream: start.stream,
                kind: "done".into(),
                payload: json!({"runtime_session_id":"forked"}),
            },
        )
        .await
        .unwrap();
    };
    let ((status, body), ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(send(&app, rewind_turn("branch", "fast", cut)), child)
    })
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        state
            .sessions
            .handoff("branch", "admin")
            .await
            .unwrap()
            .unwrap()
            .mode,
        kotoyose_storage::ForkMode::Handoff
    );
}

#[tokio::test]
async fn rewind_empty_prefix_and_chained_cut_keep_the_selected_owner_history() {
    let (state, capture, app) = setup();
    let first = rewind_seed(&state, "rewind-source", "admin", "fast", "kept").await;
    let (_, token) = state
        .api_keys
        .create("other-owner", Some("caller"))
        .await
        .unwrap();
    rewind_seed(
        &state,
        "rewind-source",
        "other-owner",
        "fast",
        "other owner's text",
    )
    .await;
    let cut = rewind_seed(&state, "rewind-source", "admin", "fast", "discarded").await;
    assert_eq!(
        send(&app, rewind_turn("empty-branch", "fast", first))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        send(&app, rewind_turn("branch", "fast", cut)).await.0,
        StatusCode::OK
    );
    let detail = state
        .sessions
        .get_session_detail("branch", None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap();
    let mut chained = request(
        "POST",
        "/admin/chat/completions",
        json!({
            "model":"fast","rewind":{"source_session":"branch","before_interaction":detail.interactions[0].id},
            "messages":[{"role":"user","content":"chained edit"}]
        }),
        None,
    );
    chained
        .headers_mut()
        .insert("x-conversation-key", "chain".parse().unwrap());
    assert_eq!(send(&app, chained).await.0, StatusCode::OK);
    let (_, body) = send(
        &app,
        request("GET", "/admin/sessions/chain", Value::Null, None),
    )
    .await;
    assert_eq!(body["rewind_context"].as_array().unwrap().len(), 1);
    assert_eq!(body["rewind_context"][0]["prompt"], "kept");
    let (_, empty) = send(
        &app,
        request("GET", "/admin/sessions/empty-branch", Value::Null, None),
    )
    .await;
    assert_eq!(empty["handoff"]["turns_total"], 0);
    assert_eq!(empty["handoff"]["mode"], "native");
    let requests = capture.0.lock().unwrap();
    assert!(requests[0].fork_from.is_none());
    assert!(requests[0].system_prompt.is_none());
    assert!(requests.iter().all(|request| {
        !request
            .system_prompt
            .as_deref()
            .unwrap_or_default()
            .contains("other owner's text")
    }));
    drop(token);
}

fn test_app(
    config: ConfigV2,
    drivers: HashMap<String, Arc<dyn AgentDriver>>,
) -> (Arc<AppState>, Router) {
    let state = AppState::with_drivers(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    );
    let app = build_router(state.clone());
    (state, app)
}

#[tokio::test]
async fn rewind_compares_last_kept_driver_and_cwd_and_falls_back_after_codex_failure() {
    use kotoyose_domain::Driver;
    let mut config = ConfigV2::from_yaml_str(YAML).unwrap();
    let mut codex = config.connections["cli"].clone();
    codex.driver = Driver::Codex;
    config.connections.insert("codex".into(), codex);
    let mut alias = config.aliases["fast"].clone();
    alias.connection = "codex".into();
    config.aliases.insert("code".into(), alias);
    let capture = Arc::new(Capture::default());
    let (state, app) = test_app(
        config,
        HashMap::from([
            ("cli".into(), capture.clone() as Arc<dyn AgentDriver>),
            ("codex".into(), capture.clone() as Arc<dyn AgentDriver>),
        ]),
    );
    rewind_seed(&state, "rewind-source", "admin", "code", "kept by Codex").await;
    let cut = rewind_seed(&state, "rewind-source", "admin", "fast", "discarded Claude").await;
    assert_eq!(
        send(&app, rewind_turn("claude-carry", "fast", cut)).await.0,
        StatusCode::OK
    );
    assert_eq!(
        send(&app, rewind_turn("codex-retry", "code", cut)).await.0,
        StatusCode::OK
    );
    let cwd = tempfile::tempdir().unwrap();
    {
        let mut config = state.config.write().await;
        config.aliases.get_mut("code").unwrap().cwd =
            Some(cwd.path().to_string_lossy().into_owned());
    }
    assert_eq!(
        send(&app, rewind_turn("different-cwd", "code", cut))
            .await
            .0,
        StatusCode::OK
    );
    let requests = capture.0.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert!(requests[0].fork_from.is_none());
    assert!(requests[0].resume_session_id.is_none());
    assert_eq!(requests[1].fork_from.as_ref().unwrap().at, "rewind-point");
    assert!(requests[2].fork_from.is_none());
    assert!(
        requests[2]
            .system_prompt
            .as_deref()
            .unwrap()
            .contains("kept by Codex")
    );
    assert!(requests[3].fork_from.is_none());
    assert!(
        requests[3]
            .system_prompt
            .as_deref()
            .unwrap()
            .contains("kept by Codex")
    );
}

async fn receive_turn(
    rx: &mut tokio::sync::mpsc::Receiver<kotoyose_protocol::Frame>,
) -> kotoyose_protocol::Frame {
    loop {
        let frame = rx.recv().await.unwrap();
        if frame.kind == "turn" {
            return frame;
        }
    }
}

#[tokio::test]
async fn rewind_stop_then_refork_on_child_and_capture_runtime_turn_reference() {
    let mut config = ConfigV2::from_yaml_str(YAML).unwrap();
    let place = kotoyose_domain::Placement::Child("modern".into());
    config.connections.get_mut("cli").unwrap().on = place.clone();
    config.aliases.get_mut("fast").unwrap().place = place;
    let (state, app) = test_app(config, HashMap::new());
    rewind_seed(&state, "rewind-source", "admin", "fast", "kept").await;
    let cut = rewind_seed(&state, "rewind-source", "admin", "fast", "discarded").await;
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    state.child_hub.register_child_with_info(
        "modern",
        tx,
        Some(kotoyose_server::child_hub::ChildHelloInfo {
            features: vec![kotoyose_protocol::rewind::FEATURE.into()],
            ..Default::default()
        }),
    );
    let result = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        let mut turn = rewind_turn("branch", "fast", cut);
        turn.headers_mut().insert("x-kotoyose-detach", "1".parse().unwrap());
        let response = app.clone().oneshot(turn).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let turn_id = response.headers()["x-kotoyose-turn-id"].to_str().unwrap().to_owned();
        let mut body = response.into_body();
        let start = receive_turn(&mut rx).await;
        let wire = kotoyose_protocol::encode_frame(start.stream, &start.kind, &start.payload).unwrap();
        let start = kotoyose_protocol::decode_host_frame(&wire).unwrap();
        let fork = json!({"session_id":"source-runtime","at":"rewind-point"});
        assert_eq!(start.payload["fork_from"], fork);
        assert!(start.payload["resume_session_id"].is_null());
        state.child_hub.handle_incoming_frame("modern", kotoyose_protocol::Frame {
            stream:start.stream, kind:"delta".into(), payload:json!({"text":"partial output".repeat(30)}),
        }).await.unwrap();
        loop {
            let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
            if String::from_utf8_lossy(&frame).contains("partial output") { break; }
        }
        let response = app.clone().oneshot(request("POST", &format!("/admin/chat/turns/{turn_id}/cancel"), Value::Null, None)).await.unwrap();
        assert!(response.status().is_success());
        body.collect().await.unwrap();

        for (expected_fork, expected_resume) in [(fork, Value::Null), (Value::Null, json!("branch-session"))] {
            let mut follow = request("POST", "/admin/chat/completions", json!({
                "model":"fast","messages":[{"role":"user","content":"continue"}]
            }), None);
            follow.headers_mut().insert("x-conversation-key", "branch".parse().unwrap());
            let child = async {
                let start = receive_turn(&mut rx).await;
                assert_eq!(start.payload["fork_from"], expected_fork);
                assert_eq!(start.payload["resume_session_id"], expected_resume);
                let wire = kotoyose_protocol::encode_frame(start.stream, "result", &json!({
                    "text":"finished","runtime_session_id":"branch-session","runtime_turn_ref":"child-turn"
                })).unwrap();
                state.child_hub.handle_incoming_frame("modern", kotoyose_protocol::decode_frame(&wire).unwrap()).await.unwrap();
            };
            let ((status, _), ()) = tokio::join!(send(&app, follow), child);
            assert_eq!(status, StatusCode::OK);
        }
        let detail = state.sessions.get_session_detail("branch", None, None, Some("admin")).await.unwrap().unwrap();
        assert_eq!(detail.interactions.last().unwrap().runtime_turn_ref.as_deref(), Some("child-turn"));
    }).await;
    assert!(result.is_ok(), "Child rewind timed out");
}
