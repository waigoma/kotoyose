use super::*;
use kotoyose_domain::ConfigV2;

fn body(extra: Value) -> ProjectBody {
    let mut value = json!({"label": "Alpha", "place": "work", "folder": "/work/alpha"});
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(value).unwrap()
}

fn refusal(config: &ConfigV2, body: &ProjectBody) -> String {
    check_references(config, body).unwrap_err().detail
}

#[test]
fn check_references_accepts_empty_references_and_names_the_missing_one() {
    let config = ConfigV2::default();
    assert!(check_references(&config, &body(json!({}))).is_ok());
    assert_eq!(
        refusal(&config, &body(json!({"label": "  "}))),
        "label is required"
    );
    assert_eq!(
        refusal(&config, &body(json!({"engine": "ghost"}))),
        "unknown engine: ghost"
    );
    assert_eq!(
        refusal(&config, &body(json!({"toolset": "ghost"}))),
        "unknown toolset: ghost"
    );
    assert_eq!(
        refusal(&config, &body(json!({"approval": "ghost-preset"}))),
        "unknown approval preset: ghost-preset"
    );
}
