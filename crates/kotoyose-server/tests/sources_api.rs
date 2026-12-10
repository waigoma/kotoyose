//! 取り込み元の管理 API (一覧・カタログ・プレビュー・エラー対応) の検証。
//! ネットワークは使わず、ローカルの一時ディレクトリと 127.0.0.1 のフェイク上流だけを使う。
mod sources_common;

use axum::{
    Router,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use kotoyose_domain::{ConfigV2, McpServer};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_sources::{
    SourceClient,
    model::{CheckResult, ItemKind, ItemRef, McpDraft, Provenance, SourceRecord, UpdateState},
    policy::Endpoints,
};
use kotoyose_storage::{LibraryKind, SecretStore, StoragePool};
use serde_json::{Value, json};
use sources_common::*;
use std::path::Path;

#[tokio::test]
async fn list_is_empty_on_a_fresh_server() {
    let (_state, app) = app();
    let (status, body) = get_json(&app, "/admin/sources").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["storage"], "memory");
    assert_eq!(body["sources"], json!([]));
    assert_eq!(body["items"], json!({"skills": {}, "mcps": {}}));
}

#[tokio::test]
async fn list_requires_admin_login() {
    let state = AppState::new(
        ConfigV2::default(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", Some("secret".into())),
        None,
    );
    let app = build_router(state);
    let (status, _) = get_json(&app, "/admin/sources").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn list_shows_sources_items_and_item_views() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = app();
    put_skill(&state, "alpha", "original").await;
    let mut rec = record(
        "src-1",
        local_spec(dir.path()),
        vec![skill_item("alpha", Some(&digest_of("original")))],
    );
    rec.last_check = Some(CheckResult {
        checked_at: chrono::Utc::now(),
        state: UpdateState::Available {
            latest: "sha256:ffffffff".into(),
        },
    });
    store(&state, &rec).await;

    let (status, body) = get_json(&app, "/admin/sources").await;
    assert_eq!(status, StatusCode::OK);
    let source = &body["sources"][0];
    assert_eq!(source["id"], "src-1");
    assert_eq!(source["kind"], "imported");
    assert_eq!(source["origin"], local(dir.path()));
    assert_eq!(
        source["label"],
        format!("local:{}", dir.path().to_str().unwrap())
    );
    assert_eq!(source["version"], "sha256:01234567");
    assert!(source["installed_at"].is_string());
    assert_eq!(
        source["items"],
        json!([{"kind": "skill", "name": "alpha", "present": true, "modified": false}])
    );
    assert_eq!(source["drafts"], json!([]));
    assert_eq!(source["check"]["state"], "available");
    assert_eq!(source["check"]["latest"], "sha256:ffffffff");
    assert!(source["check"]["checked_at"].is_string());
    assert_eq!(
        body["items"]["skills"]["alpha"],
        json!({
            "source_id": "src-1",
            "label": source["label"],
            "version": "sha256:01234567",
            "update": "available",
        })
    );
    assert_eq!(body["items"]["mcps"], json!({}));
}

#[tokio::test]
async fn list_reports_local_edits_as_modified() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = app();
    put_skill(&state, "alpha", "edited by hand").await;
    let rec = record(
        "src-1",
        local_spec(dir.path()),
        vec![skill_item("alpha", Some(&digest_of("original")))],
    );
    store(&state, &rec).await;
    let (_, body) = get_json(&app, "/admin/sources").await;
    assert_eq!(body["sources"][0]["items"][0]["modified"], true);
}

#[tokio::test]
async fn list_reports_missing_item_after_skill_delete() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = app();
    put_skill(&state, "alpha", "original").await;
    let rec = record(
        "src-1",
        local_spec(dir.path()),
        vec![skill_item("alpha", Some(&digest_of("original")))],
    );
    store(&state, &rec).await;
    state.config.write().await.skills.remove("alpha");
    state
        .library
        .replace_all(LibraryKind::Skills, "alpha", &[])
        .await
        .unwrap();
    let (status, body) = get_json(&app, "/admin/sources").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["sources"][0]["items"][0]["present"], false);
    assert_eq!(body["sources"][0]["items"][0]["modified"], false);
}

