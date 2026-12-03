//! セッション設定 API の部分更新、承認変更でのグラント消去、一覧の project 表示を確かめる。
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use kotoyose_domain::{Alias, AuthConfig, ConfigV2, Connection, DataPolicy, Driver, Placement};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::{InteractionRecord, StoragePool};
use serde_json::{Value, json};
use tower::ServiceExt;

const USER: &str = "kotoyose-service";
const PASS: &str = "test-token";

fn app_state(config: ConfigV2) -> Arc<AppState> {
    AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new(USER, Some(PASS.into())),
        None,
    )
}

fn fixture() -> ConfigV2 {
    let mut config = ConfigV2::default();
    config.connections.insert(
        "demo".into(),
        Connection {
            driver: Driver::Openai,
            auth: AuthConfig::LocalLlm {
                base_url: "http://127.0.0.1:9".into(),
            },
            on: Placement::Local,
            provider: None,
            data_policy: DataPolicy::NoTraining,
            show_quota: true,
        },
    );
    config.aliases.insert(
        "fast".into(),
        Alias {
            connection: "demo".into(),
            model: "fast-model".into(),
            ..Alias::default()
        },
    );
    config.validate().expect("fixture config");
    config
}

fn basic() -> String {
    format!("Basic {}", STANDARD.encode(format!("{USER}:{PASS}")))
}

fn admin(method: &str, path: &str, body: Option<Value>) -> Request<Body> {
    let builder = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("authorization", basic())
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1");
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("request"),
        None => builder.body(Body::empty()).expect("request"),
    }
}

async fn send(app: &axum::Router, request: Request<Body>) -> Response<Body> {
    app.clone().oneshot(request).await.expect("router")
}

async fn body_json(response: Response<Body>) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("json body")
}

async fn put_settings(app: &axum::Router, body: Value) -> Value {
    let response = send(app, admin("PUT", "/admin/sessions/settings", Some(body))).await;
    assert_eq!(response.status(), StatusCode::OK);
    body_json(response).await
}

async fn settings_of(app: &axum::Router, key: &str) -> Value {
    let response = send(app, admin("GET", &format!("/admin/sessions/{key}"), None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    body_json(response).await["settings"].clone()
}

async fn seed(state: &AppState, conversation: &str) {
    let id = state
        .sessions
        .record_received(InteractionRecord {
            conversation_key: Some(conversation.into()),
            api_key_name: Some("admin".into()),
            prompt: "prompt".into(),
            model: "fast-model".into(),
            ..InteractionRecord::default()
        })
        .await
        .expect("record");
    assert!(
        state
            .sessions
            .record_completed(id, "done", Some(3), Some(4))
            .await
            .expect("complete")
    );
}

#[tokio::test]
async fn settings_merge_keeps_absent_fields() {
    let state = app_state(fixture());
    let app = build_router(state.clone());
    seed(&state, "merge").await;

    let put = put_settings(
        &app,
        json!({"conversation_key":"merge","cwd":"/a","reasoning_effort":"low"}),
    )
    .await;
    assert_eq!(put["settings"]["cwd"], "/a");
    assert_eq!(put["settings"]["reasoning_effort"], "low");

    // PUT に無い項目は保持される。
    put_settings(&app, json!({"conversation_key":"merge","cwd":"/b"})).await;
    let kept = settings_of(&app, "merge").await;
    assert_eq!(kept["cwd"], "/b");
    assert_eq!(kept["reasoning_effort"], "low");

    // null を指定した項目だけ消す。
    put_settings(
        &app,
        json!({"conversation_key":"merge","reasoning_effort":null}),
    )
    .await;
    let cleared = settings_of(&app, "merge").await;
    assert_eq!(cleared["cwd"], "/b");
    assert_eq!(cleared["reasoning_effort"], Value::Null);

    // 会話の実行でも、effort を送らなければ保存済みの effort を残す。
    put_settings(
        &app,
        json!({"conversation_key":"merge","reasoning_effort":"high"}),
    )
    .await;
    let turn = Request::builder()
        .method("POST")
        .uri("http://localhost/admin/chat/completions")
        .header("authorization", basic())
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("x-kotoyose-detach", "1")
        .header("x-conversation-key", "merge")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"model":"fast","messages":[{"role":"user","content":"hi"}]}).to_string(),
        ))
        .expect("request");
    assert_eq!(send(&app, turn).await.status(), StatusCode::OK);
    let after_turn = settings_of(&app, "merge").await;
    assert_eq!(after_turn["reasoning_effort"], "high");
    assert_eq!(after_turn["cwd"], "/b");
    // 従来の alias は名前付き Place を持たないため、place を記録しない。
    assert_eq!(after_turn["place"], Value::Null);
}

#[tokio::test]
async fn approval_change_clears_grants() {
    let state = app_state(fixture());
    let app = build_router(state.clone());
    seed(&state, "grants").await;
    put_settings(
        &app,
        json!({"conversation_key":"grants","approval":"edit-auto-ask"}),
    )
    .await;
    state
        .sessions
        .add_approval_grant("grants", "write")
        .await
        .expect("grant");
    assert_eq!(
        settings_of(&app, "grants").await["approval_grants"],
        json!(["write"])
    );

    // 同じ承認値ならグラントは残る。
    put_settings(
        &app,
        json!({"conversation_key":"grants","approval":"edit-auto-ask"}),
    )
    .await;
    assert_eq!(
        settings_of(&app, "grants").await["approval_grants"],
        json!(["write"])
    );

    // 承認を変えるとグラントは消える。
    put_settings(
        &app,
        json!({"conversation_key":"grants","approval":"read-only"}),
    )
    .await;
    let changed = settings_of(&app, "grants").await;
    assert_eq!(changed["approval"], "read-only");
    assert_eq!(changed["approval_grants"], json!([]));
}

#[tokio::test]
async fn session_list_items_carry_project() {
    let state = app_state(fixture());
    let app = build_router(state.clone());
    seed(&state, "tagged").await;
    seed(&state, "untagged").await;
    state
        .projects
        .upsert(&kotoyose_storage::Project {
            name: "kotoyose".into(),
            label: "Kotoyose".into(),
            place: "work".into(),
            folder: "/work".into(),
            model: None,
            effort: None,
            toolset: None,
            approval: None,
            pinned: false,
            position: 0,
        })
        .await
        .expect("project");
    put_settings(
        &app,
        json!({"conversation_key":"tagged","project":"kotoyose"}),
    )
    .await;

    let list = body_json(send(&app, admin("GET", "/admin/sessions", None)).await).await;
    let items = list["items"].as_array().expect("items");
    let project_of = |key: &str| {
        items
            .iter()
            .find(|row| row["conversation_key"] == key)
            .unwrap_or_else(|| panic!("missing {key}"))["project"]
            .clone()
    };
    assert_eq!(project_of("tagged"), "kotoyose");
    assert_eq!(project_of("untagged"), Value::Null);
}
