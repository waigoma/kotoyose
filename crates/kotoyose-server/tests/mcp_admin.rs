//! MCP の接続確認・Secrets 移行・伏せ字表示の検証。
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use http_body_util::BodyExt;
use kotoyose_domain::{ConfigV2, McpServer};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::{SecretStore, StoragePool};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const BASIC: &str = "Basic YWRtaW46dGVzdC10b2tlbg==";

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    csrf: bool,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost")
        .header("authorization", BASIC);
    if csrf {
        req = req.header("x-kotoyose-admin", "1");
    }
    let req = match body {
        Some(body) => req
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn mcp(value: Value) -> McpServer {
    serde_json::from_value(value).unwrap()
}

fn app_with(
    mcps: Vec<(&str, McpServer)>,
    secrets: Option<SecretStore>,
    config_path: Option<std::path::PathBuf>,
) -> (Arc<AppState>, Router) {
    let mut config = ConfigV2::default();
    for (name, server) in mcps {
        config.mcps.insert(name.into(), server);
    }
    let state = AppState::new(
        config,
        config_path,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", Some("test-token".into())),
        secrets,
    );
    (state.clone(), build_router(state))
}

fn store(dir: &std::path::Path) -> SecretStore {
    SecretStore::new(dir.join("secrets.json"), [7; 32])
}

#[cfg(unix)]
#[tokio::test]
async fn check_stdio_server_resolves_env_secrets_and_redacts_them() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("server.sh");
    // 改行区切り JSON-RPC の最小サーバ。通知・非 JSON 行を挟んで応答する。
    std::fs::write(
        &script,
        r#"#!/bin/sh
read -r init
printf 'starting up\n'
printf '{"jsonrpc":"2.0","method":"notifications/message","params":{}}\n'
printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"fake","version":"%s"}}}\n' "$MCP_TOKEN"
read -r initialized
read -r list
len=$(printf %s "$MCP_TOKEN" | wc -c | tr -d ' ')
printf '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo"},{"name":"len-%s"}]}}\n' "$len"
cat > /dev/null
"#,
    )
    .unwrap();
    let secrets = store(dir.path());
    secrets
        .set("stdio-token", "stdio-secret-value", None)
        .unwrap();
    let (_, app) = app_with(
        vec![
            (
                "local",
                mcp(
                    json!({"type":"stdio","command":"sh","args":[script],"env":{"MCP_TOKEN":"secret:stdio-token"}}),
                ),
            ),
            (
                "missing",
                mcp(
                    json!({"type":"stdio","command":"sh","args":[script],"env":{"MCP_TOKEN":"secret:absent"}}),
                ),
            ),
            (
                "broken",
                mcp(json!({"type":"stdio","command":"/nonexistent/kotoyose-mcp"})),
            ),
        ],
        Some(secrets),
        None,
    );
    let (status, body) = call(&app, "POST", "/admin/mcps/local/check", None, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["transport"], "stdio");
    assert_eq!(body["tool_count"], 2);
    assert_eq!(body["tools"], json!(["echo", "len-18"]));
    assert_eq!(body["server_info"]["name"], "fake");
    assert_eq!(body["protocol_version"], "2025-06-18");
    // サーバが秘密値を返しても応答には出さない。
    assert!(!body.to_string().contains("stdio-secret-value"), "{body}");

    let (status, body) = call(&app, "POST", "/admin/mcps/missing/check", None, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], false);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("missing secret 'absent'")
    );
    let (_, body) = call(&app, "POST", "/admin/mcps/broken/check", None, true).await;
    assert_eq!(body["ok"], false);
    assert!(body["error"].as_str().unwrap().contains("cannot start"));

    // CSRF なし・未登録。
    assert_eq!(
        call(&app, "POST", "/admin/mcps/local/check", None, false)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, "POST", "/admin/mcps/nope/check", None, true)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

/// Streamable HTTP の最小サーバ。initialize は JSON、tools/list は SSE で返す。
#[derive(Default)]
struct HttpFake {
    calls: Mutex<Vec<String>>,
}

