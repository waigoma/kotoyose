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
}
