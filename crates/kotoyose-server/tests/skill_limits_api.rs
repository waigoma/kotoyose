//! Skill のサイズ上限の設定 API と、上限・バイナリファイルが Sources / Library に及ぶことの検証。
mod sources_common;

use axum::http::StatusCode;
use kotoyose_domain::{ConfigV2, SkillContent, SkillLimits};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::{LibraryKind, StoragePool};
use serde_json::{Value, json};
use sources_common::*;
use std::sync::Arc;

const MIB: usize = 1024 * 1024;

fn png() -> Vec<u8> {
    let mut bytes = vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0xff, 0xfe,
    ];
    bytes.extend((0..4096).map(|i| (i % 251) as u8));
    bytes
}

async fn put(app: &axum::Router, path: &str, body: Value) -> (StatusCode, Value) {
    call(app, "PUT", path, Some(body), true).await
}

async fn set_limits(app: &axum::Router, file_bytes: usize, skill_bytes: usize) {
    let (status, body) = put(
        app,
        "/admin/settings/skill-limits",
        json!({"file_bytes": file_bytes, "skill_bytes": skill_bytes}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn the_limits_endpoint_reports_defaults_and_persists_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    std::fs::write(&path, "version: 2\n").unwrap();
    let state = AppState::new(
        ConfigV2::default(),
        Some(path.clone()),
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    let app = build_router(state.clone());
    let (status, body) = get_json(&app, "/admin/settings/skill-limits").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["file_bytes"], 2 * MIB);
    assert_eq!(body["skill_bytes"], 16 * MIB);
    assert_eq!(
        body["defaults"],
        json!({"file_bytes": 2 * MIB, "skill_bytes": 16 * MIB})
    );
    assert_eq!(
        body["bounds"]["file_bytes"],
        json!({"min": 65_536, "max": 64 * MIB})
    );
    assert_eq!(body["bounds"]["skill_bytes"]["max"], 256 * MIB);

    set_limits(&app, 4 * MIB, 32 * MIB).await;
    let (_, body) = get_json(&app, "/admin/settings/skill-limits").await;
    assert_eq!(
        (body["file_bytes"].clone(), body["skill_bytes"].clone()),
        (json!(4 * MIB), json!(32 * MIB))
    );
    assert_eq!(
        state.config.read().await.skill_limits(),
        SkillLimits {
            file_bytes: 4 * MIB,
            skill_bytes: 32 * MIB
        }
    );
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("skill_limits"), "{saved}");
    let reloaded: ConfigV2 = serde_yaml_ng::from_str(&saved).unwrap();
    assert_eq!(reloaded.skill_limits().file_bytes, 4 * MIB);
}

#[tokio::test]
async fn invalid_limits_are_rejected_with_422_and_leave_the_setting_unchanged() {
    let (state, app) = app();
    for body in [
        json!({"file_bytes": 65_535, "skill_bytes": 16 * MIB}),
        json!({"file_bytes": 64 * MIB + 1, "skill_bytes": 256 * MIB}),
        json!({"file_bytes": 2 * MIB, "skill_bytes": 2 * MIB - 1}),
        json!({"file_bytes": 2 * MIB, "skill_bytes": 256 * MIB + 1}),
        json!({"file_bytes": 1.5, "skill_bytes": 16 * MIB}),
        json!({"file_bytes": "2", "skill_bytes": 16 * MIB}),
        json!({"file_bytes": 2 * MIB}),
        json!({"file_bytes": -1, "skill_bytes": 16 * MIB}),
    ] {
        let (status, error) = put(&app, "/admin/settings/skill-limits", body.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}: {error}");
        assert!(error["detail"].is_string(), "{error}");
    }
    assert_eq!(
        state.config.read().await.skill_limits(),
        SkillLimits::DEFAULT
    );
    // 汎用の設定 API からも範囲外の値は保存できない。
    let (status, _) = put(
        &app,
        "/admin/settings",
        json!({"skill_limits": {"file_bytes": 1, "skill_bytes": 2}}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        state.config.read().await.skill_limits(),
        SkillLimits::DEFAULT
    );
    // 変更には CSRF ヘッダーが要る。
    let (status, _) = call(
        &app,
        "PUT",
        "/admin/settings/skill-limits",
        Some(json!({"file_bytes": 2 * MIB, "skill_bytes": 16 * MIB})),
        false,
    )
    .await;
    assert!(status.is_client_error(), "{status}");
}

#[tokio::test]
async fn library_file_writes_follow_the_current_setting_without_a_restart() {
    let (state, app) = app();
    put(&app, "/admin/skills/big", json!({"content": "# big"})).await;
    let big = "x".repeat(3 * MIB);
    let (status, _) = put(
        &app,
        "/admin/library/skills/big/files/ref.md",
        json!({"content": big}),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    set_limits(&app, 4 * MIB, 16 * MIB).await;
    let (status, body) = put(
        &app,
        "/admin/library/skills/big/files/ref.md",
        json!({"content": big}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = put(
        &app,
        "/admin/library/skills/big/content",
        json!({"content": "y".repeat(5 * MIB)}),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    // 合計の上限。保存済みの内容が新しい上限を超えていても、他のファイルの削除はできる。
    set_limits(&app, 65_536, 2 * 65_536).await;
    let (status, error) = put(
        &app,
        "/admin/library/skills/big/files/a.md",
        json!({"content": "z"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{error}");
    assert_eq!(error["detail"], "skill too large");
    let (status, _) = call(
        &app,
        "DELETE",
        "/admin/library/skills/big/files/ref.md",
        None,
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = put(
        &app,
        "/admin/library/skills/big/files/a.md",
        json!({"content": "z".repeat(65_536)}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = put(
        &app,
        "/admin/library/skills/big/files/b.md",
        json!({"content": "z".repeat(65_536)}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        state
            .library
            .get(LibraryKind::Skills, "big", "a.md")
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_png_survives_preview_install_and_library_listing_as_a_binary_file() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "SKILL.md", &skill_md("pic", "has a picture"));
    write(dir.path(), "notes.md", "plain text\n");
    std::fs::create_dir_all(dir.path().join("assets")).unwrap();
    let png = png();
    std::fs::write(dir.path().join("assets/logo.png"), &png).unwrap();
    // 既定の 2 MiB を超える 1 ファイル。
    let large = vec![0xffu8; 3 * MIB];
    std::fs::write(dir.path().join("assets/large.bin"), &large).unwrap();
    let (state, app) = app();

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
            .any(|s| s["path"].as_str().unwrap().ends_with("logo.png")),
        "{skipped:?}"
    );
    assert!(
        skipped
            .iter()
            .any(|s| s["path"].as_str().unwrap().ends_with("large.bin")
                && s["reason"] == "File too large"),
        "{skipped:?}"
    );
    assert_eq!(preview["skills"][0]["files"], 3);

    // 上限を上げると大きいファイルも対象になる (設定は使用時に読まれる)。
    set_limits(&app, 4 * MIB, 16 * MIB).await;
    let (_, preview) = post_json(
        &app,
        "/admin/sources/preview",
        json!({"origin": local(dir.path())}),
    )
    .await;
    assert_eq!(preview["skills"][0]["files"], 4);
    let (status, body) = post_json(
        &app,
        "/admin/sources",
        json!({
            "origin": local(dir.path()),
            "resolved": preview["resolved"],
            "skills": [{"source_path": "", "name": "pic"}],
            "mcp_drafts": [],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // Library はバイナリを生のバイトで持つ。
    let docs = state
        .library
        .get_all(LibraryKind::Skills, "pic")
        .await
        .unwrap();
    let by_path = |path: &str| {
        docs.iter()
            .find(|d| d.path == path)
            .unwrap()
            .content
            .clone()
    };
    assert_eq!(
        by_path("assets/logo.png"),
        SkillContent::Binary(png.clone())
    );
    assert_eq!(by_path("assets/large.bin"), SkillContent::Binary(large));
    assert!(by_path("notes.md").as_text().is_some());

    let (status, entry) = get_json(&app, "/admin/library/skills/pic").await;
    assert_eq!(status, StatusCode::OK);
    let files = entry["files"].as_array().unwrap();
    let file = |path: &str| files.iter().find(|f| f["path"] == path).unwrap();
    assert_eq!(file("assets/logo.png")["binary"], true);
    assert_eq!(file("assets/logo.png")["size"], png.len());
    assert_eq!(file("notes.md")["binary"], false);
    assert!(entry["content"].as_str().unwrap().contains("Body of pic"));

    let (status, view) = get_json(&app, "/admin/library/skills/pic/files/assets/logo.png").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["binary"], true);
    assert_eq!(view["content"], Value::Null);
    assert_eq!(view["size"], png.len());
    let (_, text) = get_json(&app, "/admin/library/skills/pic/files/notes.md").await;
    assert_eq!(
        (text["binary"].clone(), text["content"].clone()),
        (json!(false), json!("plain text\n"))
    );

    // 上限を下げても、保存済みのバイナリは一覧できる。削除は他のファイルと同じ。
    set_limits(&app, 65_536, 256 * 1024).await;
    let (status, _) = call(
        &app,
        "DELETE",
        "/admin/library/skills/pic/files/assets/logo.png",
        None,
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn importing_a_linked_directory_keeps_binary_files() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "SKILL.md", "# linked");
    std::fs::write(dir.path().join("logo.png"), png()).unwrap();
    let mut config = ConfigV2::default();
    config.skills.insert(
        "linked".into(),
        kotoyose_domain::SkillDef {
            path: Some(dir.path().to_string_lossy().into_owned()),
            ..Default::default()
        },
    );
    let (state, app) = app_with(config, None, None);
    let (status, entry) = get_json(&app, "/admin/library/skills/linked").await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    let logo = entry["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "logo.png")
        .unwrap()
        .clone();
    assert_eq!(logo["binary"], true);
    let (status, body) = call(
        &app,
        "POST",
        "/admin/library/skills/linked/import",
        Some(json!({})),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let doc = state
        .library
        .get(LibraryKind::Skills, "linked", "logo.png")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(doc.content, SkillContent::Binary(png()));
    let _: Arc<AppState> = state;
}
