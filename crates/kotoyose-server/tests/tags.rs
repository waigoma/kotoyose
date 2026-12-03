//! タグ API と、項目の削除・改名に伴うタグの追従・toolset 参照の書き換えを確かめる。
//! 改名は設定の書き込みを 1 回で行い、toolset の参照も同じ書き込みで新しい名前へ移る。
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::ConfigV2;
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::{LibraryKind, StoragePool, TagStore};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use std::{sync::Arc, time::Duration};
use tower::ServiceExt;

/// admin:test-token の Basic 認証。
const AUTH: &str = "Basic YWRtaW46dGVzdC10b2tlbg==";

const FIXTURE: &str = "
version: 2
connections:
  cli: {driver: claude, on: local, auth: {kind: subscription}}
engines:
  opus: {provider: claude, model: original}
places:
  host: {on: host}
mcps:
  github: {type: stdio, command: gh-server}
  spare: {type: stdio, command: spare-server}
prompts:
  review: {}
  notes: {}
skills:
  git: {}
toolsets:
  coding: {mcps: [github], prompts: [review], skills: [git]}
  spare: {}
aliases:
  dev: {compose: {engine: opus, place: host, toolset: coding}}
";

fn new_state() -> Arc<AppState> {
    AppState::new(
        ConfigV2::from_yaml_str(FIXTURE).unwrap(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", Some("test-token".into())),
        None,
    )
}

fn app() -> (Arc<AppState>, Router) {
    let state = new_state();
    (state.clone(), build_router(state))
}

/// タグの保存だけが失敗する状態。接続先は到達できないポストグレスで、最初の利用で失敗する。
/// 設定・ライブラリはメモリのまま動く。
fn app_with_failing_tags() -> (Arc<AppState>, Router) {
    let mut state = new_state();
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(200))
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    Arc::get_mut(&mut state)
        .expect("a fresh state has one owner")
        .tags = Arc::new(TagStore::new(pool));
    (state.clone(), build_router(state))
}

async fn send(app: &Router, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("authorization", AUTH)
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1");
    let request = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

async fn put_tags(app: &Router, kind: &str, name: &str, tags: Value) -> (StatusCode, Value) {
    send(
        app,
        "PUT",
        &format!("/admin/tags/{kind}/{name}"),
        Some(json!({ "tags": tags })),
    )
    .await
}

async fn seed_tags(app: &Router, kind: &str, name: &str, tags: Value) {
    let (status, body) = put_tags(app, kind, name, tags).await;
    assert_eq!(status, StatusCode::OK, "seeding tags failed: {body}");
}

async fn all_tags(app: &Router) -> Value {
    send(app, "GET", "/admin/tags", None).await.1["tags"].clone()
}

#[tokio::test]
async fn get_tags_lists_every_kind_with_empty_maps() {
    let (_, app) = app();
    let (status, body) = send(&app, "GET", "/admin/tags", None).await;
    assert_eq!(status, StatusCode::OK);
    for kind in ["mcp", "prompt", "skill", "toolset", "alias"] {
        assert!(body["tags"][kind].is_object(), "missing kind {kind}");
    }
}

#[tokio::test]
async fn put_tags_returns_normalized_list_and_get_shows_it() {
    let (_, app) = app();
    let (status, body) = put_tags(&app, "mcp", "github", json!(["  ops ", "OPS", "review"])).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"tags": ["ops", "review"]}));
    assert_eq!(
        all_tags(&app).await["mcp"]["github"],
        json!(["ops", "review"])
    );
}

#[tokio::test]
async fn put_tags_unknown_kind_is_404() {
    let (_, app) = app();
    let (status, _) = put_tags(&app, "widget", "github", json!(["ops"])).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn put_tags_unknown_entity_is_404() {
    let (_, app) = app();
    let (status, body) = put_tags(&app, "mcp", "missing", json!(["ops"])).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "entry not found");
}

#[tokio::test]
async fn put_tags_over_the_limit_is_422_with_a_sentence() {
    let (_, app) = app();
    let tags: Vec<String> = (0..17).map(|n| format!("t{n}")).collect();
    let (status, body) = put_tags(&app, "mcp", "github", json!(tags)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["detail"], "a tag list takes at most 16 tags");
}