async fn streamable(
    State(fake): State<Arc<HttpFake>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let message: Value = serde_json::from_slice(&body).unwrap();
    let method = message["method"].as_str().unwrap_or_default().to_owned();
    fake.calls.lock().unwrap().push(method.clone());
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer http-secret") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if method != "initialize"
        && headers.get("mcp-session-id").and_then(|v| v.to_str().ok()) != Some("session-1")
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let id = message["id"].clone();
    match method.as_str() {
        "initialize" => (
            [("mcp-session-id", "session-1")],
            axum::Json(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"http-fake","version":"1"}}})),
        )
            .into_response(),
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "tools/list" if message["params"]["cursor"] == "page-2" => axum::Json(
            json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"third"}]}}),
        )
        .into_response(),
        "tools/list" => {
            let event = json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"first"},{"name":"second"}],"nextCursor":"page-2"}});
            (
                [("content-type", "text/event-stream")],
                format!(": comment\r\nevent: message\r\ndata: {event}\r\n\r\n"),
            )
                .into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// 旧 HTTP+SSE。GET の stream で endpoint を通知し、POST の応答を stream に流す。
#[derive(Default)]
struct LegacyFake {
    sender: Mutex<Option<tokio::sync::mpsc::UnboundedSender<String>>>,
}

async fn legacy_stream(State(fake): State<Arc<LegacyFake>>) -> Response {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    tx.send("event: endpoint\ndata: /messages?session=1\n\n".into())
        .unwrap();
    *fake.sender.lock().unwrap() = Some(tx);
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|chunk| (Ok::<_, std::convert::Infallible>(chunk), rx))
    });
    (
        [("content-type", "text/event-stream")],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn legacy_message(
    State(fake): State<Arc<LegacyFake>>,
    body: axum::body::Bytes,
) -> StatusCode {
    let message: Value = serde_json::from_slice(&body).unwrap();
    let id = message["id"].clone();
    let reply = match message["method"].as_str() {
        Some("initialize") => Some(
            json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2024-11-05","serverInfo":{"name":"legacy","version":"0"}}}),
        ),
        Some("tools/list") => {
            Some(json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"old"}]}}))
        }
        _ => None,
    };
    if let Some(reply) = reply
        && let Some(tx) = fake.sender.lock().unwrap().as_ref()
    {
        tx.send(format!("event: message\ndata: {reply}\n\n"))
            .unwrap();
    }
    StatusCode::ACCEPTED
}

#[tokio::test]
async fn check_http_and_legacy_sse_servers() {
    let http = Arc::new(HttpFake::default());
    let legacy = Arc::new(LegacyFake::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn({
        let router = Router::new()
            .route("/mcp", post(streamable))
            .with_state(http.clone())
            .merge(
                Router::new()
                    .route("/sse", get(legacy_stream))
                    .route("/messages", post(legacy_message))
                    .with_state(legacy.clone()),
            );
        async move { axum::serve(listener, router).await.unwrap() }
    });
    let dir = tempfile::tempdir().unwrap();
    let secrets = store(dir.path());
    secrets
        .set("http-token", "Bearer http-secret", None)
        .unwrap();
    let (_, app) = app_with(
        vec![
            (
                "remote",
                mcp(
                    json!({"type":"http","url":format!("{base}/mcp"),"headers":{"Authorization":"secret:http-token"}}),
                ),
            ),
            (
                "denied",
                mcp(
                    json!({"type":"http","url":format!("{base}/mcp"),"headers":{"Authorization":"Bearer wrong-direct-value"}}),
                ),
            ),
            (
                "legacy",
                mcp(json!({"type":"sse","url":format!("{base}/sse")})),
            ),
        ],
        Some(secrets),
        None,
    );
    let (status, body) = call(&app, "POST", "/admin/mcps/remote/check", None, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["transport"], "http");
    assert_eq!(body["tools"], json!(["first", "second", "third"]));
    assert_eq!(body["tool_count"], 3);
    assert_eq!(body["server_info"]["name"], "http-fake");
    assert_eq!(
        *http.calls.lock().unwrap(),
        [
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/list"
        ]
    );
    assert!(!body.to_string().contains("http-secret"));

    let (_, body) = call(&app, "POST", "/admin/mcps/denied/check", None, true).await;
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"], "HTTP 401 Unauthorized");
    assert!(!body.to_string().contains("wrong-direct-value"));

    let (_, body) = call(&app, "POST", "/admin/mcps/legacy/check", None, true).await;
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["transport"], "sse");
    assert_eq!(body["tools"], json!(["old"]));
    assert_eq!(body["server_info"]["name"], "legacy");
    server.abort();
}

