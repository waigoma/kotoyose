use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=../pyproject.toml");
    let source = std::fs::read_to_string("../pyproject.toml").expect("read pyproject.toml");
    let project: toml::Table = source.parse().expect("parse pyproject.toml");
    let version = project["project"]["version"]
        .as_str()
        .expect("project.version must be a string");
    assert_eq!(
        version,
        env!("CARGO_PKG_VERSION"),
        "Cargo.toml and pyproject.toml must use the same package version"
    );
    println!("cargo:rustc-env=KOTOYOSE_PACKAGE_VERSION={version}");

    println!("cargo:rerun-if-changed=../src/kotoyose");
    println!("cargo:rerun-if-env-changed=KOTOYOSE_BUILD_PYTHON");
    let python = env::var_os("KOTOYOSE_BUILD_PYTHON")
        .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
    let catalog = Command::new(python)
        .args(["-B", "-m", "kotoyose.child_catalog"])
        .env("PYTHONPATH", "../src")
        .output()
        .expect("start Python to generate the child catalog");
    assert!(
        catalog.status.success(),
        "generate child catalog: {}",
        String::from_utf8_lossy(&catalog.stderr)
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    fs::write(out.join("child_components.json"), catalog.stdout).expect("write child catalog");
}
