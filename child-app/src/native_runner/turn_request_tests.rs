//! Host が送る承認方式から TurnRequest の approval を組み立てる。
use super::resolve_turn;
use crate::state::Policy;
use kotoyose_domain::{
    ApprovalMode, Surface,
    approval::{ApprovalPolicy, PresetId, TurnApproval},
};
use serde_json::{Value, json};

fn request(preset: Value) -> anyhow::Result<kotoyose_runtime::TurnRequest> {
    let home = tempfile::tempdir().unwrap();
    let policy = Policy::parse(
        &json!({"workspace_roots":[],"adapters":[],"mcp":{},"local_llm":{"local":{"url":"http://127.0.0.1:11434/v1","models":["m"]}}})
            .to_string(),
    )
    .unwrap();
    let payload = json!({
        "route":{"driver":"openai.chat","model":"m"},
        "connection":{"local_llm":"local"},
        "prompt":{"text":"hello"},
        "preset":preset,
    });
    resolve_turn(home.path(), "host", &policy, &payload).map(|(_, request)| request)
}

fn policy_json(id: PresetId) -> Value {
    serde_json::to_value(ApprovalPolicy::preset(id)).unwrap()
}

#[test]
fn request_from_an_older_host_keeps_the_legacy_approval() {
    assert_eq!(
        resolve(json!({"agent":{"surface":"read"}})).unwrap(),
        TurnApproval::Legacy {
            surface: Surface::Read,
            approval: ApprovalMode::Client,
        }
    );
}

#[test]
fn request_with_a_policy_carries_the_rules() {
    // ルールはそのまま、上限だけが Child の surface (read) に収まる。
    let mut expected = ApprovalPolicy::preset(PresetId::EditAutoAsk);
    expected.ceiling = Surface::Read;
    assert_eq!(
        resolve(
            json!({"agent":{"surface":"read"},"approval_policy":policy_json(PresetId::EditAutoAsk)})
        )
        .unwrap(),
        TurnApproval::Policy(expected)
    );
}

#[test]
fn policy_ceiling_never_exceeds_the_surface_the_child_runs_at() {
    let TurnApproval::Policy(policy) =
        resolve(json!({"agent":{"surface":"read"},"approval_policy":policy_json(PresetId::Full)}))
            .unwrap()
    else {
        panic!("expected a policy")
    };
    assert_eq!(policy.ceiling, Surface::Read);
}

#[test]
fn malformed_policy_is_an_error_not_a_default() {
    for bad in [json!("edit-auto"), json!({"ceiling":"write"}), json!(7)] {
        assert!(resolve(json!({"approval_policy":bad})).is_err());
    }
}

fn resolve(preset: Value) -> anyhow::Result<TurnApproval> {
    request(preset).map(|req| req.approval)
}

#[test]
fn turn_request_keeps_timeouts_up_to_a_day() {
    for (input, expected) in [(7200, 7200), (100000, 86400)] {
        assert_eq!(
            request(json!({"timeout_seconds": input}))
                .unwrap()
                .timeout_seconds,
            expected
        );
    }
}
