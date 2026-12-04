//! PUT /admin/sessions/settings が承認・Place・project を保存前に検証し、422 と一文の理由で拒否することを確かめる。
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use kotoyose_domain::{ConfigV2, Isolation, Machine, Place};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::{Project, StoragePool};
use serde_json::{Value, json};
use tower::ServiceExt;

const USER: &str = "kotoyose-service";
const PASS: &str = "test-token";

fn state_on(pool: StoragePool) -> Arc<AppState> {
    let mut config = ConfigV2::default();
    config.places.insert(
        "work".into(),
        Place {
            on: Machine::Host,
            isolation: Isolation::default(),
            cwd: None,
            roots: vec![],
            description: None,
        },
    );
    AppState::new(
        config,
        None,
        pool,
        AdminAuthConfig::new(USER, Some(PASS.into())),
        None,
    )
}

fn project(name: &str) -> Project {
    Project {
        name: name.into(),
        label: name.into(),
        place: "work".into(),
        folder: "/work".into(),
        model: None,
        effort: None,
        toolset: None,
        approval: None,
        pinned: false,
        position: 0,
    }
}

fn put(body: Value) -> Request<Body> {
    Request::builder()
        .method("PUT")
        .uri("http://localhost/admin/sessions/settings")
        .header(
            "authorization",
            format!("Basic {}", STANDARD.encode(format!("{USER}:{PASS}"))),
        )
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request")
}

async fn send(app: &axum::Router, body: Value) -> (StatusCode, Value) {
    let response: Response<Body> = app.clone().oneshot(put(body)).await.expect("router");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn detail(body: &Value) -> String {
    body["detail"]
        .as_str()
        .or_else(|| body["error"]["message"].as_str())
        .unwrap_or_default()
        .to_owned()
}

async fn check_validation(pool: StoragePool, suffix: &str) {
    let state = state_on(pool);
    let app = build_router(state.clone());
    let key = format!("validate-{suffix}");
    let project_name = format!("proj-{suffix}");
    state
        .projects
        .upsert(&project(&project_name))
        .await
        .expect("project");

    for (field, value, needle) in [
        ("approval", "no-such-preset", "no-such-preset"),
        ("place", "nowhere", "nowhere"),
        ("project", "ghost", "ghost"),
    ] {
        let (status, body) = send(&app, json!({"conversation_key":key, field: value})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}: {body}");
        assert!(detail(&body).contains(needle), "{field}: {body}");
    }
    // 不正な値が 1 つでもあれば、同じ要求の有効な項目も保存しない。
    let (status, _) = send(
        &app,
        json!({"conversation_key":key,"cwd":"/should-not-stay","approval":"nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let stored = state.sessions.get_session_settings(&key).await.unwrap();
    assert_eq!(stored.cwd, None);

    // 既知の値と null (消去) は通る。
    let (status, body) = send(
        &app,
        json!({"conversation_key":key,"approval":"read-only","place":"work","project":project_name}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["settings"]["approval"], "read-only");
    assert_eq!(body["settings"]["place"], "work");
    assert_eq!(body["settings"]["project"], json!(project_name));
    let (status, body) = send(
        &app,
        json!({"conversation_key":key,"approval":null,"place":null,"project":null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["settings"]["project"], Value::Null);

    state.projects.delete(&project_name).await.expect("cleanup");
    state.sessions.delete_session(&key).await.expect("cleanup");
}

#[tokio::test]
async fn settings_put_rejects_unknown_approval_place_and_project() {
    check_validation(StoragePool::memory(), "memory").await;
}

/// KOTOYOSE_TEST_DATABASE_URL が無ければ他の PostgreSQL テストと同じく何もしない。
#[tokio::test]
async fn settings_put_validates_on_postgres() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = StoragePool::connect(Some(&url)).await.expect("postgres");
    check_validation(pool, &uuid_suffix()).await;
}

fn uuid_suffix() -> String {
    format!(
        "pg-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    )
}