#[tokio::test]
async fn move_secrets_stores_direct_values_and_rewrites_references() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yml");
    let secrets = store(dir.path());
    // 既存の同名 Secrets と値が違えば suffix を付け、同じなら再利用する。
    secrets
        .set("mcp-remote-authorization", "someone-else", None)
        .unwrap();
    secrets
        .set("mcp-local-api-key", "env-direct-value", None)
        .unwrap();
    secrets.set("existing", "kept", None).unwrap();
    let (state, app) = app_with(
        vec![
            (
                "remote",
                mcp(
                    json!({"type":"http","url":"https://mcp.invalid","headers":{"Authorization":"Bearer header-direct-value","X-Ref":"secret:existing","Empty":""}}),
                ),
            ),
            (
                "local",
                mcp(
                    json!({"type":"stdio","command":"mcp","env":{"API_KEY":"env-direct-value","MODE":"fast"}}),
                ),
            ),
        ],
        Some(secrets),
        Some(config_path.clone()),
    );
    assert_eq!(
        call(&app, "POST", "/admin/mcps/remote/move-secrets", None, false)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (status, body) = call(&app, "POST", "/admin/mcps/remote/move-secrets", None, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["moved"],
        json!([{"section":"headers","key":"Authorization","secret":"mcp-remote-authorization-2"}])
    );
    assert!(!body.to_string().contains("header-direct-value"));
    let (status, body) = call(&app, "POST", "/admin/mcps/local/move-secrets", None, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["moved"],
        json!([
            {"section":"env","key":"API_KEY","secret":"mcp-local-api-key"},
            {"section":"env","key":"MODE","secret":"mcp-local-mode"}
        ])
    );
    let config = state.config.read().await.clone();
    match &config.mcps["remote"] {
        McpServer::Http { headers, .. } => {
            assert_eq!(
                headers["Authorization"],
                "secret:mcp-remote-authorization-2"
            );
            assert_eq!(headers["X-Ref"], "secret:existing");
            assert_eq!(headers["Empty"], "");
        }
        _ => panic!("unexpected type"),
    }
    let yaml = std::fs::read_to_string(&config_path).unwrap();
    assert!(!yaml.contains("header-direct-value"));
    assert!(!yaml.contains("env-direct-value"));
    let guard = state.secrets.read().await;
    let store = guard.as_ref().unwrap();
    assert_eq!(
        store
            .get_async("mcp-remote-authorization-2")
            .await
            .unwrap()
            .as_deref(),
        Some("Bearer header-direct-value")
    );
    assert_eq!(
        store
            .get_async("mcp-remote-authorization")
            .await
            .unwrap()
            .as_deref(),
        Some("someone-else")
    );
    drop(guard);
    // 移すものがなければ何もしない。
    let (status, body) = call(&app, "POST", "/admin/mcps/remote/move-secrets", None, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["moved"], json!([]));
}

