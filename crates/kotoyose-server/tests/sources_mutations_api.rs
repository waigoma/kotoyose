//! 取り込み元の変更系 API (インストール・更新・確認・忘却・下書き・宣言・改名追従) の検証。
//! ネットワークは使わず、ローカルの一時ディレクトリと 127.0.0.1 のフェイク上流だけを使う。
mod sources_common;

use axum::{Router, http::StatusCode, routing::get};
use kotoyose_domain::{ConfigV2, McpServer};
use kotoyose_sources::model::{CheckResult, GithubSpec, SourceSpec, UpdateState};
use kotoyose_sources::{SourceClient, policy::Endpoints};
use kotoyose_storage::LibraryKind;
use serde_json::{Value, json};
use sources_common::*;
use std::path::Path;

fn sample_tree(root: &Path) {
    write(root, "alpha/SKILL.md", &skill_md("alpha", "first"));
    write(root, "beta/SKILL.md", &skill_md("beta", "second"));
}

fn plugin_tree(root: &Path) {
    write(root, ".claude-plugin/plugin.json", r#"{"name":"demo"}"#);
    write(
        root,
        "skills/one/SKILL.md",
        &skill_md("one", "plugin skill"),
    );
    write(
        root,
        ".mcp.json",
        r#"{"mcpServers":{"srv":{"command":"node","args":["server.js"]}}}"#,
    );
}

async fn preview(app: &Router, root: &Path, source_id: Option<&str>) -> Value {
    let mut body = json!({"origin": local(root)});
    if let Some(id) = source_id {
        body["source_id"] = json!(id);
    }
    let (status, preview) = post_json(app, "/admin/sources/preview", body).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    preview
}

fn picks(names: &[&str]) -> Value {
    Value::Array(
        names
            .iter()
            .map(|name| json!({"source_path": name, "name": name}))
            .collect(),
    )
}

async fn install(app: &Router, root: &Path, names: &[&str], drafts: &[&str]) -> Value {
    let skills = picks(names);
    install_picked(app, root, skills, drafts).await
}

/// プラグイン形式のツリーではスキルの `source_path` が `skills/<name>` になる。
async fn install_plugin(app: &Router, root: &Path, drafts: &[&str]) -> Value {
    let skills = json!([{"source_path": "skills/one", "name": "one"}]);
    install_picked(app, root, skills, drafts).await
}

async fn install_picked(app: &Router, root: &Path, skills: Value, drafts: &[&str]) -> Value {
    let preview = preview(app, root, None).await;
    let (status, body) = post_json(
        app,
        "/admin/sources",
        json!({
            "origin": local(root),
            "resolved": preview["resolved"],
            "skills": skills,
            "mcp_drafts": drafts,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

async fn call_empty(app: &Router, method: &str, path: &str) -> (StatusCode, Value) {
    call(app, method, path, None, true).await
}

#[tokio::test]
async fn local_skill_preview_install_and_list() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (state, app) = app();
    let body = install(&app, dir.path(), &["alpha"], &[]).await;
    let source = &body["source"];
    assert_eq!(source["kind"], "imported");
    assert_eq!(source["origin"], local(dir.path()));
    assert_eq!(
        source["items"],
        json!([{"kind": "skill", "name": "alpha", "present": true, "modified": false}])
    );
    assert!(state.config.read().await.skills.contains_key("alpha"));
    let docs = state
        .library
        .get_all(LibraryKind::Skills, "alpha")
        .await
        .unwrap();
    assert_eq!(docs.len(), 1);

    let (_, list) = get_json(&app, "/admin/sources").await;
    assert_eq!(list["sources"][0]["id"], source["id"]);
    assert_eq!(list["items"]["skills"]["alpha"]["source_id"], source["id"]);

    // 同じ取得元の再インストールは Update を促す 409。
    let preview = preview(&app, dir.path(), None).await;
    assert_eq!(preview["existing_source_id"], source["id"]);
    let (status, _) = post_json(
        &app,
        "/admin/sources",
        json!({
            "origin": local(dir.path()),
            "resolved": preview["resolved"],
            "skills": picks(&["alpha"]),
            "mcp_drafts": [],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn rename_skill_follows_provenance() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (_state, app) = app();
    let body = install(&app, dir.path(), &["alpha"], &[]).await;
    let (status, renamed) = post_json(
        &app,
        "/admin/library/skills/alpha/rename",
        json!({"name": "alpha-2"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    let (_, list) = get_json(&app, "/admin/sources").await;
    let items = &list["sources"][0]["items"];
    assert_eq!(items[0]["name"], "alpha-2");
    assert_eq!(items[0]["present"], true);
    assert_eq!(items[0]["modified"], false);
    assert_eq!(
        list["items"]["skills"]["alpha-2"]["source_id"],
        body["source"]["id"]
    );
    assert!(list["items"]["skills"].get("alpha").is_none());
}

#[tokio::test]
async fn rename_mcp_follows_provenance() {
    let (state, app) = app();
    state.config.write().await.mcps.insert(
        "srv".into(),
        McpServer::Stdio {
            command: "run".into(),
            args: vec![],
            env: Default::default(),
        },
    );
    let (status, body) = call(
        &app,
        "PUT",
        "/admin/mcp-origins/srv",
        Some(json!({"origin": {"kind": "npm", "package": "pkg", "version": "1.0.0"}})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = post_json(&app, "/admin/mcps/srv/rename", json!({"name": "srv-2"})).await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = get_json(&app, "/admin/sources").await;
    assert_eq!(list["sources"][0]["items"][0]["name"], "srv-2");
    assert_eq!(list["sources"][0]["items"][0]["present"], true);
    assert_eq!(
        list["items"]["mcps"]["srv-2"]["source_id"],
        body["source"]["id"]
    );
}

#[tokio::test]
async fn local_change_after_preview_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (state, app) = app();
    let installed = install(&app, dir.path(), &["alpha", "beta"], &[]).await;
    let id = installed["source"]["id"].as_str().unwrap().to_owned();

    // プレビューの後に、Library 側でスキルを編集する。
    write(
        dir.path(),
        "alpha/SKILL.md",
        &skill_md("alpha", "upstream v2"),
    );
    let preview = preview(&app, dir.path(), Some(&id)).await;
    state
        .library
        .replace_all(
            LibraryKind::Skills,
            "alpha",
            &[("SKILL.md".to_owned(), "edited by hand".into())],
        )
        .await
        .unwrap();
    let url = format!("/admin/sources/{id}/update");
    let body = |local_changes: Option<&str>| {
        let mut body = json!({
            "resolved": preview["resolved"],
            "skills": picks(&["alpha", "beta"]),
            "mcp_drafts": [],
        });
        if let Some(choice) = local_changes {
            body["local_changes"] = json!(choice);
        }
        body
    };

    let (status, error) = post_json(&app, &url, body(None)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert!(error["detail"].as_str().unwrap().contains("alpha"));
    // 拒否された更新は何も書き換えない。
    let docs = state
        .library
        .get_all(LibraryKind::Skills, "alpha")
        .await
        .unwrap();
    assert_eq!(docs[0].content, "edited by hand");

    let (status, kept) = post_json(&app, &url, body(Some("keep"))).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["detached"], json!([]));
    let docs = state
        .library
        .get_all(LibraryKind::Skills, "alpha")
        .await
        .unwrap();
    assert_eq!(docs[0].content, "edited by hand");

    let (status, over) = post_json(&app, &url, body(Some("overwrite"))).await;
    assert_eq!(status, StatusCode::OK, "{over}");
    let docs = state
        .library
        .get_all(LibraryKind::Skills, "alpha")
        .await
        .unwrap();
    assert!(
        docs[0].content.as_text().unwrap().contains("upstream v2"),
        "{:?}",
        docs[0].content
    );
    assert_eq!(over["source"]["items"][0]["modified"], false);
}

#[tokio::test]
async fn update_reports_detached_items() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (_state, app) = app();
    let installed = install(&app, dir.path(), &["alpha", "beta"], &[]).await;
    let id = installed["source"]["id"].as_str().unwrap();
    let preview = preview(&app, dir.path(), Some(id)).await;
    let (status, body) = post_json(
        &app,
        &format!("/admin/sources/{id}/update"),
        json!({"resolved": preview["resolved"], "skills": picks(&["alpha"]), "mcp_drafts": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["detached"], json!([{"kind": "skill", "name": "beta"}]));
}

#[tokio::test]
async fn update_refuses_an_origin_that_differs_from_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    sample_tree(other.path());
    let (state, app) = app();
    let installed = install(&app, dir.path(), &["alpha"], &[]).await;
    let id = installed["source"]["id"].as_str().unwrap();
    let preview = preview(&app, other.path(), None).await;
    let (status, body) = post_json(
        &app,
        &format!("/admin/sources/{id}/update"),
        json!({
            "origin": local(other.path()),
            "resolved": preview["resolved"],
            "skills": picks(&["alpha"]),
            "mcp_drafts": [],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // origin を送らなくても、別の取得元で解決した resolved は取得時に弾かれる。
    let (status, _) = post_json(
        &app,
        &format!("/admin/sources/{id}/update"),
        json!({"resolved": preview["resolved"], "skills": picks(&["alpha"]), "mcp_drafts": []}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let docs = state
        .library
        .get_all(LibraryKind::Skills, "alpha")
        .await
        .unwrap();
    assert!(docs[0].content.as_text().unwrap().contains("first"));
}

#[tokio::test]
async fn update_of_unknown_source_is_404() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (_state, app) = app();
    let preview = preview(&app, dir.path(), None).await;
    let (status, _) = post_json(
        &app,
        "/admin/sources/nope/update",
        json!({"resolved": preview["resolved"], "skills": [], "mcp_drafts": []}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn check_local_source_reports_available_after_edit_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (_state, app) = app();
    let installed = install(&app, dir.path(), &["alpha"], &[]).await;
    let id = installed["source"]["id"].as_str().unwrap();

    let (status, body) = call_empty(&app, "POST", &format!("/admin/sources/{id}/check")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["check"]["state"], "up_to_date");

    write(dir.path(), "alpha/SKILL.md", &skill_md("alpha", "changed"));
    let (status, body) = call_empty(&app, "POST", &format!("/admin/sources/{id}/check")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["check"]["state"], "available");
    assert!(body["check"]["latest"].is_string());
    assert!(body["check"]["checked_at"].is_string());

    // 結果は保存され、一覧と項目の要約に反映される。
    let (_, list) = get_json(&app, "/admin/sources").await;
    assert_eq!(list["sources"][0]["check"]["state"], "available");
    assert_eq!(list["items"]["skills"]["alpha"]["update"], "available");
}

/// 取り込みと Update の直後に確認を済ませ、最新なら Up to date と表示できる。
#[tokio::test]
async fn install_and_update_record_a_fresh_check() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (_state, app) = app();
    let installed = install(&app, dir.path(), &["alpha"], &[]).await;
    let id = installed["source"]["id"].as_str().unwrap();
    assert_eq!(
        installed["source"]["check"]["state"], "up_to_date",
        "{installed}"
    );

    write(dir.path(), "alpha/SKILL.md", &skill_md("alpha", "changed"));
    let (_, checked) = call_empty(&app, "POST", &format!("/admin/sources/{id}/check")).await;
    assert_eq!(checked["check"]["state"], "available");

    let preview = preview(&app, dir.path(), Some(id)).await;
    let (status, body) = post_json(
        &app,
        &format!("/admin/sources/{id}/update"),
        json!({"resolved": preview["resolved"], "skills": picks(&["alpha"]), "mcp_drafts": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["source"]["check"]["state"], "up_to_date", "{body}");
    let (_, list) = get_json(&app, "/admin/sources").await;
    assert_eq!(list["sources"][0]["check"]["state"], "up_to_date");
    assert_eq!(list["items"]["skills"]["alpha"]["update"], "up_to_date");
}

#[tokio::test]
async fn check_all_saves_each_result_and_survives_a_failing_source() {
    let good = tempfile::tempdir().unwrap();
    sample_tree(good.path());
    let (state, app) = app();
    let installed = install(&app, good.path(), &["alpha"], &[]).await;
    let good_id = installed["source"]["id"].as_str().unwrap().to_owned();
    // 取得元のフォルダが消えた記録。
    let gone = tempfile::tempdir().unwrap();
    sample_tree(gone.path());
    let gone_installed = install(&app, gone.path(), &["beta"], &[]).await;
    let gone_id = gone_installed["source"]["id"].as_str().unwrap().to_owned();
    let gone_path = gone.path().to_path_buf();
    drop(gone);
    assert!(!gone_path.exists());

    let (status, body) = call_empty(&app, "POST", "/admin/sources/check").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["checks"][&good_id]["state"], "up_to_date");
    assert_eq!(body["checks"][&gone_id]["state"], "unknown");
    let saved = state.source_store.get(&good_id).await.unwrap().unwrap();
    assert_eq!(saved.record["last_check"]["state"]["state"], "up_to_date");
}

#[tokio::test]
async fn check_all_records_a_failed_check_over_a_stale_success() {
    let (state, app) = app();
    // Secret が無いので確認はエラーになる。以前の成功結果が残っている。
    let origin = SourceSpec::Github(GithubSpec {
        repo: "o/r".into(),
        reference: None,
        path: None,
        token_secret: Some("absent".into()),
    });
    let mut stale = record("stale", origin, vec![]);
    stale.last_check = Some(CheckResult {
        checked_at: chrono::Utc::now() - chrono::Duration::days(1),
        state: UpdateState::UpToDate,
    });
    store(&state, &stale).await;

    let (status, body) = call_empty(&app, "POST", "/admin/sources/check").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["checks"]["stale"]["state"], "unknown");
    let saved = state.source_store.get("stale").await.unwrap().unwrap();
    let last = &saved.record["last_check"]["state"];
    assert_eq!(last["state"], "unknown");
    assert!(last["reason"].as_str().is_some_and(|r| !r.is_empty()));
}

#[tokio::test]
async fn check_of_unknown_source_is_404() {
    let (_state, app) = app();
    let (status, _) = call_empty(&app, "POST", "/admin/sources/nope/check").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

fn npm_registry(latest: &'static str) -> Router {
    Router::new().route(
        "/npm/pkg",
        get(move || async move {
            axum::Json(json!({"dist-tags": {"latest": latest}, "versions": {}}))
        }),
    )
}

#[tokio::test]
async fn npm_declared_origin_check_available() {
    let fake = Fake::start(npm_registry("2.0.0")).await;
    let client = SourceClient::new(Endpoints::loopback(&fake.base));
    let (state, app) = app_with(ConfigV2::default(), Some(client), None);
    state.config.write().await.mcps.insert(
        "srv".into(),
        McpServer::Stdio {
            command: "run".into(),
            args: vec![],
            env: Default::default(),
        },
    );
    let (status, put) = call(
        &app,
        "PUT",
        "/admin/mcp-origins/srv",
        Some(json!({"origin": {"kind": "npm", "package": "pkg", "version": "1.0.0"}})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["source"]["kind"], "declared");
    let id = put["source"]["id"].as_str().unwrap();
    let (status, body) = call_empty(&app, "POST", &format!("/admin/sources/{id}/check")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["check"]["state"], "available");
    assert_eq!(body["check"]["latest"], "2.0.0");
}

#[tokio::test]
async fn declared_origin_set_replace_and_clear() {
    let (state, app) = app();
    state.config.write().await.mcps.insert(
        "srv".into(),
        McpServer::Stdio {
            command: "run".into(),
            args: vec![],
            env: Default::default(),
        },
    );
    let put = |origin: Value| {
        let app = app.clone();
        async move {
            call(
                &app,
                "PUT",
                "/admin/mcp-origins/srv",
                Some(json!({"origin": origin})),
                true,
            )
            .await
        }
    };
    let (status, first) = put(json!({"kind": "npm", "package": "pkg"})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, second) = put(json!({"kind": "github", "repo": "o/r", "reference": "v1"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["source"]["id"], second["source"]["id"]);
    assert_eq!(second["source"]["origin"]["kind"], "github");
    // local は宣言できない。
    let (status, _) = put(json!({"kind": "local", "path": "/tmp"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // 未登録の MCP は 404。
    let (status, _) = call(
        &app,
        "PUT",
        "/admin/mcp-origins/missing",
        Some(json!({"origin": {"kind": "npm", "package": "pkg"}})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) = call_empty(&app, "DELETE", "/admin/mcp-origins/srv").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"status": "ok"}));
    assert!(state.config.read().await.mcps.contains_key("srv"));
    let (status, _) = call_empty(&app, "DELETE", "/admin/mcp-origins/srv").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, list) = get_json(&app, "/admin/sources").await;
    assert_eq!(list["sources"], json!([]));
}

#[tokio::test]
async fn forget_detaches_items_and_keeps_them_installed() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (state, app) = app();
    let installed = install(&app, dir.path(), &["alpha", "beta"], &[]).await;
    let id = installed["source"]["id"].as_str().unwrap();
    let (status, body) = call_empty(&app, "DELETE", &format!("/admin/sources/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["detached"],
        json!([
            {"kind": "skill", "name": "alpha"},
            {"kind": "skill", "name": "beta"},
        ])
    );
    assert!(state.config.read().await.skills.contains_key("alpha"));
    let (status, _) = call_empty(&app, "DELETE", &format!("/admin/sources/{id}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn drafts_enable_under_a_new_name_and_discard() {
    let dir = tempfile::tempdir().unwrap();
    plugin_tree(dir.path());
    write(
        dir.path(),
        ".mcp.json",
        r#"{"mcpServers":{"srv":{"command":"node","args":["server.js"]},"other":{"command":"node","args":["o.js"]}}}"#,
    );
    let (state, app) = app();
    let installed = install_plugin(&app, dir.path(), &["srv", "other"]).await;
    let id = installed["source"]["id"].as_str().unwrap();
    assert_eq!(installed["source"]["drafts"].as_array().unwrap().len(), 2);
    // 下書きは config.mcps に入らない。
    assert!(state.config.read().await.mcps.is_empty());

    let url = format!("/admin/sources/{id}/drafts/srv/enable");
    let (status, body) = post_json(&app, &url, json!({"name": "my-srv"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"name": "my-srv"}));
    assert!(state.config.read().await.mcps.contains_key("my-srv"));
    // 有効化済みの下書きは消える。もう一度は 404。
    let (status, _) = post_json(&app, &url, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) =
        call_empty(&app, "DELETE", &format!("/admin/sources/{id}/drafts/other")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"status": "ok"}));
    let (status, _) =
        call_empty(&app, "DELETE", &format!("/admin/sources/{id}/drafts/other")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, list) = get_json(&app, "/admin/sources").await;
    assert_eq!(list["sources"][0]["drafts"], json!([]));
    assert_eq!(list["items"]["mcps"]["my-srv"]["source_id"], id);
}

#[tokio::test]
async fn enabling_a_draft_over_an_existing_mcp_is_409() {
    let dir = tempfile::tempdir().unwrap();
    plugin_tree(dir.path());
    let (state, app) = app();
    let installed = install_plugin(&app, dir.path(), &["srv"]).await;
    let id = installed["source"]["id"].as_str().unwrap();
    state.config.write().await.mcps.insert(
        "srv".into(),
        McpServer::Stdio {
            command: "mine".into(),
            args: vec![],
            env: Default::default(),
        },
    );
    let (status, _) = post_json(
        &app,
        &format!("/admin/sources/{id}/drafts/srv/enable"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn install_with_a_conflicting_name_is_409_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (state, app) = app();
    put_skill(&state, "alpha", "mine").await;
    let preview = preview(&app, dir.path(), None).await;
    let (status, _) = post_json(
        &app,
        "/admin/sources",
        json!({
            "origin": local(dir.path()),
            "resolved": preview["resolved"],
            "skills": picks(&["alpha"]),
            "mcp_drafts": [],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (_, list) = get_json(&app, "/admin/sources").await;
    assert_eq!(list["sources"], json!([]));
}

#[tokio::test]
async fn preview_leaves_config_library_and_source_store_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (state, app) = app();
    put_skill(&state, "other", "mine").await;
    let installed = install(&app, dir.path(), &["alpha"], &[]).await;
    let id = installed["source"]["id"].as_str().unwrap().to_owned();
    write(dir.path(), "alpha/SKILL.md", &skill_md("alpha", "changed"));

    let snapshot = || async {
        let config = serde_json::to_value(&*state.config.read().await).unwrap();
        let mut library = Vec::new();
        for name in ["alpha", "beta", "other"] {
            library.push(
                state
                    .library
                    .get_all(LibraryKind::Skills, name)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|doc| (doc.path, doc.content))
                    .collect::<Vec<_>>(),
            );
        }
        let records: Vec<_> = state
            .source_store
            .list()
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.record)
            .collect();
        (config, library, records)
    };
    let before = snapshot().await;
    preview(&app, dir.path(), None).await;
    preview(&app, dir.path(), Some(&id)).await;
    assert_eq!(snapshot().await, before);
}

#[tokio::test]
async fn mutations_require_csrf() {
    let dir = tempfile::tempdir().unwrap();
    sample_tree(dir.path());
    let (_state, app) = app();
    let installed = install(&app, dir.path(), &["alpha"], &[]).await;
    let id = installed["source"]["id"].as_str().unwrap();
    let resolved = preview(&app, dir.path(), None).await["resolved"].clone();
    let origin = json!({"kind": "npm", "package": "pkg"});
    for (method, path, body) in [
        (
            "POST",
            "/admin/sources".to_owned(),
            Some(
                json!({"origin": local(dir.path()), "resolved": resolved, "skills": [], "mcp_drafts": []}),
            ),
        ),
        (
            "POST",
            format!("/admin/sources/{id}/update"),
            Some(json!({"resolved": resolved, "skills": [], "mcp_drafts": []})),
        ),
        (
            "POST",
            format!("/admin/sources/{id}/check"),
            Some(json!({})),
        ),
        ("POST", "/admin/sources/check".to_owned(), Some(json!({}))),
        ("DELETE", format!("/admin/sources/{id}"), None),
        (
            "POST",
            format!("/admin/sources/{id}/drafts/x/enable"),
            Some(json!({})),
        ),
        ("DELETE", format!("/admin/sources/{id}/drafts/x"), None),
        (
            "PUT",
            "/admin/mcp-origins/srv".to_owned(),
            Some(json!({"origin": origin})),
        ),
        ("DELETE", "/admin/mcp-origins/srv".to_owned(), None),
    ] {
        let (status, _) = call(&app, method, &path, body, false).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    // どれも何も変えていない。
    let (_, list) = get_json(&app, "/admin/sources").await;
    assert_eq!(list["sources"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn mutations_require_admin_login() {
    let (state, app) = app_requiring_login();
    for (method, path, body) in [
        ("POST", "/admin/sources", Some(json!({}))),
        ("POST", "/admin/sources/check", Some(json!({}))),
        ("DELETE", "/admin/sources/x", None),
        (
            "PUT",
            "/admin/mcp-origins/srv",
            Some(json!({"origin": {"kind": "npm", "package": "pkg"}})),
        ),
        ("DELETE", "/admin/mcp-origins/srv", None),
    ] {
        // CSRF ヘッダーがあっても、ログインしていなければ 401。
        let (status, _) = call(&app, method, path, body, true).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    assert!(state.source_store.list().await.unwrap().is_empty());
}
