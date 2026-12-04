use kotoyose_domain::{FileDiff, ToolOutput};
use kotoyose_runtime::drivers::{cap_tool_input, cap_tool_output};
use serde_json::json;

#[test]
fn caps_nested_input_strings_at_utf8_boundaries() {
    let input = json!({"content": "a".repeat(70 * 1024), "nested": ["界".repeat(24 * 1024), true, "ok", "b".repeat(64 * 1024)]});
    let capped = cap_tool_input(input);
    let marker = "…[truncated]";
    assert_eq!(
        capped["content"],
        format!("{}{marker}", "a".repeat(64 * 1024))
    );
    assert_eq!(
        capped["nested"][0],
        format!("{}{marker}", "界".repeat((64 * 1024) / 3))
    );
    assert_eq!(capped["nested"][1], true);
    assert_eq!(capped["nested"][2], "ok");
    assert_eq!(capped["nested"][3], "b".repeat(64 * 1024));
}

#[test]
fn caps_serialized_diff_batch_and_marks_output() {
    let diffs = (0..5)
        .map(|n| FileDiff {
            path: format!("{n}.rs"),
            unified: Some("\n".repeat(60 * 1024)),
            ..Default::default()
        })
        .collect();
    let capped = cap_tool_output(ToolOutput {
        diffs,
        exit_code: Some(2),
        ..Default::default()
    });
    assert!(capped.truncated);
    assert_eq!(capped.exit_code, Some(2));
    assert!(!capped.diffs.is_empty());
    assert_eq!(capped.diffs[0].path, "0.rs");
    assert!(serde_json::to_vec(&capped.diffs).unwrap().len() <= 256 * 1024);
}

#[test]
fn caps_each_output_string_and_preserves_existing_truncation() {
    let oversized = "界".repeat(24 * 1024);
    let capped = cap_tool_output(ToolOutput {
        text: Some(oversized.clone()),
        diffs: vec![FileDiff {
            path: "a.rs".into(),
            old_text: Some(oversized),
            new_text: Some("x".into()),
            unified: None,
        }],
        ..Default::default()
    });
    assert!(capped.truncated);
    assert_eq!(capped.text.as_ref().unwrap().len(), (64 * 1024) / 3 * 3);
    assert_eq!(capped.diffs[0].old_text, capped.text);
    assert_eq!(cap_tool_output(capped.clone()), capped);
    assert_eq!(
        cap_tool_output(ToolOutput::default()),
        ToolOutput::default()
    );
}

#[test]
fn tool_input_has_a_serialized_budget() {
    let input = serde_json::json!(vec!["\n".repeat(64 * 1024); 5]);
    let capped = cap_tool_input(input);
    assert!(serde_json::to_vec(&capped).unwrap().len() <= 256 * 1024);
    assert_eq!(capped["truncated"], true);
}