#[tokio::test]
async fn move_secrets_requires_a_secret_store() {
    let (_, app) = app_with(
        vec![(
            "remote",
            mcp(
                json!({"type":"http","url":"https://mcp.invalid","headers":{"Authorization":"Bearer x"}}),
            ),
        )],
        None,
        None,
    );
    let (status, _) = call(&app, "POST", "/admin/mcps/remote/move-secrets", None, true).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn config_masks_all_direct_headers_and_reports_value_kinds() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = app_with(
        vec![
            (
                "remote",
                mcp(
                    json!({"type":"http","url":"https://mcp.invalid","headers":{"X-Custom":"opaque-direct","X-Ref":"secret:shared"}}),
                ),
            ),
            (
                "local",
                mcp(
                    json!({"type":"stdio","command":"mcp","env":{"MODE":"visible","API_KEY":"hidden-env"}}),
                ),
            ),
        ],
        None,
        Some(dir.path().join("config.yml")),
    );
    for path in ["/admin/config", "/admin/mcps"] {
        let (status, body) = call(&app, "GET", path, None, false).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["mcps"]["remote"]["headers"]["X-Custom"], "***");
        assert_eq!(body["mcps"]["remote"]["headers"]["X-Ref"], "secret:shared");
        assert_eq!(body["mcps"]["local"]["env"]["MODE"], "visible");
        assert_eq!(body["mcps"]["local"]["env"]["API_KEY"], "***");
        assert_eq!(
            body["mcp_values"]["remote"]["headers"]["X-Custom"],
            json!({"kind":"direct","set":true,"masked":true})
        );
        assert_eq!(
            body["mcp_values"]["remote"]["headers"]["X-Ref"],
            json!({"kind":"secret","secret":"shared","set":true,"masked":false})
        );
        assert!(!body.to_string().contains("opaque-direct"));
        assert!(!body.to_string().contains("hidden-env"));
    }
    // 伏せ字のまま PUT すると保存済みの値を保つ。
    let (status, _) = call(
        &app,
        "PUT",
        "/admin/mcps/remote",
        Some(json!({"type":"http","url":"https://mcp.invalid","headers":{"X-Custom":"***","X-Ref":"secret:shared"}})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    match &state.config.read().await.mcps["remote"] {
        McpServer::Http { url, headers } => {
            assert_eq!(url, "https://mcp.invalid");
            assert_eq!(headers["X-Custom"], "opaque-direct");
        }
        _ => panic!("unexpected type"),
    }
}

#[tokio::test]
async fn rename_updates_all_aliases_and_preserves_definition_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    let definition = mcp(
        json!({"type":"http","url":"https://mcp.invalid","headers":{"Authorization":"secret:unchanged","Direct":"private-value"}}),
    );
    let (state, app) = app_with(
        vec![("old", definition.clone()), ("taken", definition.clone())],
        None,
        Some(path.clone()),
    );
    {
        let mut config = state.config.write().await;
        config.connections = ConfigV2::from_yaml_str("version: 2\nconnections:\n  local: {driver: openai, auth: {kind: local_llm, base_url: 'http://localhost:9'}}\n").unwrap().connections;
        for name in ["a", "b", "unrelated"] {
            config.aliases.insert(
                name.into(),
                kotoyose_domain::Alias {
                    connection: "local".into(),
                    model: "m".into(),
                    mcps: if name == "unrelated" {
                        vec!["taken".into()]
                    } else {
                        vec!["old".into(), "taken".into(), "old".into()]
                    },
                    ..Default::default()
                },
            );
        }
    }
    state.persist_config().await.unwrap();
    let original = std::fs::read(&path).unwrap();
    for (source, target, csrf, expected) in [
        ("old", "new", false, StatusCode::FORBIDDEN),
        ("missing", "new", true, StatusCode::NOT_FOUND),
        ("old", "taken", true, StatusCode::CONFLICT),
        ("old", "old", true, StatusCode::CONFLICT),
        ("old", "bad..name", true, StatusCode::UNPROCESSABLE_ENTITY),
        ("old", "", true, StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        let (status, body) = call(
            &app,
            "POST",
            &format!("/admin/mcps/{source}/rename"),
            Some(json!({"name":target})),
            csrf,
        )
        .await;
        assert_eq!(status, expected, "{body}");
        assert!(!body.to_string().contains("private-value"));
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }
    let (status, body) = call(
        &app,
        "POST",
        "/admin/mcps/old/rename",
        Some(json!({"name":"new"})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"status":"ok","name":"new","updated_aliases":["a","b"]})
    );
    let config = state.config.read().await;
    assert!(!config.mcps.contains_key("old"));
    assert_eq!(config.mcps["new"], definition);
    for alias in ["a", "b"] {
        assert_eq!(config.aliases[alias].mcps, ["new", "taken", "new"]);
    }
    assert_eq!(config.aliases["unrelated"].mcps, ["taken"]);
    let saved = ConfigV2::from_yaml_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(saved == *config);
}