#[tokio::test]
async fn list_masks_draft_servers_and_formats_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = app();
    let mut rec = record("src-1", local_spec(dir.path()), vec![]);
    rec.drafts.push(McpDraft {
        name: "remote".into(),
        server: McpServer::Http {
            url: "https://example.test/mcp".into(),
            headers: [("Authorization".to_owned(), "Bearer plain-secret".to_owned())].into(),
        },
        warnings: vec![kotoyose_sources::model::DraftWarning::Secret {
            name: "API_KEY".into(),
        }],
    });
    store(&state, &rec).await;
    let (_, body) = get_json(&app, "/admin/sources").await;
    let text = body.to_string();
    assert!(!text.contains("plain-secret"));
    let draft = &body["sources"][0]["drafts"][0];
    assert_eq!(draft["name"], "remote");
    assert_eq!(draft["server"]["headers"]["Authorization"], "***");
    let warning = draft["warnings"][0].as_str().unwrap();
    assert!(warning.contains("API_KEY"), "{warning}");
}

#[tokio::test]
async fn list_shows_declared_origin_with_item_view() {
    let (state, app) = app();
    state.config.write().await.mcps.insert(
        "srv".into(),
        McpServer::Stdio {
            command: "run".into(),
            args: vec![],
            env: Default::default(),
        },
    );
    let rec = SourceRecord {
        id: "decl-1".into(),
        origin: serde_json::from_value(
            json!({"kind": "npm", "package": "pkg", "version": "1.0.0"}),
        )
        .unwrap(),
        provenance: Provenance::Declared,
        items: vec![ItemRef {
            kind: ItemKind::Mcp,
            name: "srv".into(),
            digest: None,
        }],
        drafts: vec![],
        last_check: None,
        declined: Default::default(),
    };
    store(&state, &rec).await;
    let (_, body) = get_json(&app, "/admin/sources").await;
    let source = &body["sources"][0];
    assert_eq!(source["kind"], "declared");
    assert_eq!(source["version"], Value::Null);
    assert_eq!(source["installed_at"], Value::Null);
    assert_eq!(source["check"], Value::Null);
    assert_eq!(
        body["items"]["mcps"]["srv"],
        json!({"source_id": "decl-1", "label": "npm:pkg@1.0.0", "version": null, "update": null})
    );
}

fn sample_tree(root: &Path) {
    write(root, "alpha/SKILL.md", &skill_md("alpha", "first"));
    write(root, "alpha/refs/notes.md", "notes");
    write(root, "beta/SKILL.md", &skill_md("beta", "second"));
    write(root, "bad name/SKILL.md", &skill_md("bad name", "spaces"));
}

fn skill_entry<'a>(preview: &'a Value, path: &str) -> &'a Value {
    preview["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["source_path"] == path)
        .unwrap_or_else(|| panic!("no skill {path} in {preview}"))
}

#[tokio::test]
async fn local_skill_preview_lists_candidates_and_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (state, app) = app();
    put_skill(&state, "alpha", "mine").await;
    // beta は別の取り込み元が管理している。
    put_skill(&state, "beta", "theirs").await;
    store(
        &state,
        &record(
            "other",
            local_spec(Path::new("/elsewhere")),
            vec![skill_item("beta", None)],
        ),
    )
    .await;

    let (status, preview) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": local(dir.path())}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["origin"], local(dir.path()));
    assert_eq!(preview["resolved"]["concrete"], local(dir.path()));
    assert_eq!(preview["resolved"]["pin"]["kind"], "content");
    assert!(preview["version"].as_str().unwrap().starts_with("sha256:"));
    assert_eq!(preview["layout"], "skill_collection");
    assert_eq!(preview["existing_source_id"], Value::Null);
    assert_eq!(preview["mcp_drafts"], json!([]));

    let alpha = skill_entry(&preview, "alpha");
    assert_eq!(alpha["name"], "alpha");
    assert_eq!(alpha["description"], "first");
    assert_eq!(alpha["files"], 2);
    assert!(alpha["bytes"].as_u64().unwrap() > 0);
    assert_eq!(alpha["conflict"], "exists");
    assert_eq!(alpha["modified"], false);
    assert_eq!(skill_entry(&preview, "beta")["conflict"], "other_source");
    let bad = skill_entry(&preview, "bad name");
    assert_eq!(bad["conflict"], "invalid_name");
}

