use super::*;

#[test]
fn expands_declared_paths_and_rejects_unsafe_templates() {
    let env = |key: &str| match key {
        "HOME" => Some("/home/example".into()),
        "LOCALAPPDATA" => Some(r"C:\Users\example\AppData\Local".into()),
        "APPDATA" => Some("".into()),
        _ => None,
    };
    let expand = |template| official::expand_declared_path(template, env);
    assert_eq!(
        expand("%LOCALAPPDATA%/Programs/OpenAI/Codex/bin/codex.exe").unwrap(),
        Path::new(r"C:\Users\example\AppData\Local").join("Programs/OpenAI/Codex/bin/codex.exe"),
    );
    assert_eq!(
        expand("$HOME/.local/bin/claude").unwrap(),
        Path::new("/home/example").join(".local/bin/claude"),
    );
    for template in [
        "$HOME/.local/../claude",
        "$HOME/..",
        "$HOME/.local/..\\claude",
        "$HOME/claude\0",
        "$HOME/claude\t",
        "%USERPROFILE%/bin/tool",
        "%APPDATA%/bin/tool",
        "$UNKNOWN/bin/tool",
    ] {
        assert_eq!(expand(template), None, "{template:?}");
    }
}

#[test]
fn cursor_windows_shim_uses_highest_complete_version() {
    let home = tempfile::tempdir().unwrap();
    let shim = home.path().join("agent.cmd");
    let argv = |paths: &[&Path]| {
        paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(official::cursor_windows_command(&shim), argv(&[&shim]));
    for (name, complete) in [
        ("2026.11.01", true),
        ("2026.11.23", true),
        ("2026.11.30", false),
    ] {
        let version = home.path().join("versions").join(name);
        std::fs::create_dir_all(&version).unwrap();
        std::fs::write(version.join("node.exe"), b"").unwrap();
        if complete {
            std::fs::write(version.join("index.js"), b"").unwrap();
        }
    }
    let latest = home.path().join("versions/2026.11.23");
    let expected = argv(&[&latest.join("node.exe"), &latest.join("index.js")]);
    for name in ["agent.cmd", "cursor-agent.cmd", "AGENT.CMD"] {
        assert_eq!(
            official::cursor_windows_command(&home.path().join(name)),
            expected
        );
    }
    let other = home.path().join("other.cmd");
    assert_eq!(official::cursor_windows_command(&other), argv(&[&other]));
}

fn test_official_installer() -> kotoyose_protocol::OfficialInstaller {
    kotoyose_protocol::OfficialInstaller {
        shell: if cfg!(windows) {
            kotoyose_protocol::InstallerShell::Powershell
        } else {
            kotoyose_protocol::InstallerShell::Bash
        },
        url: "https://example.com/install".into(),
        binary_name: "kotoyose-test-cli-unused".into(),
        binary_paths: vec![
            "$HOME/missing".into(),
            "$HOME/declared-cli".into(),
            "$HOME/other-cli".into(),
        ],
        version_argv: vec!["--version".into()],
        update_argv: Some(vec!["update".into()]),
    }
}

#[test]
fn declaration_resolution_honors_source_and_profile_fallback() {
    use state::{InstallSource, ProviderInstallConfig};
    let home = setup();
    approved_cli(home.path(), b"pinned executable");
    let mut row = approved_declaration(home.path(), &"ab".repeat(32), "fake-cli", None).unwrap();
    row.profile_id = "fake-profile".into();
    row.platforms[0].official_installer = Some(test_official_installer());
    let declared = home.path().join("declared-cli");
    let custom = home.path().join("custom-cli");
    std::fs::write(&custom, b"custom executable").unwrap();
    let mut settings = Settings::default();
    let resolve = |settings: &Settings| {
        official::resolve_with_env(home.path(), &row, settings, |key| {
            (key == "HOME").then(|| home.path().as_os_str().to_owned())
        })
    };
    assert_eq!(
        resolve(&settings).unwrap().active_source,
        InstallSource::Pinned
    );
    std::fs::write(&declared, b"official executable").unwrap();
    std::fs::write(home.path().join("other-cli"), b"second candidate").unwrap();
    assert_eq!(
        resolve(&settings).unwrap().active_source,
        InstallSource::Pinned
    );
    settings.provider_installs.insert(
        row.profile_id.clone(),
        ProviderInstallConfig {
            source: InstallSource::Official,
            custom_path: None,
        },
    );
    let resolved = resolve(&settings).unwrap();
    assert_eq!(resolved.active_source, InstallSource::Official);
    assert_eq!(resolved.argv, [declared.to_string_lossy()]);
    settings.provider_installs.insert(
        row.profile_id.clone(),
        ProviderInstallConfig {
            source: InstallSource::Pinned,
            custom_path: None,
        },
    );
    let pinned = resolve(&settings).unwrap();
    assert_eq!(pinned.active_source, InstallSource::Pinned);
    assert_eq!(
        pinned.argv,
        installer::managed_command(&row, &artifact_root(home.path())).unwrap()
    );

    for (path, valid) in [
        (Some(custom.to_string_lossy().into_owned()), true),
        (Some("relative/path".into()), false),
        (
            Some(home.path().join("missing").to_string_lossy().into_owned()),
            false,
        ),
        (Some(home.path().to_string_lossy().into_owned()), false),
        (Some(format!("{}\0", custom.display())), false),
        (None, false),
    ] {
        settings.provider_installs.insert(
            row.id.clone(),
            ProviderInstallConfig {
                source: InstallSource::Custom,
                custom_path: path,
            },
        );
        let result = resolve(&settings);
        if valid {
            let resolved = result.unwrap();
            assert_eq!(resolved.active_source, InstallSource::Custom);
            assert_eq!(resolved.argv, [custom.to_string_lossy()]);
        } else {
            assert!(result.is_err());
        }
    }
}

#[tokio::test]
async fn set_source_upgrades_existing_settings_and_preserves_other_values() {
    use state::InstallSource;
    let home = setup();
    let config = home.path().join("app.json");
    std::fs::write(
        &config,
        br#"{"runner_idle_seconds":123,"legacy":{"enabled":true}}"#,
    )
    .unwrap();
    let (old_revision, old) = state::settings_revision(home.path());
    let old = old.unwrap();
    assert!(old.provider_installs.is_empty());
    assert!(
        serde_json::to_value(old)
            .unwrap()
            .get("provider_installs")
            .is_none()
    );

    let cli = home.path().join("custom codex");
    std::fs::write(&cli, b"custom").unwrap();
    let path = cli.to_string_lossy().into_owned();
    let preview = declarations::set_source(
        home.path(),
        "codex-cli",
        InstallSource::Custom,
        Some(path.clone()),
    )
    .await
    .unwrap();
    assert_eq!(preview["offers"], json!([]));
    assert_eq!(
        official::resolve_native_cli(home.path(), "codex", "codex"),
        cli
    );
    std::fs::remove_file(&cli).unwrap();
    assert_eq!(
        official::resolve_native_cli(home.path(), "codex", "codex"),
        cli
    );
    let (revision, settings) = state::settings_revision(home.path());
    assert_ne!(revision, old_revision);
    let settings = settings.unwrap();
    assert_eq!(settings.runner_idle_seconds, 123);
    assert_eq!(settings.extra["legacy"], json!({"enabled":true}));
    assert_eq!(
        settings.provider_installs["codex-cli"]
            .custom_path
            .as_deref(),
        Some(path.as_str())
    );
    let stored: Value = state::read_json(&config).unwrap();
    assert_eq!(
        stored["provider_installs"]["codex-cli"],
        json!({"source":"custom","custom_path":path})
    );

    for (id, path) in [
        ("../codex", Some(cli.to_string_lossy().into_owned())),
        ("codex-cli", Some("x".repeat(513))),
        ("codex-cli", Some("relative".into())),
        ("codex-cli", None),
    ] {
        assert!(
            declarations::set_source(home.path(), id, InstallSource::Custom, path)
                .await
                .is_err()
        );
    }
    assert_eq!(state::settings_revision(home.path()).0, revision);
    declarations::set_source(home.path(), "codex-cli", InstallSource::Pinned, None)
        .await
        .unwrap();
    let stored: Value = state::read_json(&config).unwrap();
    assert_eq!(
        stored["provider_installs"]["codex-cli"],
        json!({"source":"pinned"})
    );
}

#[test]
fn installer_url_requires_https_and_refuses_shell_syntax() {
    assert!(official::validate_installer_url("https://cursor.com/install?win32=true").is_ok());
    for url in [
        "http://example.com/install",
        "https://",
        " HTTPS://example.com",
        "https://example.com/日本 語",
    ] {
        assert!(official::validate_installer_url(url).is_err(), "{url:?}");
    }
    for ch in [
        ';', '|', '&', '$', '`', '<', '>', '\n', '\r', '\t', '\0', '\\', '\'', '"',
    ] {
        assert!(
            official::validate_installer_url(&format!("https://example.com/{ch}install")).is_err()
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn approved_update_executes_custom_command_and_reports_versions() {
    use state::InstallSource;
    use std::os::unix::fs::PermissionsExt;
    let home = setup();
    approved_cli(home.path(), b"pinned executable");
    let row = approved_declaration(home.path(), &"ab".repeat(32), "fake-cli", None).unwrap();
    let mut document: Value = serde_json::from_str(&row.document).unwrap();
    document["platforms"][crate::declarations::platform_key()]["official_installer"] = json!({
        "shell":"bash", "url":"https://example.com/install", "binary_name":"fake-cli",
        "binary_paths":["$HOME/.local/bin/fake-cli"], "version_argv":["--version"], "update_argv":["update"],
    });
    let document = document.to_string();
    let sha = hash(document.as_bytes());
    let cli = home.path().join("custom-cli");
    std::fs::write(
        &cli,
        br#"#!/bin/sh
case "$1" in
    --version) if [ -f "$0.updated" ]; then echo 'v2'; else echo 'v1'; fi ;;
    update) touch "$0.updated"; echo "Updated $0"; printf 'warning\n' >&2 ;;
    *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    declarations::store(
        home.path(),
        &json!({"offers":[{"id":"fake-cli","sha256":sha,"document":document}]}),
    )
    .unwrap();
    let preview = declarations::set_source(
        home.path(),
        "fake-cli",
        InstallSource::Custom,
        Some(cli.to_string_lossy().into_owned()),
    )
    .await
    .unwrap();
    assert_eq!(preview["offers"][0]["active_source"], "custom");
    assert!(preview["offers"][0]["detected_version"].is_null());
    assert!(
        update_declaration(home.path(), "fake-cli", &sha)
            .await
            .is_err()
    );
    declarations::approve(home.path(), "fake-cli", &sha, "read", false).unwrap();
    assert!(
        update_declaration(home.path(), "fake-cli", &"00".repeat(32))
            .await
            .is_err()
    );
    let updated = update_declaration(home.path(), "fake-cli", &sha)
        .await
        .unwrap();
    assert_eq!(updated["ok"], true);
    assert_eq!(updated["previous_version"], "v1");
    assert_eq!(updated["version"], "v2");
    assert_eq!(updated["resolved_path"], cli.to_string_lossy().as_ref());
    assert_eq!(updated["offers"][0]["detected_version"], "v2");
    let output = updated["output"].as_str().unwrap();
    assert!(output.contains("Updated <path>"));
    assert!(output.contains("warning"));
}

#[cfg(unix)]
#[test]
fn version_cache_refreshes_on_request_and_binary_change() {
    use official::VersionProbe::{CachedOnly, IfMissing, Refresh};
    use state::InstallSource;
    use std::os::unix::fs::PermissionsExt;
    let home = setup();
    let cli = home.path().join("custom-cli");
    let version = cli.with_extension("version");
    std::fs::write(&cli, b"#!/bin/sh\nprintf '\\n'\ncat \"$0.version\"\n").unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cli = cli.to_string_lossy().into_owned();
    let resolved = official::ResolvedCommand {
        argv: vec![cli.clone()],
        display_path: cli.clone(),
        active_source: InstallSource::Custom,
    };
    let probe = |refresh| official::cached_version(&resolved, &["--version".into()], refresh);
    std::fs::write(&version, "v1\nsecond line").unwrap();
    assert_eq!(probe(CachedOnly), None);
    assert_eq!(probe(IfMissing).as_deref(), Some("v1"));
    std::fs::write(&version, "v2").unwrap();
    assert_eq!(probe(CachedOnly).as_deref(), Some("v1"));
    assert_eq!(probe(Refresh).as_deref(), Some("v2"));
    std::fs::write(&version, "v3").unwrap();
    // バイナリのサイズが変われば、以前のキャッシュは利用されない。
    std::fs::write(&cli, b"#!/bin/sh\ncat \"$0.version\"\n").unwrap();
    assert_eq!(probe(CachedOnly), None);
    assert_eq!(probe(IfMissing).as_deref(), Some("v3"));
    std::fs::write(&version, "v4").unwrap();
    official::invalidate_version_cache(Some(&cli));
    assert_eq!(probe(IfMissing).as_deref(), Some("v4"));
}

#[cfg(unix)]
#[test]
fn declaration_check_reprobes_only_the_requested_id() {
    use std::os::unix::fs::PermissionsExt;

    let home = setup();
    let mut settings = Settings::default();
    let mut offers = Vec::new();
    let mut version_files = Vec::new();
    for provider in ["claude-cli", "codex-cli"] {
        let row = kotoyose_protocol::bundled_declarations()
            .into_iter()
            .find(|row| row.id == provider)
            .unwrap();
        offers.push(json!({"id":row.id,"sha256":row.sha256,"document":row.document}));
        let cli = home.path().join(provider);
        std::fs::write(&cli, b"#!/bin/sh\ncat \"$0.version\"\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let version = cli.with_extension("version");
        std::fs::write(&version, "v1").unwrap();
        version_files.push(version);
        settings.provider_installs.insert(
            provider.into(),
            state::ProviderInstallConfig {
                source: InstallSource::Custom,
                custom_path: Some(cli.to_string_lossy().into_owned()),
            },
        );
    }
    settings
        .save(home.path(), &state::settings_revision(home.path()).0)
        .unwrap();
    declarations::store(home.path(), &json!({"offers":offers})).unwrap();
    let cold = declarations::check(home.path(), "claude-cli").unwrap();
    assert_eq!(cold["offers"][0]["detected_version"], "v1");
    assert_eq!(cold["offers"][0]["status"], "pending");
    assert_eq!(cold["offers"][0]["installed"], true);
    assert!(cold["offers"][1]["detected_version"].is_null());
    let warm = declarations::preview(home.path()).unwrap();
    assert_eq!(warm["offers"][1]["detected_version"], "v1");
    for version in version_files {
        std::fs::write(version, "v2").unwrap();
    }
    let refreshed = declarations::check(home.path(), "claude-cli").unwrap();
    assert_eq!(refreshed["offers"][0]["detected_version"], "v2");
    assert_eq!(refreshed["offers"][1]["detected_version"], "v1");
}

#[test]
fn installer_environment_strips_secrets_and_preserves_os_and_proxy_settings() {
    use std::ffi::OsStr;

    for secret in [
        "KOTOYOSE_SECRET",
        "harness_token",
        "POSTGRES_PASSWORD",
        "MEMORY_SERVICE_TOKEN",
        "Anthropic_Api_Key",
        "OPENAI_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "XAI_API_KEY",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "GITHUB_TOKEN",
        "GH_TOKEN",
    ] {
        assert!(
            !official::installer_env_key_allowed(OsStr::new(secret)),
            "{secret}"
        );
    }
    for setting in [
        "HTTPS_PROXY",
        "http_proxy",
        "NO_PROXY",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "PROCESSOR_ARCHITECTURE",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "PSModulePath",
        "ALLUSERSPROFILE",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "SystemRoot",
        "ComSpec",
        "TEMP",
        "TMP",
        "PATH",
        "HOME",
        "XDG_CONFIG_HOME",
    ] {
        assert!(
            official::installer_env_key_allowed(OsStr::new(setting)),
            "{setting}"
        );
    }
}

#[test]
fn windows_batch_shims_are_detected_case_insensitively_for_updates() {
    for (binary, is_batch) in [
        ("claude.cmd", true),
        ("codex.BAT", true),
        ("codex.CmD", true),
        ("codex.cmd.exe", false),
        ("codex", false),
    ] {
        assert_eq!(official::is_windows_batch(Path::new(binary)), is_batch);
    }
}

#[test]
fn default_install_mode_uses_saved_source_when_available() {
    let home = setup();
    approved_cli(home.path(), b"pinned executable");
    let mut row = approved_declaration(home.path(), &"ab".repeat(32), "fake-cli", None).unwrap();
    let platform = &mut row.platforms[0];
    assert_eq!(
        default_install_mode(platform, Some(InstallSource::Official)),
        "pinned"
    );
    platform.official_installer = Some(test_official_installer());
    for (source, expected) in [
        (None, "official"),
        (Some(InstallSource::Pinned), "pinned"),
        (Some(InstallSource::Official), "official"),
        (Some(InstallSource::Custom), "official"),
    ] {
        assert_eq!(default_install_mode(platform, source), expected);
    }
    platform.install = None;
    assert_eq!(
        default_install_mode(platform, Some(InstallSource::Pinned)),
        "official"
    );
}

fn save_removal_source(home: &Path, source: InstallSource) {
    let (revision, settings) = state::settings_revision(home);
    let mut settings = settings.unwrap();
    settings.provider_installs.insert(
        "fake-cli".into(),
        state::ProviderInstallConfig {
            source,
            custom_path: (source == InstallSource::Custom).then(|| {
                std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            }),
        },
    );
    settings.save(home, &revision).unwrap();
}

#[tokio::test]
async fn remove_pinned_deletes_current_and_legacy_and_refreshes_presence() {
    let home = setup();
    let sha = approved_cli(home.path(), b"binary");
    save_removal_source(home.path(), InstallSource::Custom);
    let current = artifact_root(home.path()).join("fake-cli");
    let legacy = home.path().join("tools/provider-data/fake-cli/legacy-sha");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("binary"), b"legacy").unwrap();
    assert_eq!(
        declarations::preview(home.path()).unwrap()["offers"][0]["pinned_present"],
        true
    );
    let result = declarations::remove_pinned(home.path(), "fake-cli", &sha)
        .await
        .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["offers"][0]["pinned_present"], false);
    assert!(!current.exists());
    assert!(!legacy.parent().unwrap().exists());
}

#[tokio::test]
async fn remove_pinned_refuses_saved_pinned_source() {
    let home = setup();
    let sha = approved_cli(home.path(), b"binary");
    save_removal_source(home.path(), InstallSource::Pinned);
    let error = declarations::remove_pinned(home.path(), "fake-cli", &sha)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Switch the install source to Official or Custom")
    );
    assert!(artifact_root(home.path()).join("fake-cli").exists());
}

#[tokio::test]
async fn remove_pinned_refuses_effective_pinned_source_without_config() {
    let home = setup();
    let sha = approved_cli(home.path(), b"binary");
    let row = approved_declaration(home.path(), &"ab".repeat(32), "fake-cli", Some(&sha)).unwrap();
    let settings = Settings::load(home.path()).unwrap();
    assert!(official::install_config(&settings, &row.id, &row.profile_id).is_none());
    assert!(official::platform_installer(&row).is_none());
    assert_eq!(
        official::resolve_declaration_command(home.path(), &row, &settings)
            .unwrap()
            .active_source,
        InstallSource::Pinned
    );
    let error = declarations::remove_pinned(home.path(), "fake-cli", &sha)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Switch the install source to Official or Custom")
    );
    assert!(artifact_root(home.path()).join("fake-cli").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn remove_pinned_refuses_symlink_and_preserves_outside_target() {
    for ancestor in [false, true] {
        let home = setup();
        let sha = approved_cli(home.path(), b"binary");
        save_removal_source(home.path(), InstallSource::Custom);
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("keep"), b"untouched").unwrap();
        let link = if ancestor {
            artifact_root(home.path())
        } else {
            artifact_root(home.path()).join("fake-cli")
        };
        std::fs::remove_dir_all(&link).unwrap();
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        let error = declarations::remove_pinned(home.path(), "fake-cli", &sha)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Refusing linked pinned artifact")
        );
        assert_eq!(
            std::fs::read(outside.path().join("keep")).unwrap(),
            b"untouched"
        );
        assert!(
            std::fs::symlink_metadata(link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}

#[tokio::test(start_paused = true)]
async fn child_turn_honors_host_approval_timeout_and_legacy_default() {
    use kotoyose_runtime::ApprovalDecision;

    let registry = Arc::new(ApprovalRegistry::default());
    for (preset, expires_after) in [
        (json!({}), Duration::from_secs(120)),
        (
            json!({"approval_timeout_seconds": 1800}),
            Duration::from_secs(1800),
        ),
    ] {
        let approvals = turn_approvals(registry.clone(), "host:1".into(), &preset).unwrap();
        let (_, pending) = approvals.request("tool", "title", "read").unwrap();
        let start = tokio::time::Instant::now();
        assert_eq!(pending.wait().await.unwrap(), ApprovalDecision::RejectOnce);
        assert!(
            (expires_after..=expires_after + Duration::from_millis(1)).contains(&start.elapsed())
        );
    }
    assert!(
        turn_approvals(
            registry,
            "host:1".into(),
            &json!({"approval_timeout_seconds": 0})
        )
        .is_err()
    );
}
