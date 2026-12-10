//! Library 管理 API (管理型 / リンク型、取り込み、改名、削除) の検証。
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::{Alias, ConfigV2, PromptFile, SkillDef, Toolset};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::{LibraryKind, StoragePool};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use tower::ServiceExt;

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    csrf: bool,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost");
    if csrf {
        req = req.header("x-kotoyose-admin", "1");
    }
    let req = match body {
        Some(body) => req
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn get(app: &Router, path: &str) -> (StatusCode, Value) {
    call(app, "GET", path, None, false).await
}
async fn put(app: &Router, path: &str, body: Value) -> (StatusCode, Value) {
    call(app, "PUT", path, Some(body), true).await
}
async fn post(app: &Router, path: &str) -> (StatusCode, Value) {
    call(app, "POST", path, Some(json!({})), true).await
}
async fn delete(app: &Router, path: &str) -> (StatusCode, Value) {
    call(app, "DELETE", path, None, true).await
}

fn app_with(config: ConfigV2, config_path: Option<&Path>) -> (Arc<AppState>, Router) {
    let state = AppState::new(
        config,
        config_path.map(Path::to_owned),
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    (state.clone(), build_router(state))
}

fn linked_prompt(path: &Path) -> PromptFile {
    PromptFile {
        path: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    }
}
fn linked_skill(path: &Path) -> SkillDef {
    SkillDef {
        path: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    }
}

#[tokio::test]
async fn managed_prompt_and_skill_lifecycle_through_crud_and_library_api() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yml");
    let (state, app) = app_with(ConfigV2::default(), Some(&config_path));

    // path なしの作成は管理型。初期本文を受け付ける。
    let (status, body) = put(
        &app,
        "/admin/prompts/butler",
        json!({"description":"desc","content":"hello","path":""}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["mode"], "managed");
    let yaml = std::fs::read_to_string(&config_path).unwrap();
    assert!(yaml.contains("butler"));
    assert!(!yaml.contains("path"), "{yaml}");
    assert!(!yaml.contains("hello"), "{yaml}");

    let (status, body) = get(&app, "/admin/library/prompts/butler").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["kind"], "prompts");
    assert_eq!(body["mode"], "managed");
    assert_eq!(body["description"], "desc");
    assert_eq!(body["content"], "hello");
    assert_eq!(body["exists"], true);
    assert_eq!(body["storage"], "memory");
    assert!(body.get("path").is_none());

    // 本文の更新。CSRF ヘッダーがなければ拒否する。
    let (status, _) = call(
        &app,
        "PUT",
        "/admin/library/prompts/butler/content",
        Some(json!({"content":"blocked"})),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = put(
        &app,
        "/admin/library/prompts/butler/content",
        json!({"content":"updated"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        get(&app, "/admin/library/prompts/butler").await.1["content"],
        "updated"
    );
    // description だけの更新は既存の本文を保つ。
    let (status, _) = put(&app, "/admin/prompts/butler", json!({"description":"new"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        get(&app, "/admin/library/prompts/butler").await.1["content"],
        "updated"
    );
    // 大きすぎる本文は拒否する。
    let (status, _) = put(
        &app,
        "/admin/library/prompts/butler/content",
        json!({"content":"x".repeat(kotoyose_storage::library::MAX_FILE_BYTES + 1)}),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    // 管理型 skill は空の SKILL.md を持って作られる。
    let (status, _) = put(&app, "/admin/skills/tree", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = get(&app, "/admin/library/skills/tree").await;
    assert_eq!(body["content"], "");
    assert_eq!(body["files"].as_array().unwrap().len(), 1);
    assert_eq!(body["files"][0]["path"], "SKILL.md");

    let (status, _) = put(
        &app,
        "/admin/library/skills/tree/files/references/guide.md",
        json!({"content":"guide"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = get(&app, "/admin/library/skills/tree/files/references/guide.md").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["content"], "guide");
    assert_eq!(body["size"], 5);
    let (_, body) = get(&app, "/admin/library/skills/tree").await;
    assert_eq!(body["files"].as_array().unwrap().len(), 2);

    // パストラバーサル・バックスラッシュ・絶対パスは拒否する。
    for bad in ["a/%2E%2E/b", "%2E%2E/x", "a%5Cb", "a//b", "C:%5Cx"] {
        let (status, _) = put(
            &app,
            &format!("/admin/library/skills/tree/files/{bad}"),
            json!({"content":"x"}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    let (status, _) = delete(&app, "/admin/library/skills/tree/files/SKILL.md").await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = delete(&app, "/admin/library/skills/tree/files/references/guide.md").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = get(&app, "/admin/library/skills/tree/files/references/guide.md").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 未知の kind と未登録の項目。
    assert_eq!(
        get(&app, "/admin/library/agents/x").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&app, "/admin/library/prompts/missing").await.0,
        StatusCode::NOT_FOUND
    );

    // 削除は本文も消す。
    let (status, body) = delete(&app, "/admin/prompts/butler").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["deleted_documents"], 1);
    assert!(
        state
            .library
            .get(LibraryKind::Prompts, "butler", "")
            .await
            .unwrap()
            .is_none()
    );
    // リンク型で content を同時に送るのは拒否する。
    let (status, _) = put(
        &app,
        "/admin/prompts/linked",
        json!({"path":"/tmp/x.md","content":"x"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn rename_moves_documents_and_alias_references() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yml");
    let mut config: ConfigV2 = ConfigV2::from_yaml_str(
        "version: 2\nconnections:\n  local: {driver: openai, auth: {kind: local_llm, base_url: 'http://localhost:9'}}\n",
    )
    .unwrap();
    config.skills.insert("old".into(), SkillDef::default());
    config.skills.insert("taken".into(), SkillDef::default());
    config.aliases.insert(
        "agent".into(),
        Alias {
            connection: "local".into(),
            model: "m".into(),
            skills: vec!["old".into()],
            ..Default::default()
        },
    );
    let (state, app) = app_with(config, Some(&config_path));
    state
        .library
        .put(LibraryKind::Skills, "old", "SKILL.md", "body")
        .await
        .unwrap();
    state
        .library
        .put(LibraryKind::Skills, "old", "a.md", "a")
        .await
        .unwrap();

    let (status, _) = call(
        &app,
        "POST",
        "/admin/library/skills/old/rename",
        Some(json!({"name":"taken"})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = call(
        &app,
        "POST",
        "/admin/library/skills/old/rename",
        Some(json!({"name":"../bad"})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, body) = call(
        &app,
        "POST",
        "/admin/library/skills/old/rename",
        Some(json!({"name":"new"})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["moved_documents"], 2);
    let config = state.config.read().await.clone();
    assert!(!config.skills.contains_key("old"));
    assert_eq!(config.aliases["agent"].skills, ["new"]);
    assert_eq!(
        get(&app, "/admin/library/skills/new").await.1["content"],
        "body"
    );
    assert_eq!(
        get(&app, "/admin/library/skills/old").await.0,
        StatusCode::NOT_FOUND
    );
    let saved = ConfigV2::from_yaml_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(saved.aliases["agent"].skills, ["new"]);
}

/// 参照されている項目 (リンク先が消えたものを含む) も削除でき、alias / toolset の参照は外れる。
#[tokio::test]
async fn delete_detaches_alias_and_toolset_references() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yml");
    let mut config: ConfigV2 = ConfigV2::from_yaml_str(
        "version: 2\nconnections:\n  local: {driver: openai, auth: {kind: local_llm, base_url: 'http://localhost:9'}}\n",
    )
    .unwrap();
    config.skills.insert(
        "gone".into(),
        linked_skill(&dir.path().join("missing/SKILL.md")),
    );
    config.skills.insert("kept".into(), SkillDef::default());
    config.prompts.insert("rules".into(), PromptFile::default());
    config.aliases.insert(
        "agent".into(),
        Alias {
            connection: "local".into(),
            model: "m".into(),
            skills: vec!["gone".into(), "kept".into()],
            prompts: vec!["rules".into()],
            ..Default::default()
        },
    );
    config.toolsets.insert(
        "kit".into(),
        Toolset {
            skills: vec!["kept".into(), "gone".into()],
            prompts: vec!["rules".into()],
            ..Default::default()
        },
    );
    let (state, app) = app_with(config, Some(&config_path));

    let (status, body) = delete(&app, "/admin/skills/gone").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = delete(&app, "/admin/prompts/rules").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let config = state.config.read().await.clone();
    assert!(!config.skills.contains_key("gone"));
    assert!(!config.prompts.contains_key("rules"));
    assert_eq!(config.aliases["agent"].skills, ["kept"]);
    assert!(config.aliases["agent"].prompts.is_empty());
    assert_eq!(config.toolsets["kit"].skills, ["kept"]);
    assert!(config.toolsets["kit"].prompts.is_empty());
    let saved = ConfigV2::from_yaml_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(saved.aliases["agent"].skills, ["kept"]);
    assert_eq!(saved.toolsets["kit"].skills, ["kept"]);
}

#[tokio::test]
async fn linked_prompt_writes_atomically_and_refuses_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("prompt.md");
    std::fs::write(&file, "on disk").unwrap();
    let mut config = ConfigV2::default();
    config.prompts.insert("linked".into(), linked_prompt(&file));
    config
        .prompts
        .insert("missing".into(), linked_prompt(&dir.path().join("new.md")));
    #[cfg(unix)]
    {
        let target = dir.path().join("target.md");
        std::fs::write(&target, "target").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("link.md")).unwrap();
        config
            .prompts
            .insert("link".into(), linked_prompt(&dir.path().join("link.md")));
    }
    let (_, app) = app_with(config, None);

    let (status, body) = get(&app, "/admin/library/prompts/linked").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["mode"], "linked");
    assert_eq!(body["target"], "file");
    assert_eq!(body["exists"], true);
    assert_eq!(body["content"], "on disk");
    assert_eq!(body["path"], file.to_string_lossy().as_ref());

    let (status, _) = put(
        &app,
        "/admin/library/prompts/linked/content",
        json!({"content":"rewritten"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "rewritten");
    // 一時ファイルを残さない。
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty());

    // 存在しないリンク先は exists=false。親ディレクトリがあれば書き込みで作る。
    let (_, body) = get(&app, "/admin/library/prompts/missing").await;
    assert_eq!(body["exists"], false);
    assert_eq!(body["content"], Value::Null);
    let (status, _) = put(
        &app,
        "/admin/library/prompts/missing/content",
        json!({"content":"created"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("new.md")).unwrap(),
        "created"
    );

    #[cfg(unix)]
    {
        let (status, _) = put(
            &app,
            "/admin/library/prompts/link/content",
            json!({"content":"via link"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("target.md")).unwrap(),
            "target"
        );
    }
}

#[tokio::test]
async fn linked_skill_directory_files_are_contained() {
    let dir = tempfile::tempdir().unwrap();
    let skill = dir.path().join("skill");
    std::fs::create_dir_all(skill.join("references")).unwrap();
    std::fs::write(skill.join("SKILL.md"), "main").unwrap();
    std::fs::write(skill.join("references/a.md"), "ref").unwrap();
    let single = dir.path().join("single.md");
    std::fs::write(&single, "single").unwrap();
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("secret.md"), "outside").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("secret.md"), skill.join("link.md")).unwrap();
        std::os::unix::fs::symlink(&outside, skill.join("escape")).unwrap();
    }
    let mut config = ConfigV2::default();
    config.skills.insert("dir".into(), linked_skill(&skill));
    config.skills.insert("single".into(), linked_skill(&single));
    let (_, app) = app_with(config, None);

    let (status, body) = get(&app, "/admin/library/skills/dir").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["target"], "directory");
    assert_eq!(body["content"], "main");
    let paths: Vec<_> = body["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_owned())
        .collect();
    // symlink は一覧に含めない。
    assert_eq!(paths, ["SKILL.md", "references/a.md"]);

    let (status, _) = put(
        &app,
        "/admin/library/skills/dir/content",
        json!({"content":"main v2"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(skill.join("SKILL.md")).unwrap(),
        "main v2"
    );
    let (status, _) = put(
        &app,
        "/admin/library/skills/dir/files/scripts/new/run.sh",
        json!({"content":"echo"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(skill.join("scripts/new/run.sh")).unwrap(),
        "echo"
    );
    let (status, body) = get(&app, "/admin/library/skills/dir/files/references/a.md").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["content"], "ref");
    let (status, _) = delete(&app, "/admin/library/skills/dir/files/references/a.md").await;
    assert_eq!(status, StatusCode::OK);
    assert!(!skill.join("references/a.md").exists());

    #[cfg(unix)]
    {
        for path in ["link.md", "escape/secret.md", "escape/new.md"] {
            for method in ["GET", "PUT", "DELETE"] {
                let body = (method == "PUT").then(|| json!({"content":"x"}));
                let (status, _) = call(
                    &app,
                    method,
                    &format!("/admin/library/skills/dir/files/{path}"),
                    body,
                    true,
                )
                .await;
                assert!(
                    matches!(status, StatusCode::CONFLICT | StatusCode::FORBIDDEN),
                    "{method} {path}: {status}"
                );
            }
        }
        assert_eq!(
            std::fs::read_to_string(outside.join("secret.md")).unwrap(),
            "outside"
        );
        assert!(!outside.join("new.md").exists());
    }

    // ファイル 1 つのリンク型 skill は付属ファイルを持てない。本文はファイル自体。
    let (_, body) = get(&app, "/admin/library/skills/single").await;
    assert_eq!(body["target"], "file");
    assert_eq!(body["content"], "single");
    assert_eq!(body["files"], json!([]));
    let (status, _) = put(
        &app,
        "/admin/library/skills/single/files/extra.md",
        json!({"content":"x"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = put(
        &app,
        "/admin/library/skills/single/content",
        json!({"content":"single v2"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(std::fs::read_to_string(&single).unwrap(), "single v2");
}

#[tokio::test]
async fn import_copies_tree_and_is_all_or_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yml");
    let skill = dir.path().join("skill");
    std::fs::create_dir_all(skill.join("references")).unwrap();
    std::fs::create_dir_all(skill.join(".git")).unwrap();
    std::fs::write(skill.join("SKILL.md"), "main").unwrap();
    std::fs::write(skill.join("references/a.md"), "ref").unwrap();
    std::fs::write(skill.join(".git/HEAD"), "ignored").unwrap();
    let broken = dir.path().join("broken");
    std::fs::create_dir(&broken).unwrap();
    std::fs::write(broken.join("SKILL.md"), "main").unwrap();
    // 上限を超えるファイルは取り込めない (バイナリそのものは取り込める)。
    std::fs::write(broken.join("huge.bin"), vec![0xff; 3 * 1024 * 1024]).unwrap();
    let prompt = dir.path().join("prompt.md");
    std::fs::write(&prompt, "prompt body").unwrap();
    let mut config = ConfigV2::default();
    config.skills.insert("tree".into(), linked_skill(&skill));
    config.skills.insert("broken".into(), linked_skill(&broken));
    config.prompts.insert("p".into(), linked_prompt(&prompt));
    let (state, app) = app_with(config, Some(&config_path));

    let (status, body) = post(&app, "/admin/library/skills/tree/import").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["files"], 2);
    assert_eq!(state.config.read().await.skills["tree"].path, None);
    let saved = ConfigV2::from_yaml_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(saved.skills["tree"].path, None);
    let (_, body) = get(&app, "/admin/library/skills/tree").await;
    assert_eq!(body["mode"], "managed");
    assert_eq!(body["content"], "main");
    assert_eq!(body["files"].as_array().unwrap().len(), 2);
    // 元のファイルは残す。
    assert!(skill.join("SKILL.md").exists());
    // 管理型の再取り込みは拒否する。
    assert_eq!(
        post(&app, "/admin/library/skills/tree/import").await.0,
        StatusCode::CONFLICT
    );

    // 取り込めないファイルがあれば何も変えない。
    let (status, body) = post(&app, "/admin/library/skills/broken/import").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(state.config.read().await.skills["broken"].path.is_some());
    assert!(
        state
            .library
            .list_files(LibraryKind::Skills, "broken")
            .await
            .unwrap()
            .is_empty()
    );

    let (status, _) = post(&app, "/admin/library/prompts/p/import").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        get(&app, "/admin/library/prompts/p").await.1["content"],
        "prompt body"
    );
}

#[tokio::test]
async fn import_rolls_back_documents_when_config_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let prompt = dir.path().join("prompt.md");
    std::fs::write(&prompt, "new body").unwrap();
    let mut config = ConfigV2::default();
    config.prompts.insert("p".into(), linked_prompt(&prompt));
    // 存在しないディレクトリの設定パスには書けない。
    let config_path = dir.path().join("missing/config.yml");
    let (state, app) = app_with(config, Some(&config_path));
    state
        .library
        .put(LibraryKind::Prompts, "p", "", "stale managed copy")
        .await
        .unwrap();
    let (status, _) = post(&app, "/admin/library/prompts/p/import").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(state.config.read().await.prompts["p"].path.is_some());
    assert_eq!(
        state
            .library
            .get(LibraryKind::Prompts, "p", "")
            .await
            .unwrap()
            .unwrap()
            .content,
        "stale managed copy"
    );
    // 新規作成も設定の書き込みに失敗したら本文を残さない。
    let (status, _) = put(&app, "/admin/prompts/fresh", json!({"content":"x"})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        state
            .library
            .get(LibraryKind::Prompts, "fresh", "")
            .await
            .unwrap()
            .is_none()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn content_accepts_a_symlinked_skill_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    let linked = dir.path().join("linked");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("SKILL.md"), "outside").unwrap();
    std::os::unix::fs::symlink(&root, &linked).unwrap();
    let mut config = ConfigV2::default();
    config.skills.insert("linked".into(), linked_skill(&linked));
    let (_, app) = app_with(config, None);
    assert_eq!(
        get(&app, "/admin/library/skills/linked").await.0,
        StatusCode::OK
    );
    assert_eq!(
        put(
            &app,
            "/admin/library/skills/linked/content",
            json!({"content":"bad"})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        std::fs::read_to_string(root.join("SKILL.md")).unwrap(),
        "bad"
    );
}

#[tokio::test]
async fn list_reports_metadata_for_managed_linked_and_missing_entries_without_reading_content() {
    let dir = tempfile::tempdir().unwrap();
    let single = dir.path().join("single.md");
    // 本文として読めないファイルでも一覧の stat / count は成功する。
    std::fs::write(&single, [0xff, 0xfe]).unwrap();
    let tree = dir.path().join("tree");
    std::fs::create_dir_all(tree.join("references")).unwrap();
    std::fs::create_dir_all(tree.join(".git")).unwrap();
    std::fs::write(tree.join("SKILL.md"), [0xff]).unwrap();
    std::fs::write(tree.join("references/a.md"), "private-content").unwrap();
    std::fs::write(tree.join(".git/HEAD"), "skip").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&single, tree.join("symlink.md")).unwrap();
    let mut config = ConfigV2::default();
    config
        .prompts
        .insert("managed".into(), PromptFile::default());
    config.prompts.insert("lost".into(), PromptFile::default());
    config
        .prompts
        .insert("linked".into(), linked_prompt(&single));
    config
        .prompts
        .insert("missing".into(), linked_prompt(&dir.path().join("absent")));
    config.skills.insert("managed".into(), SkillDef::default());
    config.skills.insert("lost".into(), SkillDef::default());
    config.skills.insert("single".into(), linked_skill(&single));
    config.skills.insert("tree".into(), linked_skill(&tree));
    config
        .skills
        .insert("missing".into(), linked_skill(&dir.path().join("absent")));
    let (state, app) = app_with(config, None);
    state
        .library
        .put(LibraryKind::Prompts, "managed", "", "private-prompt")
        .await
        .unwrap();
    state
        .library
        .put(LibraryKind::Skills, "managed", "SKILL.md", "private-skill")
        .await
        .unwrap();
    state
        .library
        .put(LibraryKind::Skills, "managed", "a.md", "private-file")
        .await
        .unwrap();
    state
        .library
        .put(LibraryKind::Skills, "lost", "a.md", "orphan")
        .await
        .unwrap();
    let (status, prompts) = get(&app, "/admin/library/prompts").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        prompts,
        json!({"storage":"memory","items":{
            "managed":{"mode":"managed","exists":null,"file_count":null,"missing_content":false},
            "lost":{"mode":"managed","exists":null,"file_count":null,"missing_content":true},
            "linked":{"mode":"linked","exists":true,"file_count":null,"missing_content":false},
            "missing":{"mode":"linked","exists":false,"file_count":null,"missing_content":false}
        }})
    );
    let (status, skills) = get(&app, "/admin/library/skills").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        skills,
        json!({"storage":"memory","items":{
            "managed":{"mode":"managed","exists":null,"file_count":2,"missing_content":false},
            "lost":{"mode":"managed","exists":null,"file_count":1,"missing_content":true},
            "single":{"mode":"linked","exists":true,"file_count":1,"missing_content":false},
            "tree":{"mode":"linked","exists":true,"file_count":2,"missing_content":false},
            "missing":{"mode":"linked","exists":false,"file_count":0,"missing_content":false}
        }})
    );
    assert!(!skills.to_string().contains("private"));
    assert_eq!(
        get(&app, "/admin/library/unknown").await.0,
        StatusCode::NOT_FOUND
    );
    for index in 0..300 {
        std::fs::write(tree.join(format!("f{index}")), "x").unwrap();
    }
    assert_eq!(
        get(&app, "/admin/library/skills").await.1["items"]["tree"]["file_count"],
        256
    );
}

#[tokio::test]
async fn list_requires_admin_and_empty_library_has_no_items() {
    let (_, app) = app_with(ConfigV2::default(), None);
    assert_eq!(
        get(&app, "/admin/library/prompts").await.1,
        json!({"storage":"memory","items":{}})
    );
    let state = AppState::new(
        ConfigV2::default(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", Some("test-token".into())),
        None,
    );
    let app = build_router(state);
    for kind in ["prompts", "skills"] {
        assert_eq!(
            get(&app, &format!("/admin/library/{kind}")).await.0,
            StatusCode::UNAUTHORIZED
        );
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/admin/library/{kind}"))
                    .header("authorization", "Basic YWRtaW46dGVzdC10b2tlbg==")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn contained_main_link_reads_writes_and_imports_but_escape_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("skill");
    std::fs::create_dir_all(root.join("references")).unwrap();
    std::fs::write(root.join("references/main.md"), "main").unwrap();
    std::os::unix::fs::symlink("references/main.md", root.join("SKILL.md")).unwrap();
    let mut config = ConfigV2::default();
    config.skills.insert("s".into(), linked_skill(&root));
    let (_, app) = app_with(config, None);
    let (status, body) = get(&app, "/admin/library/skills/s").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["content"], "main");
    assert_eq!(
        put(
            &app,
            "/admin/library/skills/s/content",
            json!({"content":"updated"})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        std::fs::read_to_string(root.join("references/main.md")).unwrap(),
        "updated"
    );
    assert_eq!(
        post(&app, "/admin/library/skills/s/import").await.0,
        StatusCode::OK
    );
    std::fs::remove_file(root.join("SKILL.md")).unwrap();
    std::fs::write(dir.path().join("outside.md"), "private").unwrap();
    std::os::unix::fs::symlink("../outside.md", root.join("SKILL.md")).unwrap();
    let mut config = ConfigV2::default();
    config.skills.insert("s".into(), linked_skill(&root));
    let (_, app) = app_with(config, None);
    assert_eq!(
        get(&app, "/admin/library/skills/s").await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        put(
            &app,
            "/admin/library/skills/s/content",
            json!({"content":"bad"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("outside.md")).unwrap(),
        "private"
    );
}

#[tokio::test]
async fn new_managed_items_replace_orphan_documents_and_reject_nul() {
    for content in [None, Some("new")] {
        let (state, app) = app_with(ConfigV2::default(), None);
        state
            .library
            .put(LibraryKind::Skills, "s", "SKILL.md", "stale")
            .await
            .unwrap();
        state
            .library
            .put(LibraryKind::Skills, "s", "refs/stale", "stale")
            .await
            .unwrap();
        let body = content.map_or(json!({}), |text| json!({"content":text}));
        assert_eq!(put(&app, "/admin/skills/s", body).await.0, StatusCode::OK);
        let files = state
            .library
            .get_all(LibraryKind::Skills, "s")
            .await
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].content, content.unwrap_or_default());
        assert_eq!(
            put(
                &app,
                "/admin/library/skills/s/content",
                json!({"content":"bad\0text"})
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            put(&app, "/admin/skills/new", json!({"content":"bad\0text"}))
                .await
                .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
}

#[tokio::test]
async fn linked_denied_paths_are_rejected_on_registration_and_access() {
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    for path in [
        std::path::PathBuf::from("/proc/self/environ"),
        std::path::PathBuf::from("/sys/kernel"),
        std::path::PathBuf::from("/dev/null"),
        home.join(".local/share/kotoyose/master.key"),
        home.join(".ssh/id_ed25519"),
        home.join(".aws/credentials"),
        home.join(".gnupg/key"),
        home.join(".config/gcloud/key"),
        home.join(".kube/config"),
        home.join(".docker/config.json"),
        home.join(".netrc"),
        home.join(".azure/key"),
        home.join(".codex/auth.json"),
        home.join(".claude/.credentials.json"),
        home.join(".gemini/oauth_creds.json"),
    ] {
        for kind in ["prompts", "skills"] {
            let mut config = ConfigV2::default();
            config.prompts.insert("p".into(), linked_prompt(&path));
            config.skills.insert("p".into(), linked_skill(&path));
            let (_, app) = app_with(config, None);
            assert_eq!(
                put(&app, &format!("/admin/{kind}/new"), json!({"path":path}))
                    .await
                    .0,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{}",
                path.display()
            );
            for (method, suffix, body) in [
                ("GET", "", None),
                ("PUT", "/content", Some(json!({"content":"bad"}))),
                ("POST", "/import", Some(json!({}))),
            ] {
                let (status, body) = call(
                    &app,
                    method,
                    &format!("/admin/library/{kind}/p{suffix}"),
                    body,
                    true,
                )
                .await;
                assert_eq!(
                    status,
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "{}: {body}",
                    path.display()
                );
            }
        }
    }
    let (_, app) = app_with(ConfigV2::default(), None);
    for path in [
        home.join("programming/project/skill"),
        home.join(".claude/skills/foo"),
    ] {
        assert_eq!(
            put(&app, "/admin/skills/normal", json!({"path":path}))
                .await
                .0,
            StatusCode::OK
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linked_path_policy_is_rechecked_after_a_link_is_retargeted() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("prompt.md");
    let link = dir.path().join("linked.md");
    std::fs::write(&source, "ordinary prompt").unwrap();
    std::os::unix::fs::symlink(&source, &link).unwrap();
    let (_, app) = app_with(ConfigV2::default(), None);
    assert_eq!(
        put(&app, "/admin/prompts/p", json!({"path":link})).await.0,
        StatusCode::OK
    );
    assert_eq!(
        get(&app, "/admin/library/prompts/p").await.0,
        StatusCode::OK
    );
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("/proc/self/environ", &link).unwrap();
    for (method, path, body) in [
        ("GET", "/admin/library/prompts/p", None),
        (
            "PUT",
            "/admin/library/prompts/p/content",
            Some(json!({"content":"bad"})),
        ),
        ("POST", "/admin/library/prompts/p/import", Some(json!({}))),
        ("PUT", "/admin/prompts/p", Some(json!({"path":link}))),
    ] {
        assert_eq!(
            call(&app, method, path, body, true).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(std::fs::read_to_string(source).unwrap(), "ordinary prompt");
}

#[tokio::test]
async fn new_managed_item_restores_all_orphans_when_config_save_fails() {
    let dir = tempfile::tempdir().unwrap();
    let invalid_config = dir.path().join("missing/config.yml");
    let (state, app) = app_with(ConfigV2::default(), Some(&invalid_config));
    for (path, content) in [("SKILL.md", "old"), ("refs/old", "reference")] {
        state
            .library
            .put(LibraryKind::Skills, "s", path, content)
            .await
            .unwrap();
    }
    let before = state
        .library
        .get_all(LibraryKind::Skills, "s")
        .await
        .unwrap();
    assert_eq!(
        put(&app, "/admin/skills/s", json!({"content":"new"}))
            .await
            .0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let after = state
        .library
        .get_all(LibraryKind::Skills, "s")
        .await
        .unwrap();
    assert_eq!(
        after
            .iter()
            .map(|d| (&d.path, &d.content))
            .collect::<Vec<_>>(),
        before
            .iter()
            .map(|d| (&d.path, &d.content))
            .collect::<Vec<_>>()
    );
    assert!(!state.config.read().await.skills.contains_key("s"));
}
