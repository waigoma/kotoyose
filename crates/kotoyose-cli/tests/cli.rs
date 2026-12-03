use std::{fs, process::Command};

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kotoyose-cli"))
}
const EXAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config.example.yml");

#[test]
fn example_config_is_valid_in_both_spellings() {
    for args in [
        vec!["validate-config", EXAMPLE],
        vec!["validate", "--config", EXAMPLE],
    ] {
        let output = cli().args(&args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("Configuration valid"));
    }
}
#[test]
fn version_and_invalid_config_are_reported() {
    let output = cli().arg("version").output().unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains(env!("CARGO_PKG_VERSION")));

    let temp = std::env::temp_dir().join(format!("kotoyose-cli-test-{}", std::process::id()));
    fs::create_dir_all(&temp).unwrap();
    let path = temp.join("config.yml");
    fs::write(&path, "version: 2\nunknown_key: true\n").unwrap();
    let invalid = cli().arg("validate-config").arg(&path).output().unwrap();
    fs::remove_dir_all(&temp).unwrap();
    assert!(!invalid.status.success());
    assert!(
        !cli()
            .arg("migrate-config")
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn isolated_subscription_warns_on_stderr_in_both_spellings() {
    let temp = std::env::temp_dir().join(format!("kotoyose-cli-warnings-{}", std::process::id()));
    fs::create_dir_all(&temp).unwrap();
    let path = temp.join("config.yml");
    fs::write(
        &path,
        "version: 2\nconnections:\n  cli:\n    driver: codex\n    on: isolated\n    auth: {kind: subscription}\n",
    )
    .unwrap();
    let outputs = [
        cli().arg("validate-config").arg(&path).output(),
        cli().args(["validate", "--config"]).arg(&path).output(),
    ];
    fs::remove_dir_all(&temp).unwrap();
    for output in outputs {
        let output = output.unwrap();
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(output.stdout, b"Configuration valid\n");
        assert_eq!(
            output.stderr,
            b"warning: connection 'cli' runs isolated with subscription auth but has no config_dir; log in with the official CLI into a Kotoyose-only config_dir (see the usage guide)\n"
        );
    }
}

#[test]
fn suggest_components_prints_yaml_and_never_writes_the_input() {
    let temp = std::env::temp_dir().join(format!("kotoyose-cli-suggest-{}", std::process::id()));
    fs::create_dir_all(&temp).unwrap();
    let path = temp.join("config.yml");
    let source = "version: 2\nconnections:\n  cli: {driver: claude, provider: example, auth: {kind: subscription}}\naliases:\n  fast: {connection: cli, model: Vendor/Model-1}\n";
    fs::write(&path, source).unwrap();
    let output = cli().arg("suggest-components").arg(&path).output().unwrap();
    let after = fs::read_to_string(&path).unwrap();
    let invalid = temp.join("invalid.yml");
    fs::write(&invalid, "version: 2\nunknown_key: true\n").unwrap();
    let rejected = cli()
        .arg("suggest-components")
        .arg(&invalid)
        .output()
        .unwrap();
    fs::remove_dir_all(&temp).unwrap();

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // 入力ファイルは読むだけで、書き換えない。
    assert_eq!(after, source);
    let printed: serde_yaml_ng::Value = serde_yaml_ng::from_slice(&output.stdout).unwrap();
    assert_eq!(
        printed["compose"]["fast"]["model"],
        "example/Vendor/Model-1"
    );
    assert_eq!(printed["compose"]["fast"]["place"], "host");
    // 接続が一意なので上書きは要らない。
    assert!(printed["models"].as_mapping().unwrap().is_empty());
    // 不正な設定は何も出さずに失敗する。
    assert!(!rejected.status.success());
    assert!(rejected.stdout.is_empty());
}
