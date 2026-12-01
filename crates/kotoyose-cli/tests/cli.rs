use std::{fs, process::Command};

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kotoyose-cli"))
}
#[test]
fn check_example_version_and_validation_errors() {
    let input = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config.example.yml");
    let output = cli()
        .args(["migrate-config", input, "--check"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("validated"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("YOUR_MCP_TOKEN"));
    let output = cli().arg("version").output().unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains(env!("CARGO_PKG_VERSION")));
    assert!(
        !cli()
            .args(["validate-config", input])
            .output()
            .unwrap()
            .status
            .success()
    );
}
#[test]
fn output_roundtrip_and_check_does_not_write() {
    let temp = std::env::temp_dir().join(format!("kotoyose-cli-test-{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    let input = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config.example.yml");
    let path = temp.join("v2.yml");
    let output = cli()
        .args(["migrate-config", input, "--check", "--out"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!path.exists());
    let output = cli()
        .args(["migrate-config", input, "--out"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    let output = cli().arg("validate-config").arg(&path).output().unwrap();
    assert!(output.status.success());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(
        !cli()
            .args(["migrate-config", input, "--out"])
            .arg(&path)
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::remove_file(path).unwrap();
    fs::remove_dir(temp).unwrap();
}
