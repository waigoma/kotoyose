use kotoyose_protocol::{
    Capability, DataDriver, InstallerShell, LoginFlow, PlatformKey, bundled_declarations,
    document_sha256, parse_declaration,
};
use serde_json::{Value, json};

const GROK: &[u8] = include_bytes!("../../../assets/provider-declarations/grok-build.json");
const AGY: &[u8] = include_bytes!("../../../assets/provider-declarations/agy-cli.json");
const CURSOR: &[u8] = include_bytes!("../../../assets/provider-declarations/cursor-cli.json");
const CLAUDE: &[u8] = include_bytes!("../../../assets/provider-declarations/claude-cli.json");
const CODEX: &[u8] = include_bytes!("../../../assets/provider-declarations/codex-cli.json");

fn mutate(raw: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(raw).unwrap();
    edit(&mut value);
    serde_json::to_vec(&value).unwrap()
}

#[test]
fn parses_bundled_declarations_and_pins_exact_document_bytes() {
    let bundled = bundled_declarations();
    assert_eq!(bundled.len(), 5);
    for (raw, id, driver) in [
        (CLAUDE, "claude-cli", DataDriver::ClaudeNative),
        (CODEX, "codex-cli", DataDriver::CodexNative),
        (GROK, "grok-build", DataDriver::CliAcp),
        (AGY, "agy-cli", DataDriver::CliAcp),
        (CURSOR, "cursor-cli", DataDriver::CliAcp),
    ] {
        let declaration = parse_declaration(raw).unwrap();
        assert_eq!(declaration.id, id);
        assert_eq!(declaration.driver, driver);
        assert_eq!(declaration.contract_version, 1);
        assert_eq!(declaration.document.as_bytes(), raw);
        assert_eq!(declaration.sha256, document_sha256(raw));
        assert_eq!(declaration.sha256.len(), 64);
        assert!(
            declaration
                .sha256
                .chars()
                .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
        );
        assert!(
            bundled
                .iter()
                .any(|row| row.id == id && row.sha256 == declaration.sha256)
        );
        for platform in &declaration.platforms {
            let official = platform.official_installer.as_ref().unwrap();
            let expected_shell = match platform.key {
                PlatformKey::LinuxX64 => InstallerShell::Bash,
                PlatformKey::WindowsX64 => InstallerShell::Powershell,
                _ => panic!("unexpected bundled platform"),
            };
            assert_eq!(official.shell, expected_shell);
            assert_eq!(official.version_argv, ["--version"]);
            assert_eq!(platform.install.is_some(), driver == DataDriver::CliAcp);
        }
    }

    let cursor = bundled.iter().find(|row| row.id == "cursor-cli").unwrap();
    assert_eq!(
        cursor.acp.as_ref().unwrap().home_auth_methods,
        ["cursor_login"]
    );
    let windows = cursor
        .platforms
        .iter()
        .find(|row| row.key == PlatformKey::WindowsX64)
        .unwrap();
    assert_eq!(windows.max_capability, Capability::Unrestricted);
    let pin = windows.install.as_ref().unwrap();
    assert_eq!(pin.entrypoint_args, ["index.js"]);
    assert_eq!(pin.entrypoint.as_deref(), Some("node.exe"));
    assert_eq!(pin.format, kotoyose_protocol::ArchiveFormat::Zip);
    assert_eq!(
        windows
            .official_installer
            .as_ref()
            .unwrap()
            .display_command(),
        "powershell -ExecutionPolicy ByPass -c \"irm 'https://cursor.com/install?win32=true' | iex\""
    );
    assert_eq!(
        cursor.status.success_json_field.as_deref(),
        Some("isAuthenticated")
    );
    assert_eq!(cursor.status.success_json_value, Some(json!(true)));

    let agy = bundled.iter().find(|row| row.id == "agy-cli").unwrap();
    assert!(agy.acp.as_ref().unwrap().home_auth_methods.is_empty());
    assert_eq!(
        agy.platforms
            .iter()
            .find(|row| row.key == PlatformKey::LinuxX64)
            .unwrap()
            .install
            .as_ref()
            .unwrap()
            .member
            .as_deref(),
        Some("antigravity")
    );

    let grok = bundled.iter().find(|row| row.id == "grok-build").unwrap();
    assert_eq!(
        grok.platforms
            .iter()
            .find(|row| row.key == PlatformKey::LinuxX64)
            .unwrap()
            .max_capability,
        Capability::Mcp
    );
    assert!(grok.isolation.is_some());
}

