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