#[tokio::test]
async fn tags_cascade_on_alias_delete() {
    let (_, app) = app();
    seed_tags(&app, "alias", "dev", json!(["daily"])).await;
    let (status, _) = send(&app, "DELETE", "/admin/aliases/dev", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(all_tags(&app).await["alias"].get("dev").is_none());
}

#[tokio::test]
async fn toolset_delete_cascades_tags() {
    let (_, app) = app();
    seed_tags(&app, "toolset", "spare", json!(["code"])).await;
    let (status, _) = send(&app, "DELETE", "/admin/toolsets/spare", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(all_tags(&app).await["toolset"].get("spare").is_none());
}

#[tokio::test]
async fn mcp_delete_cascades_tags() {
    let (_, app) = app();
    seed_tags(&app, "mcp", "spare", json!(["ops"])).await;
    let (status, _) = send(&app, "DELETE", "/admin/mcps/spare", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(all_tags(&app).await["mcp"].get("spare").is_none());
}

#[tokio::test]
async fn tags_follow_mcp_rename() {
    let (_, app) = app();
    seed_tags(&app, "mcp", "github", json!(["ops"])).await;
    let (status, _) = send(
        &app,
        "POST",
        "/admin/mcps/github/rename",
        Some(json!({"name": "gh"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tags = all_tags(&app).await;
    assert!(tags["mcp"].get("github").is_none());
    assert_eq!(tags["mcp"]["gh"], json!(["ops"]));
}

#[tokio::test]
async fn prompt_and_skill_rename_move_tags() {
    let (_, app) = app();
    seed_tags(&app, "prompt", "review", json!(["writing"])).await;
    seed_tags(&app, "skill", "git", json!(["vcs"])).await;
    let (prompt_status, _) = send(
        &app,
        "POST",
        "/admin/library/prompts/review/rename",
        Some(json!({"name": "review2"})),
    )
    .await;
    let (skill_status, _) = send(
        &app,
        "POST",
        "/admin/library/skills/git/rename",
        Some(json!({"name": "git2"})),
    )
    .await;
    assert_eq!(prompt_status, StatusCode::OK);
    assert_eq!(skill_status, StatusCode::OK);
    let tags = all_tags(&app).await;
    assert!(tags["prompt"].get("review").is_none());
    assert_eq!(tags["prompt"]["review2"], json!(["writing"]));
    assert!(tags["skill"].get("git").is_none());
    assert_eq!(tags["skill"]["git2"], json!(["vcs"]));
}

#[tokio::test]
async fn prompt_delete_cascades_tags() {
    let (_, app) = app();
    seed_tags(&app, "prompt", "notes", json!(["writing"])).await;
    let (status, _) = send(&app, "DELETE", "/admin/prompts/notes", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(all_tags(&app).await["prompt"].get("notes").is_none());
}

#[tokio::test]
async fn mcp_rename_used_by_a_toolset_rewrites_the_reference() {
    let (state, app) = app();
    let (status, _) = send(
        &app,
        "POST",
        "/admin/mcps/github/rename",
        Some(json!({"name": "gh"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let config = state.config.read().await;
    assert_eq!(config.toolsets["coding"].mcps, vec!["gh".to_owned()]);
}

#[tokio::test]
async fn library_renames_rewrite_toolset_references() {
    let (state, app) = app();
    let (prompt_status, _) = send(
        &app,
        "POST",
        "/admin/library/prompts/review/rename",
        Some(json!({"name": "review2"})),
    )
    .await;
    let (skill_status, _) = send(
        &app,
        "POST",
        "/admin/library/skills/git/rename",
        Some(json!({"name": "git2"})),
    )
    .await;
    assert_eq!(prompt_status, StatusCode::OK);
    assert_eq!(skill_status, StatusCode::OK);
    let config = state.config.read().await;
    assert_eq!(
        config.toolsets["coding"].prompts,
        vec!["review2".to_owned()]
    );
    assert_eq!(config.toolsets["coding"].skills, vec!["git2".to_owned()]);
}

#[tokio::test]
async fn failing_tag_store_does_not_fail_an_alias_delete() {
    let (state, app) = app_with_failing_tags();
    let (status, _) = send(&app, "DELETE", "/admin/aliases/dev", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!state.config.read().await.aliases.contains_key("dev"));
}

#[tokio::test]
async fn failing_tag_store_does_not_fail_an_mcp_delete() {
    let (state, app) = app_with_failing_tags();
    let (status, _) = send(&app, "DELETE", "/admin/mcps/spare", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!state.config.read().await.mcps.contains_key("spare"));
}

#[tokio::test]
async fn failing_tag_store_does_not_fail_an_mcp_rename() {
    let (state, app) = app_with_failing_tags();
    let (status, body) = send(
        &app,
        "POST",
        "/admin/mcps/github/rename",
        Some(json!({"name": "gh"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let config = state.config.read().await;
    assert!(config.mcps.contains_key("gh"));
    assert_eq!(config.toolsets["coding"].mcps, vec!["gh".to_owned()]);
}

#[tokio::test]
async fn failing_tag_store_does_not_fail_a_library_rename_and_documents_move() {
    let (state, app) = app_with_failing_tags();
    state
        .library
        .replace_all(
            LibraryKind::Prompts,
            "review",
            &[(String::new(), "body".into())],
        )
        .await
        .unwrap();
    let (status, body) = send(
        &app,
        "POST",
        "/admin/library/prompts/review/rename",
        Some(json!({"name": "review2"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["moved_documents"], 1);
    let moved = state
        .library
        .list_files(LibraryKind::Prompts, "review2")
        .await
        .unwrap();
    assert_eq!(moved.len(), 1);
}

#[tokio::test]
async fn failing_tag_store_does_not_fail_a_library_delete_and_documents_go() {
    let (state, app) = app_with_failing_tags();
    state
        .library
        .replace_all(
            LibraryKind::Prompts,
            "notes",
            &[(String::new(), "body".into())],
        )
        .await
        .unwrap();
    let (status, body) = send(&app, "DELETE", "/admin/prompts/notes", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["deleted_documents"], 1);
    assert!(
        state
            .library
            .list_files(LibraryKind::Prompts, "notes")
            .await
            .unwrap()
            .is_empty()
    );
}
