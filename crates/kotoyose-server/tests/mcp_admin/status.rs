use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

async fn start(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, task)
}

#[tokio::test]
async fn prefixed_headers_work_in_named_draft_views_and_skip_move() {
    let fake = Arc::new(HttpFake::default());
    let (url, task) = start(Router::new().route("/", post(streamable)).with_state(fake)).await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = store(dir.path());
    secrets.set("token", "http-secret", None).unwrap();
    let definition =
        json!({"type":"http","url":url,"headers":{"Authorization":"Bearer secret:token"}});
    let (state, app) = app_with(
        vec![("remote", mcp(definition.clone()))],
        Some(secrets),
        None,
    );
    for path in ["/admin/config", "/admin/mcps"] {
        let (_, body) = call(&app, "GET", path, None, false).await;
        assert_eq!(
            body["mcps"]["remote"]["headers"]["Authorization"],
            "Bearer secret:token"
        );
        assert_eq!(
            body["mcp_values"]["remote"]["headers"]["Authorization"],
            json!({"kind":"secret","secret":"token","prefix":"Bearer","set":true,"masked":false})
        );
    }
    for (path, body) in [
        ("/admin/mcps/remote/check", None),
        ("/admin/mcps/check", Some(json!({"server":definition}))),
    ] {
        let (status, body) = call(&app, "POST", path, body, true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["ok"], true, "{body}");
        assert_eq!(body["tool_count"], 3);
        assert!(!body.to_string().contains("http-secret"));
    }
    let (_, body) = call(&app, "POST", "/admin/mcps/remote/move-secrets", None, true).await;
    assert_eq!(body["moved"], json!([]));
    let (status, _) = call(
        &app,
        "POST",
        "/admin/mcps/remote/move-secrets",
        Some(json!({"keys":[{"section":"headers","key":"Authorization"}]})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(state.config.read().await.mcps["remote"], mcp(definition));
    task.abort();
}

#[tokio::test]
async fn overview_classifies_caches_and_invalidates_crud() {
    let (url, task) = start(
        Router::new()
            .route("/ok", post(streamable))
            .with_state(Arc::new(HttpFake::default()))
            .route("/auth", post(|| async { StatusCode::UNAUTHORIZED }))
            .route("/forbidden", get(|| async { StatusCode::FORBIDDEN }))
            .route(
                "/rpc-auth",
                post(|| async {
                    axum::Json(
                        json!({"jsonrpc":"2.0","id":1,"error":{"code":-32001,"message":"denied"}}),
                    )
                }),
            )
            .route("/bad", post(|| async { StatusCode::INTERNAL_SERVER_ERROR })),
    )
    .await;
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let refused = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let (state, app) = app_with(
        vec![
            (
                "ok",
                mcp(
                    json!({"type":"http","url":format!("{url}/ok"),"headers":{"Authorization":"Bearer http-secret"}}),
                ),
            ),
            (
                "auth",
                mcp(json!({"type":"http","url":format!("{url}/auth")})),
            ),
            (
                "forbidden",
                mcp(json!({"type":"sse","url":format!("{url}/forbidden")})),
            ),
            (
                "rpc-auth",
                mcp(json!({"type":"http","url":format!("{url}/rpc-auth")})),
            ),
            (
                "bad",
                mcp(json!({"type":"http","url":format!("{url}/bad")})),
            ),
            ("refused", mcp(json!({"type":"http","url":refused}))),
            (
                "missing",
                mcp(
                    json!({"type":"http","url":url,"headers":{"Authorization":"Bearer secret:absent"}}),
                ),
            ),
        ],
        None,
        None,
    );
    let (_, initial) = call(&app, "GET", "/admin/mcps/status", None, false).await;
    assert_eq!(initial["checked_at"], Value::Null);
    assert_eq!(
        initial["items"]["ok"],
        json!({"state":"unknown","tools":null,"tool_count":null,"checked_at":null,"error":null,"transport":"http"})
    );
    assert_eq!(
        call(&app, "POST", "/admin/mcps/status/refresh", None, false)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    for (method, path) in [
        ("GET", "/admin/mcps/status"),
        ("POST", "/admin/mcps/status/refresh"),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let (status, checked) = call(&app, "POST", "/admin/mcps/status/refresh", None, true).await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    chrono::DateTime::parse_from_rfc3339(checked["checked_at"].as_str().unwrap()).unwrap();
    for (name, expected) in [
        ("ok", "connected"),
        ("auth", "auth_error"),
        ("forbidden", "auth_error"),
        ("rpc-auth", "auth_error"),
        ("bad", "error"),
        ("refused", "unreachable"),
        ("missing", "auth_error"),
    ] {
        assert_eq!(checked["items"][name]["state"], expected, "{checked}");
        chrono::DateTime::parse_from_rfc3339(
            checked["items"][name]["checked_at"].as_str().unwrap(),
        )
        .unwrap();
    }
    assert_eq!(checked["items"]["ok"]["tool_count"], 3);
    assert_eq!(checked["items"]["ok"]["error"], Value::Null);
    assert_eq!(
        checked["items"]["missing"]["error"],
        "missing secret 'absent'"
    );
    assert_eq!(checked["items"]["refused"]["tool_count"], Value::Null);
    assert!(!checked.to_string().contains("http-secret"));
    task.abort();
    assert_eq!(
        call(&app, "GET", "/admin/mcps/status", None, false).await.1,
        checked
    );
    // 空の選択は接続せず、未知名は更新前に拒否する。
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/mcps/status/refresh",
            Some(json!({"names":[]})),
            true
        )
        .await
        .1,
        checked
    );
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/mcps/status/refresh",
            Some(json!({"names":["ok","unknown"]})),
            true
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let definition = serde_json::to_value(&state.config.read().await.mcps["ok"]).unwrap();
    assert_eq!(
        call(&app, "PUT", "/admin/mcps/ok", Some(definition), true)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, "GET", "/admin/mcps/status", None, false).await.1["items"]["ok"]["state"],
        "unknown"
    );
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/mcps/auth/rename",
            Some(json!({"name":"renamed"})),
            true
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, renamed) = call(&app, "GET", "/admin/mcps/status", None, false).await;
    assert!(renamed["items"].get("auth").is_none());
    assert_eq!(renamed["items"]["renamed"]["state"], "unknown");
    assert_eq!(
        call(&app, "DELETE", "/admin/mcps/refused", None, true)
            .await
            .0,
        StatusCode::OK
    );
    assert!(
        call(&app, "GET", "/admin/mcps/status", None, false).await.1["items"]
            .get("refused")
            .is_none()
    );
    // 削除後に同名を作っても古い結果は復活しない。
    call(
        &app,
        "PUT",
        "/admin/mcps/refused",
        Some(json!({"type":"stdio","command":"sh"})),
        true,
    )
    .await;
    assert_eq!(
        call(&app, "GET", "/admin/mcps/status", None, false).await.1["items"]["refused"]["state"],
        "unknown"
    );
}