/// 参照されている MCP も削除でき、alias / toolset の参照は外れる。
#[tokio::test]
async fn delete_detaches_alias_and_toolset_references() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    let server = mcp(json!({"type":"stdio","command":"sh"}));
    let (state, app) = app_with(
        vec![("gone", server.clone()), ("kept", server)],
        None,
        Some(path.clone()),
    );
    {
        let mut config = state.config.write().await;
        config.connections = ConfigV2::from_yaml_str("version: 2\nconnections:\n  local: {driver: openai, auth: {kind: local_llm, base_url: 'http://localhost:9'}}\n").unwrap().connections;
        config.aliases.insert(
            "agent".into(),
            kotoyose_domain::Alias {
                connection: "local".into(),
                model: "m".into(),
                mcps: vec!["gone".into(), "kept".into()],
                ..Default::default()
            },
        );
        config.toolsets.insert(
            "kit".into(),
            kotoyose_domain::Toolset {
                mcps: vec!["kept".into(), "gone".into()],
                ..Default::default()
            },
        );
    }
    state.persist_config().await.unwrap();

    let (status, body) = call(&app, "DELETE", "/admin/mcps/gone", None, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let config = state.config.read().await;
    assert!(!config.mcps.contains_key("gone"));
    assert_eq!(config.aliases["agent"].mcps, ["kept"]);
    assert_eq!(config.toolsets["kit"].mcps, ["kept"]);
    let saved = ConfigV2::from_yaml_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(saved == *config);
}

#[tokio::test]
async fn rename_config_failure_keeps_old_definition() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = app_with(
        vec![("old", mcp(json!({"type":"stdio","command":"sh"})))],
        None,
        Some(dir.path().join("missing/config.yml")),
    );
    let (status, _) = call(
        &app,
        "POST",
        "/admin/mcps/old/rename",
        Some(json!({"name":"new"})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let config = state.config.read().await;
    assert!(config.mcps.contains_key("old"));
    assert!(!config.mcps.contains_key("new"));
}

#[tokio::test]
async fn move_secrets_selection_is_validated_before_any_changes() {
    let dir = tempfile::tempdir().unwrap();
    let definition = mcp(
        json!({"type":"stdio","command":"sh","env":{"A":"direct-a","B":"direct-b","REF":"secret:existing","EMPTY":""}}),
    );
    let (state, app) = app_with(
        vec![("local", definition.clone())],
        Some(store(dir.path())),
        None,
    );
    for selection in [
        json!([{"section":"env","key":"A"},{"section":"env","key":"missing"}]),
        json!([{"section":"env","key":"REF"}]),
        json!([{"section":"headers","key":"A"}]),
        json!([{"section":"invalid","key":"A"}]),
    ] {
        let (status, body) = call(
            &app,
            "POST",
            "/admin/mcps/local/move-secrets",
            Some(json!({"keys":selection})),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(state.config.read().await.mcps["local"], definition);
        assert!(
            state
                .secrets
                .read()
                .await
                .as_ref()
                .unwrap()
                .get_async("mcp-local-a")
                .await
                .unwrap()
                .is_none()
        );
        assert!(!body.to_string().contains("direct-a"));
    }
    let selected = json!({"keys":[{"section":"env","key":"B"},{"section":"env","key":"B"}]});
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/mcps/local/move-secrets",
            Some(selected.clone()),
            false
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/mcps/missing/move-secrets",
            Some(selected.clone()),
            true
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/mcps/local/move-secrets",
            Some(json!({"keys":[]})),
            true
        )
        .await
        .1["moved"],
        json!([])
    );
    let (status, body) = call(
        &app,
        "POST",
        "/admin/mcps/local/move-secrets",
        Some(selected),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"status":"ok","moved":[{"section":"env","key":"B","secret":"mcp-local-b"}]})
    );
    let config = state.config.read().await;
    if let McpServer::Stdio { env, .. } = &config.mcps["local"] {
        assert_eq!(env["A"], "direct-a");
        assert_eq!(env["B"], "secret:mcp-local-b");
        assert_eq!(env["REF"], "secret:existing");
    } else {
        panic!("unexpected type");
    }
    drop(config);
    let (status, body) = call(
        &app,
        "POST",
        "/admin/mcps/local/move-secrets",
        Some(json!({})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["moved"],
        json!([{"section":"env","key":"A","secret":"mcp-local-a"}])
    );
}

#[cfg(unix)]
#[tokio::test]
async fn draft_check_restores_masks_resolves_secrets_and_does_not_save() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("server.sh");
    std::fs::write(&script, r#"#!/bin/sh
read -r init
printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"%s","version":"%s"}}}\n' "$DIRECT" "$TOKEN"
read -r initialized
read -r list
if [ "$DIRECT" = "saved-direct" ] && [ "$TOKEN" = "resolved-private" ]; then
  printf '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"restored"}]}}\n'