#[test]
fn native_declarations_parse_login_and_child_local_install_metadata() {
    let claude = parse_declaration(CLAUDE).unwrap();
    assert_eq!(claude.profile_id, "claude");
    assert_eq!(claude.aliases, ["claude"]);
    assert_eq!(claude.driver.as_str(), "claude.agent-sdk");
    assert_eq!(claude.version, "official");
    assert!(claude.acp.is_none() && claude.print.is_none());
    assert_eq!(claude.login.argv, ["auth", "login", "--claudeai"]);
    assert_eq!(claude.login.flow, LoginFlow::PasteCode);
    assert_eq!(claude.login.timeout_seconds, 120);
    assert_eq!(claude.status.argv, ["auth", "status", "--json"]);
    assert_eq!(claude.status.timeout_seconds, 15);
    assert_eq!(
        claude.status.success_json_field.as_deref(),
        Some("loggedIn")
    );
    assert_eq!(claude.status.success_json_value, Some(json!(true)));
    let linux = &claude.platforms[0];
    assert_eq!(linux.key, PlatformKey::LinuxX64);
    assert_eq!(linux.max_capability, Capability::Write);
    let installer = linux.official_installer.as_ref().unwrap();
    assert_eq!(installer.binary_name, "claude");
    assert_eq!(installer.binary_paths, ["$HOME/.local/bin/claude"]);
    assert_eq!(installer.update_argv.as_deref().unwrap(), ["update"]);
    assert_eq!(
        installer.display_command(),
        "curl -fsSL 'https://claude.ai/install.sh' | bash"
    );

    let codex = parse_declaration(CODEX).unwrap();
    assert_eq!(codex.profile_id, "codex");
    assert_eq!(codex.aliases, ["codex"]);
    assert_eq!(codex.driver.as_str(), "codex.app-server");
    assert_eq!(codex.version, "official");
    assert!(codex.acp.is_none() && codex.print.is_none());
    assert_eq!(codex.login.argv, ["login", "--device-auth"]);
    assert_eq!(codex.login.flow, LoginFlow::DeviceCode);
    assert_eq!(codex.login.timeout_seconds, 300);
    assert_eq!(codex.status.argv, ["login", "status"]);
    let windows = &codex.platforms[1];
    assert_eq!(windows.key, PlatformKey::WindowsX64);
    assert_eq!(windows.max_capability, Capability::Unrestricted);
    let installer = windows.official_installer.as_ref().unwrap();
    assert_eq!(installer.binary_name, "codex.exe");
    assert_eq!(
        installer.binary_paths,
        [
            "%LOCALAPPDATA%/Programs/OpenAI/Codex/bin/codex.exe",
            "%USERPROFILE%/.codex/packages/standalone/current/bin/codex.exe",
            "%USERPROFILE%/.local/bin/codex.exe",
            "%APPDATA%/npm/codex.cmd",
        ]
    );
    assert_eq!(installer.update_argv, None);
}

#[test]
fn native_drivers_require_contract_one_and_forbid_cli_blocks() {
    for raw in [CLAUDE, CODEX] {
        for (block, value) in [
            ("acp", json!({"argv": ["acp"], "placeholders": []})),
            (
                "print",
                json!({"argv": ["--", "{prompt}"], "placeholders": ["prompt"]}),
            ),
            ("print", Value::Null),
        ] {
            assert!(parse_declaration(&mutate(raw, |row| row[block] = value)).is_err());
        }
        for version in [json!(0), json!(2), json!(1.0), json!("1")] {
            let invalid = mutate(raw, |row| row["driver"]["contract_version"] = version);
            assert!(parse_declaration(&invalid).is_err());
        }
    }
}

#[test]
fn claude_login_requires_supported_flow_and_declared_login_hosts() {
    for flow in ["paste_code", "browser_wait"] {
        let raw = mutate(CLAUDE, |row| {
            row["operations"]["login"]["flow"] = json!(flow)
        });
        assert!(parse_declaration(&raw).is_ok());
        let missing = mutate(&raw, |row| row["network"]["login_hosts"] = json!([]));
        assert!(parse_declaration(&missing).is_err());
    }
    let invalid = mutate(CLAUDE, |row| {
        row["operations"]["login"]["flow"] = json!("device_code");
    });
    assert!(parse_declaration(&invalid).is_err());
}

