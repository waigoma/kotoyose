//! preset 方針による承認判断とセッション許可。
#![cfg(unix)]
mod common;
use common::*;
use futures_util::StreamExt;
use kotoyose_domain::{
    ApprovalMode, AuthConfig, Surface,
    approval::{ApprovalPolicy, PresetId, Rule, ToolClass, TurnApproval},
};
use kotoyose_runtime::{
    AgentDriver, ApprovalDecision, ApprovalRegistry, ClaudeDriver, TurnApprovals, TurnEvent,
    TurnRequest, drivers::codex::codex_approval_policy,
};
use std::{collections::BTreeSet, sync::Arc, time::Duration};

fn policy_request(preset: PresetId) -> TurnRequest {
    let mut req = request();
    req.approval = TurnApproval::Policy(ApprovalPolicy::preset(preset));
    req
}

fn with_channel(req: &mut TurnRequest) -> Arc<ApprovalRegistry> {
    let registry = Arc::new(ApprovalRegistry::new(Duration::from_secs(2)));
    req.approvals = Some(Arc::new(TurnApprovals::new(registry.clone(), "owner")));
    registry
}

fn driver(binary: String) -> ClaudeDriver {
    ClaudeDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    }
}

/// 各 can_use_tool 要求に対する期待応答 (allow / deny) を順に検証する fake CLI。
fn tool_script(dir: &std::path::Path, calls: &[(&str, &str)]) -> String {
    let mut body = String::from(
        "v=read();emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id']}})\nread()\n",
    );
    for (tool, expected) in calls {
        body.push_str(&format!(
            "emit({{'type':'control_request','request_id':'r','request':{{'subtype':'can_use_tool','tool_name':'{tool}','tool_use_id':'t','input':{{}}}}}})\nv=read();assert v['response']['response']['behavior']=='{expected}', v\n"
        ));
    }
    body.push_str("emit({'type':'result','is_error':False,'session_id':'s'})\n");
    script(dir, &body)
}

fn permission_requests(events: &[TurnEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|e| match e {
            TurnEvent::PermissionRequest { tool_kind, .. } => Some(tool_kind.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn preset_rules_decide_without_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let binary = tool_script(
        dir.path(),
        &[("Edit", "allow"), ("Read", "allow"), ("Bash", "allow")],
    );
    let mut req = policy_request(PresetId::EditAutoAsk);
    let registry = with_channel(&mut req);
    let events = collect(driver(binary).run_turn(req).await.unwrap(), Some(&registry)).await;
    success(&events, Some("s"));
    assert_eq!(permission_requests(&events), ["execute"]);
}

#[tokio::test]
async fn deny_rule_refuses_without_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let binary = tool_script(dir.path(), &[("Read", "allow"), ("Edit", "deny")]);
    let mut req = policy_request(PresetId::ReadOnly);
    let registry = with_channel(&mut req);
    let events = collect(driver(binary).run_turn(req).await.unwrap(), Some(&registry)).await;
    success(&events, Some("s"));
    assert!(permission_requests(&events).is_empty());
}

#[tokio::test]
async fn ask_without_approval_channel_denies() {
    let dir = tempfile::tempdir().unwrap();
    let binary = tool_script(dir.path(), &[("Edit", "allow"), ("Bash", "deny")]);
    let req = policy_request(PresetId::EditAutoAsk);
    assert!(req.approvals.is_none());
    let events = collect(driver(binary).run_turn(req).await.unwrap(), None).await;
    success(&events, Some("s"));
    assert!(permission_requests(&events).is_empty());
}

#[tokio::test]
async fn allow_for_session_grants_class_for_rest_of_turn() {
    let dir = tempfile::tempdir().unwrap();
    // 1 回目の execute は確認し、2 回目は許可済み。other は別分類なので改めて確認し拒否する。
    let binary = tool_script(
        dir.path(),
        &[("Bash", "allow"), ("Bash", "allow"), ("WebFetch", "deny")],
    );
    let mut req = policy_request(PresetId::EditAutoAsk);
    let registry = with_channel(&mut req);
    let approvals = req.approvals.clone().unwrap();
    let mut stream = driver(binary).run_turn(req).await.unwrap();
    let mut events = vec![];
    let mut answers = vec![
        ApprovalDecision::RejectOnce,
        ApprovalDecision::AllowForSession,
    ];
    while let Some(event) = tokio::time::timeout(Duration::from_secs(10), stream.next())
        .await
        .expect("bounded test")
    {
        if let TurnEvent::PermissionRequest { request_id, .. } = &event {
            assert!(registry.decide("owner", request_id, answers.pop().unwrap()));
        }
        events.push(event);
    }
    success(&events, Some("s"));
    assert_eq!(permission_requests(&events), ["execute", "other"]);
    assert_eq!(
        approvals.granted_classes(),
        BTreeSet::from([ToolClass::Execute])
    );
}

#[test]
fn turn_approvals_grants_are_shared_and_seedable() {
    let registry = Arc::new(ApprovalRegistry::default());
    let approvals = TurnApprovals::new(registry.clone(), "owner")
        .with_grants(BTreeSet::from([ToolClass::Edit]));
    assert!(approvals.granted(ToolClass::Edit));
    assert!(!approvals.granted(ToolClass::Execute));
    approvals.grant(ToolClass::Execute);
    assert_eq!(
        approvals.granted_classes(),
        BTreeSet::from([ToolClass::Edit, ToolClass::Execute])
    );
    let other = TurnApprovals::new(registry, "owner");
    assert!(other.granted_classes().is_empty());
}

#[test]
fn codex_approval_policy_table() {
    let legacy = |approval| TurnApproval::Legacy {
        surface: Surface::Write,
        approval,
    };
    let preset = |id| TurnApproval::Policy(ApprovalPolicy::preset(id));
    assert_eq!(
        codex_approval_policy(&legacy(ApprovalMode::Client)),
        "on-request"
    );
    assert_eq!(codex_approval_policy(&legacy(ApprovalMode::Auto)), "never");
    assert_eq!(
        codex_approval_policy(&preset(PresetId::EditAutoAsk)),
        "untrusted"
    );
    assert_eq!(
        codex_approval_policy(&preset(PresetId::AskAll)),
        "untrusted"
    );
    // Deny や Ask がある方針は、Codex が承認要求を出す untrusted にして判断を runtime へ集める。
    assert_eq!(
        codex_approval_policy(&preset(PresetId::EditAuto)),
        "untrusted"
    );
    assert_eq!(
        codex_approval_policy(&preset(PresetId::ReadOnly)),
        "untrusted"
    );
    assert_eq!(codex_approval_policy(&preset(PresetId::Full)), "never");
    // read まで確認する方針だけが on-request になる。
    let mut ask_read = ApprovalPolicy::preset(PresetId::EditAutoAsk);
    ask_read.rules.read = Rule::Ask;
    assert_eq!(
        codex_approval_policy(&TurnApproval::Policy(ask_read)),
        "on-request"
    );
}
