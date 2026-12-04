//! 分岐 (fork) と引き継ぎプレビューが、チャットと同じ `selection` を管理 API だけで受けること、
//! およびカタログが `allow_full` を返すことを確かめる。
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::approval::{ApprovalPolicy, PresetId, TurnApproval};
use kotoyose_domain::{ConfigV2, TurnEvent};
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tower::ServiceExt;

const YAML: &str = "
version: 2
connections:
  cli: {driver: claude, on: local, auth: {kind: subscription}}
  public: {driver: claude, on: local, auth: {kind: subscription}, data_policy: trains}
models:
  claude/claude-opus-5-5: {connections: [cli]}
  claude/open-model: {connections: [public]}
toolsets:
  coding: {}
places:
  host: {on: host}
aliases:
  fast: {connection: cli, model: fast-model}
clients:
  caller: {aliases: ['*'], places: [local], max_surface: read}
";

#[derive(Default)]
struct Capture(Mutex<Vec<TurnRequest>>);

#[async_trait]
impl AgentDriver for Capture {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        self.0.lock().unwrap().push(req);
        Ok(Box::pin(futures_util::stream::iter([
            TurnEvent::TextDelta {
                text: "hello".into(),
                block: None,
            },
            TurnEvent::Done {
                runtime_session_id: None,
                finish_reason: "stop".into(),
            },
        ])))
    }
}

fn setup() -> (Arc<AppState>, Arc<Capture>, Router) {
    let capture = Arc::new(Capture::default());
    let drivers: HashMap<String, Arc<dyn AgentDriver>> = ["cli", "public"]
        .into_iter()
        .map(|name| (name.to_owned(), capture.clone() as Arc<dyn AgentDriver>))
        .collect();
    let state = AppState::with_drivers(
        ConfigV2::from_yaml_str(YAML).expect("config"),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    );
    let app = build_router(state.clone());
    (state, capture, app)
}

fn request(method: &str, path: &str, body: Value, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(Body::from(body.to_string())).expect("request")
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.expect("router");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// 転送元の会話を 1 件作る。
async fn source(app: &Router, token: &str) {
    let mut turn = request(
        "POST",
        "/v1/chat/completions",
        json!({"model": "fast", "messages": [{"role": "user", "content": "first"}]}),
        Some(token),
    );
    turn.headers_mut()
        .insert("x-conversation-key", "source".parse().unwrap());
    assert_eq!(send(app, turn).await.0, StatusCode::OK);
}

fn fork_body(selection: Value) -> Value {
    json!({
        "source_conversation_key": "source", "model": "fast", "message": "next",
        "selection": selection,
    })
}

#[tokio::test]
async fn fork_runs_the_selected_adhoc_alias() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    capture.0.lock().unwrap().clear();

    let (status, body) = send(
        &app,
        request(
            "POST",
            "/admin/sessions/continue",
            fork_body(json!({
                "model": "claude/claude-opus-5-5", "toolset": "coding", "place": "host", "approval": "edit-auto"
            })),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["model"], "adhoc:claude/claude-opus-5-5/coding/host");
    assert_eq!(capture.0.lock().unwrap()[0].model, "claude-opus-5-5");
    // 分岐先の会話に、選んだ組み合わせを記録する。
    let key = body["conversation_key"].as_str().unwrap();
    let settings = state.sessions.get_session_settings(key).await.unwrap();
    assert_eq!(settings.model.as_deref(), Some("claude/claude-opus-5-5"));
    assert_eq!(settings.place.as_deref(), Some("host"));
}

#[tokio::test]
async fn fork_keeps_an_approval_override() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    capture.0.lock().unwrap().clear();

    let (status, body) = send(
        &app,
        request(
            "POST",
            "/admin/sessions/continue",
            fork_body(json!({"approval": "full"})),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        capture.0.lock().unwrap()[0].approval,
        TurnApproval::Policy(ApprovalPolicy::preset(PresetId::Full))
    );
}

#[tokio::test]
async fn fork_selection_is_checked_against_the_data_policy_of_the_real_target() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    capture.0.lock().unwrap().clear();

    // 名前付きの転送先 fast は安全でも、選んだ組み合わせが学習利用の接続なら止める。
    let body = fork_body(json!({"model": "claude/open-model", "place": "host"}));
    for path in [
        "/admin/sessions/continue",
        "/admin/sessions/handoff-preview",
    ] {
        let (status, response) = send(&app, request("POST", path, body.clone(), None)).await;
        let blocked =
            status == StatusCode::FORBIDDEN || response["policy_blocked_reason"].is_string();
        assert!(blocked, "{path}: {status} {response}");
    }
    assert!(capture.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn fork_selection_errors_are_422() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    capture.0.lock().unwrap().clear();
    let (status, body) = send(
        &app,
        request(
            "POST",
            "/admin/sessions/handoff-preview",
            fork_body(json!({"model": "claude/claude-opus-5-5"})),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["detail"], "selection.place is required");
    assert!(capture.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn v1_fork_ignores_selection() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    capture.0.lock().unwrap().clear();

    let (status, body) = send(
        &app,
        request(
            "POST",
            "/v1/sessions/continue",
            fork_body(json!({"model": "claude/claude-opus-5-5", "place": "host"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(capture.0.lock().unwrap()[0].model, "fast-model");
}

#[tokio::test]
async fn catalog_allows_every_preset_for_the_admin() {
    let (_state, _capture, app) = setup();
    let (status, body) = send(
        &app,
        request("GET", "/admin/components/catalog", Value::Null, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["allow_full"], true);
}
