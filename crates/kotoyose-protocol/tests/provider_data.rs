use kotoyose_protocol::{
    Capability, DataDriver, PlatformKey, bundled_declarations, document_sha256, parse_declaration,
};
use serde_json::{Value, json};

const GROK: &[u8] = include_bytes!("../../../src/kotoyose/provider_declarations/grok-build.json");
const AGY: &[u8] = include_bytes!("../../../src/kotoyose/provider_declarations/agy-cli.json");
const CURSOR: &[u8] = include_bytes!("../../../src/kotoyose/provider_declarations/cursor-cli.json");

fn mutate(raw: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(raw).unwrap();
    edit(&mut value);
    serde_json::to_vec(&value).unwrap()
}

#[test]
fn parses_bundled_declarations_and_pins_exact_document_bytes() {
    let bundled = bundled_declarations();
    assert_eq!(bundled.len(), 3);
    for (raw, id) in [
        (GROK, "grok-build"),
        (AGY, "agy-cli"),
        (CURSOR, "cursor-cli"),
    ] {
        let declaration = parse_declaration(raw).unwrap();
        assert_eq!(declaration.id, id);
        assert_eq!(declaration.driver, DataDriver::CliAcp);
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
    assert_eq!(windows.install.entrypoint_args, ["index.js"]);
    assert_eq!(windows.install.entrypoint.as_deref(), Some("node.exe"));
    assert_eq!(
        windows.install.format,
        kotoyose_protocol::ArchiveFormat::Zip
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