#[tokio::test]
async fn preview_without_conflicts_has_null_conflict() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "SKILL.md", &skill_md("solo", "only one"));
    let (_state, app) = app();
    let (status, preview) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": local(dir.path())}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["layout"], "single_skill");
    assert_eq!(preview["skills"][0]["conflict"], Value::Null);
}

#[tokio::test]
async fn preview_reports_existing_source_id_for_the_same_origin() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "SKILL.md", &skill_md("solo", "only one"));
    let (state, app) = app();
    store(&state, &record("src-9", local_spec(dir.path()), vec![])).await;
    let (_, preview) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": local(dir.path())}),
    )
    .await;
    assert_eq!(preview["existing_source_id"], "src-9");
}

#[tokio::test]
async fn preview_with_source_id_ignores_own_items_and_fills_modified() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (state, app) = app();
    put_skill(&state, "alpha", "edited by hand").await;
    put_skill(&state, "beta", "untouched").await;
    let rec = record(
        "src-1",
        local_spec(dir.path()),
        vec![
            skill_item("alpha", Some(&digest_of("original"))),
            skill_item("beta", Some(&digest_of("untouched"))),
        ],
    );
    store(&state, &rec).await;

    let (status, preview) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": local(dir.path()), "source_id": "src-1"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let alpha = skill_entry(&preview, "alpha");
    assert_eq!(alpha["conflict"], Value::Null);
    assert_eq!(alpha["modified"], true);
    let beta = skill_entry(&preview, "beta");
    assert_eq!(beta["conflict"], Value::Null);
    assert_eq!(beta["modified"], false);
    assert_eq!(preview["existing_source_id"], "src-1");
}

#[tokio::test]
async fn preview_with_unknown_source_id_is_404() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "SKILL.md", &skill_md("solo", "x"));
    let (_state, app) = app();
    let (status, _) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": local(dir.path()), "source_id": "nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn preview_plugin_shows_drafts_ignored_and_draft_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".claude-plugin/plugin.json",
        r#"{"name":"demo"}"#,
    );
    write(
        dir.path(),
        "skills/one/SKILL.md",
        &skill_md("one", "plugin skill"),
    );
    write(
        dir.path(),
        ".mcp.json",
        r#"{"mcpServers":{"srv":{"command":"node","args":["server.js"]},"fresh":{"url":"https://example.test/mcp","type":"http"}}}"#,
    );
    write(dir.path(), "commands/hello.md", "hi");
    let (state, app) = app();
    state.config.write().await.mcps.insert(
        "srv".into(),
        McpServer::Stdio {
            command: "mine".into(),
            args: vec![],
            env: Default::default(),
        },
    );

    let (status, preview) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": local(dir.path())}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["layout"], "claude_plugin");
    let drafts = preview["mcp_drafts"].as_array().unwrap();
    let srv = drafts.iter().find(|d| d["name"] == "srv").unwrap();
    let fresh = drafts.iter().find(|d| d["name"] == "fresh").unwrap();
    assert_eq!(srv["conflict"], "exists");
    assert_eq!(fresh["conflict"], Value::Null);
    assert!(srv["warnings"].is_array());
    assert_eq!(srv["server"]["type"], "stdio");
    let ignored = preview["ignored"].as_array().unwrap();
    assert!(
        ignored
            .iter()
            .any(|item| item["reason"].as_str().unwrap().contains("Commands")),
        "{ignored:?}"
    );
}

