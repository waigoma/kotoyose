use super::*;
#[test]
fn masks_nested_settings_and_mcp_secrets() {
    let mut value = json!({"mcp":{"env":{"API_KEY":"inline","TOKEN":"secret:ref","EMPTY_TOKEN":""},"headers":{"Authorization":"Bearer inline"}},"array":[{"password":"private"}]});
    mask_inline_secrets(&mut value);
    assert_eq!(value["mcp"]["env"]["API_KEY"], "***");
    assert_eq!(value["mcp"]["env"]["TOKEN"], "secret:ref");
    assert_eq!(value["mcp"]["env"]["EMPTY_TOKEN"], "");
    assert_eq!(value["mcp"]["headers"]["Authorization"], "***");
    assert_eq!(value["array"][0]["password"], "***");
    let mut settings = json!({"nested":{"API_KEY":"inline"}});
    mask_setting_values(&mut settings);
    assert_eq!(settings["nested"]["API_KEY"]["set"], true);
    assert!(!settings.to_string().contains("inline"));
}
