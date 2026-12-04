use super::*;
use std::{os::unix::fs::PermissionsExt, time::Instant};

fn executable(dir: &std::path::Path, script: &str) -> PathBuf {
    let path = dir.join(format!("fake-cli-{}", uuid::Uuid::new_v4()));
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[tokio::test]
async fn cursor_checks_exact_boolean_in_the_selected_config_home_and_reports_version() {
    let dir = tempfile::tempdir().unwrap();
    let conn: Connection = serde_json::from_value(json!({"driver":"acp","provider":"cursor-cli","auth":{"kind":"subscription","config_dir":dir.path()}})).unwrap();
    for (value, expected) in [
        ("true", "ok"),
        ("false", "logged_out"),
        ("\"true\"", "logged_out"),
    ] {
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo cursor-test-1; else\n[ \"$CURSOR_CONFIG_DIR\" = \"$HOME\" ] || exit 1\nprintf '%s' '{{\"isAuthenticated\":{value}}}'\nfi\n"
        );
        let bin = executable(dir.path(), &script);
        let result = subscription(&conn, &bin).await;
        assert_eq!(result["auth"], expected);
        assert_eq!(result["cli_version"], "cursor-test-1");
    }
    std::fs::write(dir.path().join("auth.json"), b"nonempty").unwrap();
    let result = subscription(&conn, &dir.path().join("unavailable")).await;
    assert_eq!(result["auth"], "ok");
    assert!(result["cli_version"].is_null());
}

#[tokio::test]
async fn unavailable_codex_uses_file_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let conn: Connection = serde_json::from_value(
        json!({"driver":"codex","auth":{"kind":"subscription","config_dir":dir.path()}}),
    )
    .unwrap();
    let bin = dir.path().join("unavailable");
    std::fs::write(dir.path().join("auth.json"), "{}").unwrap();
    let result = subscription(&conn, &bin).await;
    assert_eq!(result["auth"], "ok");
    assert_eq!(result["quota"], json!([]));
    std::fs::remove_file(dir.path().join("auth.json")).unwrap();
    assert_eq!(subscription(&conn, &bin).await["auth"], "logged_out");
}

#[tokio::test]
async fn cli_probe_times_out_and_failed_version_is_not_installed() {
    let dir = tempfile::tempdir().unwrap();
    let bin = executable(dir.path(), "#!/bin/sh\nexec sleep 30\n");
    let start = Instant::now();
    assert!(version(&bin).await.is_none());
    assert!(start.elapsed() < Duration::from_secs(6));
    let bin = executable(dir.path(), "#!/bin/sh\necho fake-version\nexit 1\n");
    assert!(version(&bin).await.is_none());
}
