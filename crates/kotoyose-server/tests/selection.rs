//! Console の選択 (engine / toolset / place) と承認の上書きが、管理 API の turn だけで働くことを確かめる。
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::approval::{ApprovalPolicy, DEFAULT_PRESET, PresetId, TurnApproval};
use kotoyose_domain::{
    Alias, AuthConfig, ClientPolicy, ConfigV2, Connection, DataPolicy, Driver, Engine, Machine,
    Place, Placement, Surface, Toolset, TurnEvent,
};
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tower::ServiceExt;

/// driver に渡る解決済みの入力を記録する。
#[derive(Default)]
struct Capture(Mutex<Vec<TurnRequest>>);

#[async_trait]
impl AgentDriver for Capture {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        self.0.lock().unwrap().push(req);
        Ok(Box::pin(futures_util::stream::iter([TurnEvent::Done {
            runtime_session_id: None,
            finish_reason: "stop".into(),
        }])))
    }
}

impl Capture {
    fn take(&self) -> TurnRequest {
        let mut requests = self.0.lock().unwrap();
        assert_eq!(requests.len(), 1);
        requests.pop().unwrap()
    }

    fn is_empty(&self) -> bool {
        self.0.lock().unwrap().is_empty()
    }
}

fn state(config: ConfigV2) -> (Arc<AppState>, Arc<Capture>) {
    let capture = Arc::new(Capture::default());
    let drivers: HashMap<String, Arc<dyn AgentDriver>> =
        HashMap::from([("local".into(), capture.clone() as Arc<dyn AgentDriver>)]);
    let state = AppState::with_drivers(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    );
    (state, capture)
}

/// 接続 `local` (Claude driver) と、engine `opus`、場所 `host` (roots 付き) と `cloud` (child のみ) を持つ設定。
fn config(host_roots: &[String]) -> ConfigV2 {
    let mut config = ConfigV2::default();
    config.connections.insert(
        "local".into(),
        Connection {
            driver: Driver::Claude,
            auth: AuthConfig::Subscription {
                config_dir: None,
                home: None,
            },
            on: Placement::Local,
            provider: None,
            data_policy: DataPolicy::NoTraining,
            show_quota: false,
        },
    );
    config.engines.insert(
        "opus".into(),
        Engine {
            provider: "claude".into(),
            model: "claude-opus-5-5".into(),
            label: None,
            description: None,
            effort: None,
            efforts: Vec::new(),
            context_window: None,
            connections: Vec::new(),
            cost: None,
        },
    );
    config.toolsets.insert("coding".into(), Toolset::default());
    config.places.insert(
        "host".into(),
        Place {
            on: Machine::Host,
            isolation: Default::default(),
            cwd: None,
            roots: host_roots.to_vec(),
            description: None,
        },
    );
    config.places.insert(
        "cloud".into(),
        Place {
            on: Machine::Child("gpu".into()),
            isolation: Default::default(),
            cwd: None,
            roots: Vec::new(),
            description: None,
        },
    );
    for (name, model) in [("fast", "fast-model"), ("dev", "dev-model")] {
        config.aliases.insert(
            name.into(),
            Alias {
                connection: "local".into(),
                model: model.into(),
                ..Alias::default()
            },
        );
    }
    config.clients.insert(
        "caller".into(),
        ClientPolicy {
            aliases: vec!["*".into()],
            places: vec![Placement::Local],
            max_surface: Surface::Read,
            ..Default::default()
        },
    );
    config.validate().expect("fixture config");
    config
}

fn post(path: &str, body: Value, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(Body::from(body.to_string())).expect("request")
}

fn admin_turn(body: Value) -> Request<Body> {
    let mut request = post("/admin/chat/completions", body, None);
    request.headers_mut().insert(
        "x-conversation-key",
        "conversation".parse().expect("header"),
    );
    request
}

fn message() -> Value {
    json!([{"role": "user", "content": "hi"}])
}

async fn send(app: &Router, request: Request<Body>) -> axum::response::Response {
    app.clone().oneshot(request).await.expect("router")
}

async fn detail_of(response: axum::response::Response) -> String {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let body: Value = serde_json::from_slice(&bytes).expect("json body");
    body["detail"].as_str().unwrap_or_default().to_owned()
}

