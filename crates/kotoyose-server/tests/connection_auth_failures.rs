use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::{
    Alias, AuthConfig, ConfigV2, Connection, DataPolicy, Driver, Placement, TurnEvent,
};
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};
use tower::ServiceExt;

struct TestDriver;

#[async_trait]
impl AgentDriver for TestDriver {
    async fn run_turn(&self, request: TurnRequest) -> Result<TurnStream, RuntimeError> {
        let end = match request.model.as_str() {
            "auth-start" => return Err(RuntimeError::AuthenticationFailed),
            "auth-stream" => {
                RuntimeError::AuthenticationFailed.event_with_message("Login expired".into())
            }
            _ => TurnEvent::Done {
                runtime_session_id: None,
                finish_reason: "stop".into(),
            },
        };
        Ok(Box::pin(futures_util::stream::iter([end])))
    }
}

async fn request(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(format!("http://localhost{path}"))
                .header("origin", "http://localhost")
                .header("x-kotoyose-admin", "1")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&body).unwrap())
}

#[tokio::test]
async fn turn_auth_failure_survives_status_probe_and_clears_after_success() {
    let mut config = ConfigV2::default();
    for name in ["local", "other"] {
        config.connections.insert(
            name.into(),
            Connection {
                driver: Driver::Openai,
                auth: AuthConfig::LocalLlm {
                    base_url: "http://localhost:9".into(),
                },
                on: Placement::Local,
                provider: None,
                data_policy: DataPolicy::NoTraining,
                show_quota: false,
            },
        );
    }
    for name in ["auth-start", "auth-stream", "success"] {
        config.aliases.insert(
            name.into(),
            Alias {
                connection: "local".into(),
                model: name.into(),
                ..Default::default()
            },
        );
    }
    let state = AppState::with_drivers(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        HashMap::from([("local".into(), Arc::new(TestDriver) as Arc<dyn AgentDriver>)]),
    );
    let app = build_router(state);
    for failed in ["auth-start", "auth-stream"] {
        for (model, auth) in [(failed, "login_required"), ("success", "ok")] {
            let (status, body) = request(
                &app,
                "POST",
                "/admin/chat/completions",
                json!({"model":model,"messages":[{"role":"user","content":"hello"}]}),
            )
            .await;
            assert_eq!(status.is_success(), model == "success", "{body}");
            let (status, _) =
                request(&app, "POST", "/admin/connections/local/probe", json!({})).await;
            assert_eq!(status, StatusCode::OK);
            let (status, body) = request(&app, "GET", "/admin/connections", json!({})).await;
            assert_eq!(status, StatusCode::OK);
            let rows = body["connections"].as_array().unwrap();
            let auth_for = |id| &rows.iter().find(|r| r["id"] == id).unwrap()["state"]["auth"];
            assert_eq!(auth_for("local"), auth);
            assert_eq!(auth_for("other"), "ok");
        }
    }
}