#[derive(Default)]
struct Concurrency {
    active: AtomicUsize,
    peak: AtomicUsize,
}

async fn slow(State(count): State<Arc<Concurrency>>) -> StatusCode {
    let active = count.active.fetch_add(1, Ordering::SeqCst) + 1;
    count.peak.fetch_max(active, Ordering::SeqCst);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    count.active.fetch_sub(1, Ordering::SeqCst);
    StatusCode::UNAUTHORIZED
}

#[tokio::test]
async fn refresh_concurrency_is_four_across_requests_and_stale_checks_do_not_repopulate() {
    let count = Arc::new(Concurrency::default());
    let (url, task) = start(
        Router::new()
            .route("/", post(slow))
            .with_state(count.clone()),
    )
    .await;
    let names: Vec<_> = (0..9).map(|i| format!("mcp-{i}")).collect();
    let definitions = names
        .iter()
        .map(|name| (name.as_str(), mcp(json!({"type":"http","url":url}))))
        .collect();
    let (_, app) = app_with(definitions, None, None);
    let refresh = tokio::spawn({
        let app = app.clone();
        async move { call(&app, "POST", "/admin/mcps/status/refresh", None, true).await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while count.peak.load(Ordering::SeqCst) < 4 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    call(
        &app,
        "PUT",
        "/admin/mcps/mcp-0",
        Some(json!({"type":"http","url":url})),
        true,
    )
    .await;
    refresh.await.unwrap();
    assert_eq!(
        call(&app, "GET", "/admin/mcps/status", None, false).await.1["items"]["mcp-0"]["state"],
        "unknown"
    );
    let (a, b) = tokio::join!(
        call(&app, "POST", "/admin/mcps/status/refresh", None, true),
        call(&app, "POST", "/admin/mcps/status/refresh", None, true)
    );
    assert_eq!(a.0, StatusCode::OK);
    assert_eq!(b.0, StatusCode::OK);
    assert_eq!(count.peak.load(Ordering::SeqCst), 4);
    task.abort();
}

#[tokio::test]
async fn stalled_http_check_is_unreachable() {
    let (url, task) = start(Router::new().route(
        "/",
        post(|| async {
            std::future::pending::<()>().await;
            StatusCode::OK
        }),
    ))
    .await;
    let (_, app) = app_with(
        vec![("slow", mcp(json!({"type":"http","url":url})))],
        None,
        None,
    );
    let (status, body) = call(&app, "POST", "/admin/mcps/status/refresh", None, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"]["slow"]["state"], "unreachable");
    assert_eq!(body["items"]["slow"]["error"], "timed out after 15s");
    task.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn stdio_refresh_reports_tool_count_and_missing_secrets() {
    let script = r#"read -r init
printf '{"jsonrpc":"2.0","id":1,"result":{}}\n'
read -r notify
read -r tools
printf '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo"}]}}\n'
cat > /dev/null"#;
    let dir = tempfile::tempdir().unwrap();
    let (_, app) = app_with(
        vec![
            (
                "local",
                mcp(json!({"type":"stdio","command":"sh","args":["-c",script]})),
            ),
            (
                "missing",
                mcp(json!({"type":"stdio","command":"sh","env":{"TOKEN":"secret:no-token"}})),
            ),
        ],
        Some(store(dir.path())),
        None,
    );
    let (_, body) = call(
        &app,
        "POST",
        "/admin/mcps/status/refresh",
        Some(json!({"names":["local","missing"]})),
        true,
    )
    .await;
    assert_eq!(body["items"]["local"]["state"], "connected");
    assert_eq!(body["items"]["local"]["tool_count"], 1);
    assert_eq!(body["items"]["local"]["transport"], "stdio");
    assert_eq!(body["items"]["missing"]["state"], "auth_error");
    assert_eq!(
        body["items"]["missing"]["error"],
        "missing secret 'no-token'"
    );
}