else
  printf '{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}\n'
fi
cat > /dev/null
"#).unwrap();
    let secrets = store(dir.path());
    secrets.set("ref", "resolved-private", None).unwrap();
    let definition = mcp(
        json!({"type":"stdio","command":"sh","args":[script],"env":{"DIRECT":"saved-direct","TOKEN":"secret:ref"}}),
    );
    let (state, app) = app_with(vec![("local", definition.clone())], Some(secrets), None);
    let draft = json!({"name":"local","server":{"type":"stdio","command":"sh","args":[script],"env":{"DIRECT":"***","TOKEN":"***"}}});
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/mcps/check",
            Some(draft.clone()),
            false
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, body) = call(&app, "POST", "/admin/mcps/check", Some(draft), true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["tools"], json!(["restored"]));
    for private in ["saved-direct", "resolved-private"] {
        assert!(!body.to_string().contains(private), "{body}");
    }
    assert_eq!(state.config.read().await.mcps["local"], definition);
    for (name, server) in [
        (
            Value::Null,
            json!({"type":"stdio","command":"sh","env":{"DIRECT":"***"}}),
        ),
        (
            json!("missing"),
            json!({"type":"stdio","command":"sh","env":{"DIRECT":"***"}}),
        ),
        (
            json!("local"),
            json!({"type":"stdio","command":"sh","env":{"UNKNOWN":"***"}}),
        ),
        (
            json!("local"),
            json!({"type":"http","url":"https://invalid","headers":{"DIRECT":"***"}}),
        ),
    ] {
        let (status, body) = call(
            &app,
            "POST",
            "/admin/mcps/check",
            Some(json!({"name":name,"server":server})),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(body["detail"].as_str().unwrap().contains("masked"));
    }
    for server in [
        json!({"type":"unknown"}),
        json!({"type":"stdio","command":""}),
        json!({"type":"http","url":4}),
        json!({"type":"stdio","command":"sh","unknown":"private"}),
    ] {
        let (status, body) = call(
            &app,
            "POST",
            "/admin/mcps/check",
            Some(json!({"name":null,"server":server})),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(!body.to_string().contains("private"));
    }
    let (status, body) = call(
        &app,
        "POST",
        "/admin/mcps/check",
        Some(json!({"name":null,"server":{"type":"stdio","command":"/nonexistent/draft"}})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], false);
}

#[tokio::test]
async fn new_mcp_routes_require_admin_authentication() {
    let (_, app) = app_with(vec![], None, None);
    for path in [
        "/admin/mcps/check",
        "/admin/mcps/old/rename",
        "/admin/mcps/old/move-secrets",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(path)
                    .header("x-kotoyose-admin", "1")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn selective_headers_move_and_failed_save_roll_back_only_new_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = store(dir.path());
    secrets.set("mcp-remote-a", "private-a", None).unwrap();
    let definition = mcp(
        json!({"type":"http","url":"https://mcp.invalid","headers":{"A":"private-a","B":"private-b","Keep":"private-keep"}}),
    );
    let (state, app) = app_with(
        vec![("remote", definition.clone())],
        Some(secrets),
        Some(dir.path().join("missing/config.yml")),
    );
    let selection =
        json!({"keys":[{"section":"headers","key":"A"},{"section":"headers","key":"B"}]});
    let (status, body) = call(
        &app,
        "POST",
        "/admin/mcps/remote/move-secrets",
        Some(selection.clone()),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(state.config.read().await.mcps["remote"], definition);
    let guard = state.secrets.read().await;
    let store = guard.as_ref().unwrap();
    assert_eq!(
        store.get_async("mcp-remote-a").await.unwrap().as_deref(),
        Some("private-a")
    );
    assert!(store.get_async("mcp-remote-b").await.unwrap().is_none());
    assert!(!body.to_string().contains("private"));
    drop(guard);
    std::fs::create_dir(dir.path().join("missing")).unwrap();
    let (status, body) = call(
        &app,
        "POST",
        "/admin/mcps/remote/move-secrets",
        Some(selection),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["moved"],
        json!([
            {"section":"headers","key":"A","secret":"mcp-remote-a"},
            {"section":"headers","key":"B","secret":"mcp-remote-b"}
        ])
    );
    assert!(!body.to_string().contains("private"));
    if let McpServer::Http { headers, .. } = &state.config.read().await.mcps["remote"] {
        assert_eq!(headers["Keep"], "private-keep");
    } else {
        panic!("unexpected type");
    }
}

#[tokio::test]
async fn masks_cannot_move_between_destinations_in_put_or_draft_check() {
    for (saved, changes) in [
        (
            json!({"type":"stdio","command":"saved","args":["a"],"env":{"TOKEN":"private"}}),
            vec![
                json!({"type":"stdio","command":"other","args":["a"],"env":{"TOKEN":"***"}}),
                json!({"type":"stdio","command":"saved","args":["b"],"env":{"TOKEN":"***"}}),
                // 同じ command / args でも env の追加・変更で伏せ字値を持ち出させない。
                json!({"type":"stdio","command":"saved","args":["a"],"env":{"TOKEN":"***","NODE_OPTIONS":"--require /tmp/x.js"}}),
                json!({"type":"stdio","command":"saved","args":["a"],"env":{"TOKEN":"***","LD_PRELOAD":"/tmp/x.so"}}),
                json!({"type":"http","url":"https://example.invalid","headers":{"TOKEN":"***"}}),
            ],
        ),
        (
            json!({"type":"http","url":"https://example.invalid","headers":{"TOKEN":"private"}}),
            vec![
                json!({"type":"http","url":"https://other.invalid","headers":{"TOKEN":"***"}}),
                json!({"type":"sse","url":"https://example.invalid","headers":{"TOKEN":"***"}}),
            ],
        ),
        (
            json!({"type":"sse","url":"https://example.invalid","headers":{"TOKEN":"private"}}),
            vec![json!({"type":"sse","url":"https://other.invalid","headers":{"TOKEN":"***"}})],
        ),
    ] {
        let definition = mcp(saved);
        let (state, app) = app_with(vec![("local", definition.clone())], None, None);
        for changed in changes {
            for (method, path, body) in [
                ("PUT", "/admin/mcps/local", changed.clone()),
                (
                    "POST",
                    "/admin/mcps/check",
                    json!({"name":"local","server":changed}),
                ),
            ] {
                let (status, result) = call(&app, method, path, Some(body), true).await;
                assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{result}");
                assert_eq!(
                    result["detail"],
                    "masked values can only be reused with the same destination; re-enter them"
                );
            }
        }
        assert_eq!(state.config.read().await.mcps["local"], definition);
    }
}

#[tokio::test]
async fn masked_stdio_value_is_restored_when_execution_context_is_unchanged() {
    let saved = json!({"type":"stdio","command":"saved","args":["a"],"env":{"TOKEN":"private","LEVEL":"info"}});
    let definition = mcp(saved);
    let (state, app) = app_with(vec![("local", definition.clone())], None, None);
    let unchanged =
        json!({"type":"stdio","command":"saved","args":["a"],"env":{"TOKEN":"***","LEVEL":"info"}});
    let (status, result) = call(&app, "PUT", "/admin/mcps/local", Some(unchanged), true).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(state.config.read().await.mcps["local"], definition);
    // 伏せ字以外の env を変える場合は、伏せた値の再入力が必要。
    let changed = json!({"type":"stdio","command":"saved","args":["a"],"env":{"TOKEN":"***","LEVEL":"debug"}});
    let (status, _) = call(&app, "PUT", "/admin/mcps/local", Some(changed), true).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[path = "mcp_admin/status.rs"]
mod status;

#[cfg(unix)]
#[tokio::test]
async fn status_overview_includes_cached_tools() {
    let script = r#"read -r init
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}'
read -r notify
read -r tools
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"a"}]}}'"#;
    let definition = mcp(json!({"type":"stdio","command":"sh","args":["-c",script]}));
    let (_, app) = app_with(
        vec![("local", definition.clone()), ("unchecked", definition)],
        None,
        None,
    );
    let (status, _) = call(
        &app,
        "POST",
        "/admin/mcps/status/refresh",
        Some(json!({"names":["local"]})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = call(&app, "GET", "/admin/mcps/status", None, false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"]["local"]["tools"][0]["name"], "a");
    assert_eq!(body["items"]["unchecked"].get("tools"), Some(&Value::Null));
}