#[test]
fn install_requires_a_method_and_only_pinned_platforms_share_a_version() {
    let mixed = mutate(AGY, |row| {
        row["platforms"]["windows-x64"]
            .as_object_mut()
            .unwrap()
            .remove("install");
        row["platforms"]["linux-x64"]
            .as_object_mut()
            .unwrap()
            .remove("official_installer");
    });
    let declaration = parse_declaration(&mixed).unwrap();
    assert_eq!(declaration.version, "1.5.18");
    assert!(declaration.platforms[0].official_installer.is_none());
    assert!(declaration.platforms[1].install.is_none());

    let missing = mutate(&mixed, |row| {
        row["platforms"]["windows-x64"]
            .as_object_mut()
            .unwrap()
            .remove("official_installer");
    });
    assert!(parse_declaration(&missing).is_err());
    let mismatch = mutate(AGY, |row| {
        row["platforms"]["windows-x64"]["install"]["version"] = json!("1.5.19");
    });
    assert!(parse_declaration(&mismatch).is_err());
    let missing_skill_pin = mutate(GROK, |row| {
        row["platforms"]["linux-x64"]
            .as_object_mut()
            .unwrap()
            .remove("install");
    });
    let err = parse_declaration(&missing_skill_pin).unwrap_err();
    assert!(err.to_string().contains("native_skill_layout"), "{err}");
}

fn with_installer_field(raw: &[u8], platform: &str, field: &str, value: Value) -> Vec<u8> {
    mutate(raw, |row| {
        row["platforms"][platform]["official_installer"][field] = value
    })
}

#[test]
fn official_installer_url_rejects_invalid_hosts_ports_and_shell_injection() {
    for url in [
        "http://claude.ai/install.sh",
        "https://example.com/install.sh",
        "https://claude.ai.example.com/install.sh",
        concat!("https://example.com", "@", "claude.ai/install.sh"),
        concat!("https://", "@", "claude.ai/install.sh"),
        "https://claude.ai:444/install.sh",
        "https://claude.ai/install.sh#fragment",
        "https://claude.ai/install-{stable,beta}.sh",
        "https://claude.ai/install-[1-3].sh",
        "https://claude.ai/install%0a.sh",
        "https:///claude.ai/install.sh",
    ] {
        let invalid = with_installer_field(CLAUDE, "linux-x64", "url", json!(url));
        assert!(parse_declaration(&invalid).is_err(), "{url}");
    }
    for ch in [
        '\'', '"', ';', '|', '&', '$', '`', '<', '>', '\\', '\n', '\r', '\t', ' ', '’',
    ] {
        let url = format!("https://claude.ai/install.sh?value={ch}");
        for platform in ["linux-x64", "windows-x64"] {
            let invalid = with_installer_field(CLAUDE, platform, "url", json!(url));
            assert!(parse_declaration(&invalid).is_err(), "{platform}: {url:?}");
        }
    }
    let safe = with_installer_field(
        CLAUDE,
        "linux-x64",
        "url",
        json!("https://claude.ai:443/install.sh?channel=stable"),
    );
    assert!(parse_declaration(&safe).is_ok());
}

#[test]
fn official_installer_validates_shell_binary_names_and_fixed_arguments() {
    for (platform, field, value) in [
        ("linux-x64", "shell", json!("powershell")),
        ("windows-x64", "shell", json!("bash")),
        ("linux-x64", "shell", json!("sh")),
        ("linux-x64", "binary_name", json!("bin/claude")),
        ("windows-x64", "binary_name", json!("C:\\claude.exe")),
        ("windows-x64", "binary_name", json!("claude.exe & whoami")),
        ("linux-x64", "version_argv", json!([])),
        ("linux-x64", "version_argv", json!(["--version", "--debug"])),
        ("linux-x64", "update_argv", json!(["update", "--force"])),
        ("linux-x64", "update_argv", json!(["upgrade"])),
        ("linux-x64", "update_argv", json!(["sh", "-c"])),
    ] {
        let invalid = with_installer_field(CLAUDE, platform, field, value);
        assert!(parse_declaration(&invalid).is_err(), "{platform}: {field}");
    }
    let implicit = mutate(CODEX, |row| {
        row["platforms"]["linux-x64"]["official_installer"]
            .as_object_mut()
            .unwrap()
            .remove("version_argv");
    });
    let declaration = parse_declaration(&implicit).unwrap();
    let installer = declaration.platforms[0]
        .official_installer
        .as_ref()
        .unwrap();
    assert_eq!(installer.version_argv, ["--version"]);
    assert_eq!(installer.update_argv, None);
}

