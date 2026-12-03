//! モデル参照と combo の実行時の挙動: catalog、run_target、cooldown の共有、503 を確かめる。
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::{
    Alias, AuthConfig, ComboCandidate, Compose, ConfigV2, Connection, DataPolicy, Driver, Machine,
    Place, Placement, Pool, TurnEvent,
};
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};
use tower::ServiceExt;

/// モデル名 `limited` は最初のイベントが使用上限、それ以外は完了する。
struct Mock;
#[async_trait]
impl AgentDriver for Mock {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        let events = if req.model == "limited" {
            vec![TurnEvent::Error {
                code: "rate_limited".into(),
                message: "busy".into(),
                retryable: true,
            }]
        } else {
            vec![
                TurnEvent::TextDelta {
                    text: "hello".into(),
                    block: None,
                },
                TurnEvent::Done {
                    runtime_session_id: None,
                    finish_reason: "stop".into(),
                },
            ]
        };
        Ok(Box::pin(futures_util::stream::iter(events)))
    }
}

fn combo(models: &[&str]) -> Pool {
    Pool {
        candidates: models
            .iter()
            .map(|model| ComboCandidate {
                model: (*model).into(),
                effort: None,
            })
            .collect(),
        ..Pool::default()
    }
}

fn combo_alias(combo: &str) -> Alias {
    Alias {
        compose: Some(Compose {
            model: combo.into(),
            effort: None,
            toolset: None,
            place: "host".into(),
            approval: None,
        }),
        ..Alias::default()
    }
}

fn config() -> ConfigV2 {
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
    config.places.insert(
        "host".into(),
        Place {
            on: Machine::Host,
            isolation: Default::default(),
            cwd: None,
            roots: Vec::new(),
            description: None,
        },
    );
    for model in ["claude/limited", "claude/ok", "claude/other"] {
        config.models.insert(model.into(), Default::default());
    }
    config
        .pools
        .insert("duo".into(), combo(&["claude/limited", "claude/ok"]));
    config
        .pools
        .insert("trio".into(), combo(&["claude/limited", "claude/other"]));
    config
        .pools
        .insert("solo".into(), combo(&["claude/limited"]));
    for name in ["duo", "trio", "solo"] {
        config.aliases.insert(name.into(), combo_alias(name));
    }
    config
}

fn state() -> (Arc<AppState>, Router) {
    let drivers: HashMap<String, Arc<dyn AgentDriver>> =
        HashMap::from([("local".into(), Arc::new(Mock) as Arc<dyn AgentDriver>)]);
    let state = AppState::with_drivers(
        config(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    );
    (state.clone(), build_router(state))
}

fn request(method: &str, path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn turn(body: Value) -> Request<Body> {
    let mut request = request("POST", "/admin/chat/completions", body);
    for (name, value) in [("x-conversation-key", "c1"), ("x-kotoyose-events", "1")] {
        request.headers_mut().insert(name, value.parse().unwrap());
    }
    request
}

fn named(model: &str) -> Request<Body> {
    turn(json!({"model": model, "stream": true, "messages": [{"role": "user", "content": "hi"}]}))
}

async fn send(app: &Router, request: Request<Body>) -> axum::response::Response {
    app.clone().oneshot(request).await.unwrap()
}

async fn text(response: axum::response::Response) -> String {
    String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap()
}

async fn json_of(response: axum::response::Response) -> Value {
    serde_json::from_str(&text(response).await).unwrap_or(Value::Null)
}

#[tokio::test]
async fn catalog_returns_models_and_combos_without_engines() {
    let (_, app) = state();
    let response = send(&app, request("GET", "/admin/components/catalog", json!({}))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert!(body.get("engines").is_none() && body.get("pools").is_none());
    let models = body["models"].as_array().unwrap();
    assert!(models.iter().any(|row| row["model_ref"] == "claude/ok"));
    let combos = body["combos"].as_array().unwrap();
    let duo = combos.iter().find(|row| row["name"] == "duo").unwrap();
    assert_eq!(duo["candidates"][1]["model"], "claude/ok");
    let alias = body["aliases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "duo")
        .unwrap();
    assert_eq!(alias["combo"], "duo");
    assert_eq!(alias["compose"]["model"], "duo");
}

#[tokio::test]
async fn a_model_reference_selection_runs_and_announces_run_target() {
    let (state, app) = state();
    let response = send(
        &app,
        turn(json!({
            "model": "ignored", "stream": true,
            "messages": [{"role": "user", "content": "hi"}],
            "selection": {"model": "claude/ok", "place": "host"}
        })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    assert_eq!(body.matches(r#""kind":"run_target""#).count(), 1);
    assert!(body.contains(r#""model_ref":"claude/ok""#));
    let settings = state.sessions.get_session_settings("c1").await.unwrap();
    assert_eq!(settings.model.as_deref(), Some("claude/ok"));
    assert_eq!(settings.alias, None);
}

#[tokio::test]
async fn combo_failover_shares_the_cooldown_across_combos() {
    let (state, app) = state();
    let response = send(&app, named("duo")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["x-resolved-model"],
        "adhoc:claude/ok/-/host"
    );
    let body = text(response).await;
    assert!(body.contains(r#""model_ref":"claude/ok""#) && body.contains(r#""combo":"duo""#));
    assert!(!body.contains("rate_limited"));
    let states = json_of(send(&app, request("GET", "/admin/pools/state", json!({}))).await).await;
    assert!(states["pools"]["local|claude/limited"]["cooldown_until"].is_string());
    assert!(
        state
            .pool_state
            .read()
            .await
            .contains_key("local|claude/ok")
    );
    // 別の combo も、同じ接続・同じモデルの cooldown を見て先頭を飛ばす。
    let second = send(&app, named("trio")).await;
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(
        second.headers()["x-resolved-model"],
        "adhoc:claude/other/-/host"
    );
}

#[tokio::test]
async fn all_members_cooling_down_is_503_with_reasons() {
    let (_, app) = state();
    // 1 回目は使用上限に当たって cooldown に入り、全候補が尽きる。
    let first = send(&app, named("solo")).await;
    let _ = text(first).await;
    let response = send(&app, named("solo")).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let detail = json_of(response).await["detail"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(detail.starts_with("no available combo members"), "{detail}");
    assert!(detail.contains("claude/limited: cooling down"), "{detail}");
}

#[tokio::test]
async fn a_combo_name_is_not_a_callable_model_and_is_not_listed() {
    let (state, app) = state();
    // combo 名そのものは alias ではないので 404。
    let response = send(&app, named("nonexistent-combo")).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let (_, key) = state.api_keys.create("k", None).await.unwrap();
    let listing = Request::builder()
        .uri("http://localhost/v1/models")
        .header("authorization", format!("Bearer {key}"))
        .body(Body::empty())
        .unwrap();
    let body = json_of(send(&app, listing).await).await;
    let ids: Vec<_> = body["data"]
        .as_array()
        .map(|rows| rows.iter().map(|row| row["id"].clone()).collect())
        .unwrap_or_default();
    assert!(!ids.contains(&json!("duo-combo")));
}

#[tokio::test]
async fn a_selection_without_a_model_is_rejected() {
    let (_, app) = state();
    let response = send(
        &app,
        turn(json!({
            "model": "duo", "stream": true,
            "messages": [{"role": "user", "content": "hi"}],
            "selection": {"place": "host"}
        })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        json_of(response).await["detail"],
        "selection.model is required"
    );
}
