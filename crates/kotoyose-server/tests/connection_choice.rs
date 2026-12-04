//! Console の直接のモデル選択で、同じ provider の複数接続から実行する接続を選べること。
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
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
  claude-cli: {driver: claude, on: local, auth: {kind: subscription}}
  claude-apikey: {driver: claude, on: local, auth: {kind: api_key, env: K}}
  win-claude: {driver: claude, on: 'child:win', auth: {kind: subscription}}
places:
  host: {on: host}
  win: {on: 'child:win'}
";

#[derive(Default)]
struct Count(Mutex<usize>);

#[async_trait]
impl AgentDriver for Count {
    async fn run_turn(&self, _req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        *self.0.lock().unwrap() += 1;
        Ok(Box::pin(futures_util::stream::iter([TurnEvent::Done {
            runtime_session_id: None,
            finish_reason: "stop".into(),
        }])))
    }
}

type Counts = HashMap<&'static str, Arc<Count>>;

fn setup() -> (Arc<AppState>, Counts, Router) {
    let counts: Counts = ["claude-cli", "claude-apikey", "win-claude"]
        .into_iter()
        .map(|name| (name, Arc::new(Count::default())))
        .collect();
    let drivers: HashMap<String, Arc<dyn AgentDriver>> = counts
        .iter()
        .map(|(name, count)| ((*name).to_owned(), count.clone() as Arc<dyn AgentDriver>))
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
    (state, counts, app)
}

async fn turn(app: &Router, key: &str, selection: Value) -> (StatusCode, Value) {
    let body = json!({
        "model": "unused", "stream": true, "messages": [{"role": "user", "content": "hi"}],
        "selection": selection,
    });
    let request = Request::builder()
        .method("POST")
        .uri("http://localhost/admin/chat/completions")
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json")
        .header("x-conversation-key", key)
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn ran(counts: &Counts, name: &str) -> usize {
    *counts[name].0.lock().unwrap()
}

#[tokio::test]
async fn several_connections_no_longer_fail_and_default_to_the_subscription() {
    let (state, counts, app) = setup();
    let model = "claude/claude-opus-5-5";
    let (status, body) = turn(&app, "a", json!({"model": model, "place": "host"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (ran(&counts, "claude-cli"), ran(&counts, "claude-apikey")),
        (1, 0)
    );
    let settings = state.sessions.get_session_settings("a").await.unwrap();
    assert_eq!(settings.connection, None);
}

#[tokio::test]
async fn a_chosen_connection_runs_and_is_stored() {
    let (state, counts, app) = setup();
    let selection =
        json!({"model": "claude/claude-opus-5-5", "place": "host", "connection": "claude-apikey"});
    let (status, body) = turn(&app, "b", selection).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (ran(&counts, "claude-cli"), ran(&counts, "claude-apikey")),
        (0, 1)
    );
    let settings = state.sessions.get_session_settings("b").await.unwrap();
    assert_eq!(settings.connection.as_deref(), Some("claude-apikey"));
    // 接続を選ばない次のターンは、保存した接続を消す。
    let (status, _) = turn(
        &app,
        "b",
        json!({"model": "claude/claude-opus-5-5", "place": "host"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let settings = state.sessions.get_session_settings("b").await.unwrap();
    assert_eq!(settings.connection, None);
}

#[tokio::test]
async fn an_unusable_connection_is_unprocessable() {
    let (_, counts, app) = setup();
    for connection in ["win-claude", "nope"] {
        let selection =
            json!({"model": "claude/claude-opus-5-5", "place": "host", "connection": connection});
        let (status, body) = turn(&app, "c", selection).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{connection}: {body}"
        );
    }
    let combo = json!({"model": "somecombo", "place": "host", "connection": "claude-cli"});
    assert_eq!(
        turn(&app, "c", combo).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        counts.values().map(|c| *c.0.lock().unwrap()).sum::<usize>(),
        0
    );
}