#[test]
fn official_binary_paths_enforce_os_prefixes_safe_characters_and_boundaries() {
    for (platform, path) in [
        ("linux-x64", "/usr/bin/claude"),
        ("linux-x64", "/$HOME/bin/claude"),
        ("linux-x64", "%USERPROFILE%/bin/claude"),
        ("linux-x64", "$HOME/"),
        ("linux-x64", "$HOME/../claude"),
        ("linux-x64", "$HOME/tools/../../claude"),
        ("linux-x64", "$HOME/tools/%2e%2e/claude"),
        ("linux-x64", "$HOME/tools/$OTHER/claude"),
        ("linux-x64", "$HOME/tools/claude;evil"),
        ("linux-x64", "$HOME/tools/claude\n"),
        ("linux-x64", "$HOME/tools/claude\u{7f}"),
        ("linux-x64", "$HOME/tools/claude "),
        ("linux-x64", " $HOME/tools/claude"),
        ("windows-x64", "$HOME/bin/claude.exe"),
        ("windows-x64", "%TEMP%/claude.exe"),
        ("windows-x64", "%APPDATA%/.. /claude.exe"),
        ("windows-x64", "%USERPROFILE%/tools\\claude.exe"),
        ("windows-x64", "%LOCALAPPDATA%/tools/claude.exe:stream"),
    ] {
        let invalid = with_installer_field(CLAUDE, platform, "binary_paths", json!([path]));
        assert!(parse_declaration(&invalid).is_err(), "{platform}: {path:?}");
    }
    for (count, valid) in [(0, false), (1, true), (8, true), (9, false)] {
        let paths: Vec<_> = (0..count)
            .map(|n| format!("%APPDATA%/My Tools/claude-{n}.exe"))
            .collect();
        let raw = with_installer_field(CLAUDE, "windows-x64", "binary_paths", json!(paths));
        assert_eq!(parse_declaration(&raw).is_ok(), valid, "count {count}");
    }
    for (length, valid) in [(200, true), (201, false)] {
        let path = format!("$HOME/{}", "a".repeat(length - "$HOME/".len()));
        let raw = with_installer_field(CLAUDE, "linux-x64", "binary_paths", json!([path]));
        assert_eq!(parse_declaration(&raw).is_ok(), valid, "length {length}");
    }
}

#[test]
fn rejects_path_traversal_unknown_auth_bad_digest_and_capability_mismatch() {
    let traversal = mutate(AGY, |value| {
        value["platforms"]["linux-x64"]["install"]["member"] = json!("../antigravity");
    });
    let err = parse_declaration(&traversal).unwrap_err();
    assert!(
        err.to_string().contains("artifact") || err.to_string().contains("path"),
        "{err}"
    );

    let nested = mutate(CURSOR, |value| {
        value["platforms"]["windows-x64"]["install"]["entrypoint_args"] = json!(["../../index.js"]);
    });
    assert!(parse_declaration(&nested).is_err());

    let auth = mutate(AGY, |value| {
        value["acp"]["home_auth_methods"] = json!(["oauth"]);
    });
    let err = parse_declaration(&auth).unwrap_err();
    assert!(err.to_string().contains("home_auth_methods"), "{err}");

    let digest = mutate(CURSOR, |value| {
        let upper = value["platforms"]["linux-x64"]["install"]["sha256"]
            .as_str()
            .unwrap()
            .to_ascii_uppercase();
        value["platforms"]["linux-x64"]["install"]["sha256"] = json!(upper);
    });
    let err = parse_declaration(&digest).unwrap_err();
    assert!(
        err.to_string().to_ascii_lowercase().contains("sha-256"),
        "{err}"
    );

    let linux_unrestricted = mutate(CURSOR, |value| {
        value["platforms"]["linux-x64"]["max_capability"] = json!("unrestricted");
    });
    assert!(parse_declaration(&linux_unrestricted).is_err());

    let windows_read = mutate(CURSOR, |value| {
        value["platforms"]["windows-x64"]["max_capability"] = json!("read");
    });
    let err = parse_declaration(&windows_read).unwrap_err();
    assert!(
        err.to_string().to_ascii_lowercase().contains("windows")
            || err.to_string().contains("unrestricted"),
        "{err}"
    );

    let reserved = mutate(GROK, |value| {
        value["schema"] = json!("kotoyose.provider/1");
    });
    assert!(parse_declaration(&reserved).is_err());
}