#[tokio::test]
async fn adhoc_selection_runs_materialized_alias() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ws = dir.path().canonicalize().expect("canonical").join("ws");
    std::fs::create_dir(&ws).expect("workspace");
    let ws_text = ws.to_str().expect("utf8 path").to_owned();
    let (state, capture) = state(config(std::slice::from_ref(&ws_text)));
    let app = build_router(state.clone());

    let response = send(
        &app,
        admin_turn(json!({
            "model": "opus",
            "stream": true,
            "cwd": ws_text,
            "messages": message(),
            "selection": {"engine": "opus", "toolset": "coding", "place": "host"}
        })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    // 会話の記録は配信が終わったときに完了するため、先に流し切る。
    response.into_body().collect().await.expect("stream");

    let req = capture.take();
    assert_eq!(req.model, "claude-opus-5-5");
    assert_eq!(req.cwd.as_deref(), Some(ws_text.as_str()));
    assert_eq!(
        req.approval,
        TurnApproval::Policy(ApprovalPolicy::preset(DEFAULT_PRESET))
    );

    let name = "adhoc:opus/coding/host";
    let detail = state
        .sessions
        .get_session_detail("conversation", None, None, Some("admin"))
        .await
        .expect("detail")
        .expect("session");
    assert_eq!(detail.interactions[0].model, name);
    // 一時 alias は実行時の設定にだけ存在し、保存されない。
    assert!(!state.config.read().await.aliases.contains_key(name));

    // 組み合わせは session に記録し、alias は残さない。
    let settings = state
        .sessions
        .get_session_settings("conversation")
        .await
        .expect("settings");
    assert_eq!(settings.engine.as_deref(), Some("opus"));
    assert_eq!(settings.toolset.as_deref(), Some("coding"));
    assert_eq!(settings.place.as_deref(), Some("host"));
    assert_eq!(settings.alias, None);
}

#[tokio::test]
async fn selection_requires_place() {
    let (state, capture) = state(config(&[]));
    let app = build_router(state);

    let response = send(
        &app,
        admin_turn(json!({
            "model": "opus",
            "messages": message(),
            "selection": {"engine": "opus"}
        })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(detail_of(response).await, "selection.place is required");
    assert!(capture.is_empty());
}

#[tokio::test]
async fn selection_effort_outside_engine_steps_422() {
    let (state, capture) = state(config(&[]));
    let app = build_router(state);

    // Claude の engine は minimal を受け付けない。
    let response = send(
        &app,
        admin_turn(json!({
            "model": "opus",
            "reasoning_effort": "minimal",
            "messages": message(),
            "selection": {"engine": "opus", "place": "host"}
        })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        detail_of(response).await,
        "reasoning_effort is not offered by engine 'opus'"
    );
    assert!(capture.is_empty());
}

#[tokio::test]
async fn unresolvable_selection_422_with_reason() {
    let (state, capture) = state(config(&[]));
    let app = build_router(state);

    // 場所 cloud には engine を動かせる接続がない。
    let response = send(
        &app,
        admin_turn(json!({
            "model": "opus",
            "messages": message(),
            "selection": {"engine": "opus", "place": "cloud"}
        })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let detail = detail_of(response).await;
    assert!(
        detail.contains("no connection for engine"),
        "unexpected reason: {detail}"
    );
    assert!(capture.is_empty());
}

#[tokio::test]
async fn v1_ignores_selection() {
    let (state, capture) = state(config(&[]));
    let (_, token) = state
        .api_keys
        .create("key", Some("caller"))
        .await
        .expect("api key");
    let app = build_router(state.clone());

    let response = send(
        &app,
        post(
            "/v1/chat/completions",
            json!({
                "model": "dev",
                "messages": message(),
                "selection": {"engine": "opus", "place": "host"}
            }),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    // selection は無視され、名前付き alias dev がそのまま動く。
    assert_eq!(capture.take().model, "dev-model");
    assert!(
        state
            .sessions
            .get_session_settings("conversation")
            .await
            .expect("settings")
            .engine
            .is_none()
    );
}

#[tokio::test]
async fn v1_cannot_name_adhoc_alias() {
    let (state, capture) = state(config(&[]));
    let (_, token) = state
        .api_keys
        .create("key", Some("caller"))
        .await
        .expect("api key");
    let app = build_router(state);

    // 一時 alias は API 利用者の許可範囲を広げる経路にならない。
    let response = send(
        &app,
        post(
            "/v1/chat/completions",
            json!({"model": "adhoc:opus/-/host", "messages": message()}),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(capture.is_empty());
}

#[tokio::test]
async fn session_approval_override_for_alias_mode() {
    let (state, capture) = state(config(&[]));
    let app = build_router(state.clone());

    let response = send(
        &app,
        admin_turn(json!({
            "model": "fast",
            "messages": message(),
            "selection": {"approval": "full"}
        })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        capture.take().approval,
        TurnApproval::Policy(ApprovalPolicy::preset(PresetId::Full))
    );

    let settings = state
        .sessions
        .get_session_settings("conversation")
        .await
        .expect("settings");
    assert_eq!(settings.approval.as_deref(), Some("full"));
    assert_eq!(settings.alias.as_deref(), Some("fast"));
    assert_eq!(settings.engine, None);
    assert_eq!(settings.toolset, None);
}

#[tokio::test]
async fn adhoc_alias_name_cannot_be_saved() {
    let (state, _capture) = state(config(&[]));
    let app = build_router(state);

    let request = Request::builder()
        .method("PUT")
        .uri("http://localhost/admin/aliases/adhoc:x")
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"connection": "local", "model": "x"}).to_string(),
        ))
        .expect("request");
    let response = send(&app, request).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}