#[tokio::test]
async fn preview_lists_skipped_files_but_keeps_binary_ones() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "SKILL.md", &skill_md("solo", "x"));
    std::fs::write(dir.path().join("blob.bin"), [0xff, 0xfe, 0x00]).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("SKILL.md", dir.path().join("alias.md")).unwrap();
    let (_state, app) = app();
    let (status, preview) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": local(dir.path())}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let skipped = preview["skipped"].as_array().unwrap();
    assert!(
        !skipped
            .iter()
            .any(|item| item["path"].as_str().unwrap().ends_with("blob.bin")),
        "{skipped:?}"
    );
    assert_eq!(preview["skills"][0]["files"], 2);
    #[cfg(unix)]
    assert!(
        skipped
            .iter()
            .any(|item| item["path"] == "alias.md" && item["reason"] == "Link"),
        "{skipped:?}"
    );
}

#[tokio::test]
async fn preview_of_invalid_origin_is_422() {
    let (_state, app) = app();
    let (status, _) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": {"kind": "local", "path": "relative/dir"}}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn catalog_lists_plugins_with_support_flags() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".claude-plugin/marketplace.json",
        &json!({
            "name": "demo-market",
            "plugins": [
                {"name": "rel", "description": "relative one", "version": "1.2.0", "source": "./plugins/rel"},
                {"name": "gh", "source": {"source": "github", "repo": "o/r"}},
                {"name": "pk", "source": {"source": "npm", "package": "pkg"}},
                {"name": "other", "source": {"source": "url", "url": "https://example.test/x.git"}}
            ]
        })
        .to_string(),
    );
    let (_state, app) = app();
    let (status, body) = post_json(
        &app,
        "/admin/sources/catalog",
        json!({"location": {"kind": "local", "path": dir.path().to_str().unwrap()}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "demo-market");
    assert!(body["version"].as_str().unwrap().starts_with("sha256:"));
    let plugins = body["plugins"].as_array().unwrap();
    let find = |name: &str| plugins.iter().find(|p| p["name"] == name).unwrap();
    assert_eq!(
        find("rel"),
        &json!({"name": "rel", "description": "relative one", "version": "1.2.0", "source": "relative", "supported": true})
    );
    assert_eq!(find("gh")["source"], "github");
    assert_eq!(find("gh")["supported"], true);
    assert_eq!(find("pk")["source"], "npm");
    assert_eq!(find("other")["source"], "unsupported");
    assert_eq!(find("other")["supported"], false);
}

#[tokio::test]
async fn catalog_missing_file_is_404() {
    let dir = tempfile::tempdir().unwrap();
    let (_state, app) = app();
    let (status, _) = post_json(
        &app,
        "/admin/sources/catalog",
        json!({"location": {"kind": "local", "path": dir.path().to_str().unwrap()}}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn read_posts_require_csrf() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "SKILL.md", &skill_md("solo", "x"));
    let (_state, app) = app();
    for (path, body) in [
        (
            "/admin/sources/preview",
            json!({"origin": local(dir.path())}),
        ),
        (
            "/admin/sources/catalog",
            json!({"location": {"kind": "local", "path": dir.path().to_str().unwrap()}}),
        ),
    ] {
        let (status, _) = call(&app, "POST", path, Some(body), false).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
}

fn npm_origin() -> Value {
    json!({"kind": "npm", "package": "pkg"})
}

fn status_router(status: StatusCode) -> Router {
    Router::new().route(
        "/npm/pkg",
        get(move || async move { (status, "denied by upstream") }),
    )
}

#[tokio::test]
async fn upstream_unauthorized_is_not_401() {
    for upstream in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
        let fake = Fake::start(status_router(upstream)).await;
        let (_state, app) = app_against(&fake);
        let (status, body) = post_json(
            &app,
            "/admin/sources/preview",
            json!({"origin": npm_origin()}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{upstream}");
        assert!(body["detail"].as_str().unwrap().contains("unauthorized"));
    }
}

#[tokio::test]
async fn upstream_failure_is_502_and_rate_limit_is_429() {
    let fake = Fake::start(status_router(StatusCode::INTERNAL_SERVER_ERROR)).await;
    let (_state, app) = app_against(&fake);
    let (status, _) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": npm_origin()}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);

    let fake = Fake::start(status_router(StatusCode::TOO_MANY_REQUESTS)).await;
    let (_state, app) = app_against(&fake);
    let (status, _) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": npm_origin()}),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

    let fake = Fake::start(status_router(StatusCode::NOT_FOUND)).await;
    let (_state, app) = app_against(&fake);
    let (status, _) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": npm_origin()}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

const TOKEN: &str = "t0ken-123";

fn github_origin(reference: Option<&str>) -> Value {
    let mut origin = json!({"kind": "github", "repo": "o/r", "token_secret": "gh"});
    if let Some(reference) = reference {
        origin["reference"] = json!(reference);
    }
    origin
}

fn secrets_with_token(dir: &Path) -> SecretStore {
    let store = SecretStore::new(dir.join("secrets.json"), [7; 32]);
    store.set("gh", TOKEN, None).unwrap();
    store
}

async fn echo_authorization(headers: HeaderMap) -> (StatusCode, String) {
    let value = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    (StatusCode::INTERNAL_SERVER_ERROR, format!("saw {value}"))
}

#[tokio::test]
async fn token_never_in_error_body() {
    let secret_dir = tempfile::tempdir().unwrap();

    // 上流が Authorization を本文に出す 500。
    let fake = Fake::start(Router::new().route("/github/repos/o/r", get(echo_authorization))).await;
    let client = SourceClient::new(Endpoints::loopback(&fake.base));
    let (_state, app) = app_with(
        ConfigV2::default(),
        Some(client),
        Some(secrets_with_token(secret_dir.path())),
    );
    let (status, body) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": github_origin(None)}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(!body.to_string().contains(TOKEN), "{body}");

    // リダイレクト先のクエリにトークンが付く。
    let router = Router::new()
        .route(
            "/github/repos/o/r",
            get(|| async {
                (
                    StatusCode::FOUND,
                    [("location", "/github/moved?token=t0ken-123")],
                )
            }),
        )
        .route("/github/moved", get(echo_authorization));
    let fake = Fake::start(router).await;
    let client = SourceClient::new(Endpoints::loopback(&fake.base));
    let (_state, app) = app_with(
        ConfigV2::default(),
        Some(client),
        Some(secrets_with_token(secret_dir.path())),
    );
    let (status, body) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": github_origin(None)}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert!(!body.to_string().contains(TOKEN), "{body}");

    // 参照名にトークンと同じ文字列が入っていても、エラー本文には出さない。
    let router = Router::new().route("/github/repos/o/r", get(|| async { "{}" }));
    let fake = Fake::start(router).await;
    let client = SourceClient::new(Endpoints::loopback(&fake.base));
    let (_state, app) = app_with(
        ConfigV2::default(),
        Some(client),
        Some(secrets_with_token(secret_dir.path())),
    );
    let (status, body) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": github_origin(Some(TOKEN))}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!body.to_string().contains(TOKEN), "{body}");
}

#[tokio::test]
async fn missing_token_secret_is_422() {
    let (_state, app) = app();
    let (status, body) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": github_origin(None)}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["detail"].as_str().unwrap().contains("secret"));
}

/// 8 文字未満の Secret はサーバー共通の redact では伏せられないので、応答まで通して確かめる。
#[tokio::test]
async fn short_token_never_in_error_body() {
    const SHORT: &str = "tok-12";
    let secret_dir = tempfile::tempdir().unwrap();
    let store = SecretStore::new(secret_dir.path().join("secrets.json"), [7; 32]);
    store.set("gh", SHORT, None).unwrap();
    let router = Router::new().route("/github/repos/o/r", get(|| async { "{}" }));
    let fake = Fake::start(router).await;
    let client = SourceClient::new(Endpoints::loopback(&fake.base));
    let (_state, app) = app_with(ConfigV2::default(), Some(client), Some(store));
    let (status, body) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": github_origin(Some(SHORT))}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!body.to_string().contains(SHORT), "{body}");
}
