//! 予約 MCP `kotoyose` のツールは preset / 旧 mode を問わず確認なしで許可する (C4)。
use super::*;
use kotoyose_domain::approval::{ApprovalPolicy, PresetId};
use std::sync::Arc;

fn request(approval: TurnApproval, approvals: Option<Arc<TurnApprovals>>) -> TurnRequest {
    TurnRequest {
        conversation_key: String::new(),
        alias_name: String::new(),
        model: String::new(),
        messages: Vec::new(),
        cwd: None,
        reasoning_effort: None,
        approval,
        timeout_seconds: 30,
        resume_session_id: None,
        system_prompt: None,
        mcps: Default::default(),
        resolved_secret: None,
        approvals,
        isolated: false,
        read_only_mounts: Vec::new(),
    }
}

fn policy(id: PresetId) -> TurnApproval {
    TurnApproval::Policy(ApprovalPolicy::preset(id))
}

fn approvals() -> Arc<TurnApprovals> {
    Arc::new(TurnApprovals::new(
        Arc::new(crate::ApprovalRegistry::default()),
        "owner",
    ))
}

fn approvals_modes() -> Vec<(&'static str, TurnApproval)> {
    vec![
        ("read-only", policy(PresetId::ReadOnly)),
        ("edit-auto", policy(PresetId::EditAuto)),
        ("edit-auto-ask", policy(PresetId::EditAutoAsk)),
        ("ask-all", policy(PresetId::AskAll)),
        (
            "legacy-read-client",
            TurnApproval::Legacy {
                surface: Surface::Read,
                approval: ApprovalMode::Client,
            },
        ),
        (
            "legacy-read-auto",
            TurnApproval::Legacy {
                surface: Surface::Read,
                approval: ApprovalMode::Auto,
            },
        ),
    ]
}

#[test]
fn predicate_accepts_only_the_reserved_server() {
    assert!(is_reserved_delegation_tool("kotoyose", "list_agents"));
    assert!(!is_reserved_delegation_tool("kotoyose2", "list_agents"));
    assert!(!is_reserved_delegation_tool("other", "list_agents"));
    assert!(!is_reserved_delegation_tool("kotoyose", ""));
}

#[test]
fn name_parsers_split_server_and_tool() {
    assert_eq!(
        claude_mcp_tool("mcp__kotoyose__list_agents"),
        Some(("kotoyose", "list_agents"))
    );
    assert_eq!(claude_mcp_tool("Bash"), None);
    assert_eq!(
        acp_mcp_tool("list_agents (kotoyose MCP Server)"),
        Some(("kotoyose", "list_agents"))
    );
    assert_eq!(acp_mcp_tool("kotoyose: list_agents"), None);
}

#[tokio::test]
async fn claude_allows_reserved_tools_without_asking() {
    for (label, mode) in approvals_modes() {
        let (tx, mut rx) = mpsc::channel(4);
        let req = request(mode, Some(approvals()));
        assert!(
            claude::claude_permission(&req, &tx, "id", "mcp__kotoyose__list_agents")
                .await
                .unwrap(),
            "{label}"
        );
        assert!(rx.try_recv().is_err(), "{label}: no permission request");
    }
}

#[tokio::test]
async fn claude_keeps_other_mcp_behaviour() {
    let (tx, mut rx) = mpsc::channel(4);
    let req = request(policy(PresetId::ReadOnly), None);
    assert!(
        !claude::claude_permission(&req, &tx, "id", "mcp__other__list_agents")
            .await
            .unwrap()
    );
    let req = request(policy(PresetId::AskAll), Some(approvals()));
    let ask = tokio::spawn(async move {
        claude::claude_permission(&req, &tx, "id", "mcp__other__list_agents").await
    });
    assert!(matches!(
        rx.recv().await,
        Some(TurnEvent::PermissionRequest { .. })
    ));
    ask.abort();
}

#[tokio::test]
async fn acp_allows_reserved_tools_without_asking() {
    let tool = serde_json::json!({"toolCallId":"t","title":"list_agents (kotoyose MCP Server)","kind":"other"});
    for (label, mode) in approvals_modes() {
        let (tx, mut rx) = mpsc::channel(4);
        let req = request(mode, Some(approvals()));
        assert!(
            acp::acp_permission(&req, &tx, &tool).await.unwrap(),
            "{label}"
        );
        assert!(rx.try_recv().is_err(), "{label}: no permission request");
    }
}

#[tokio::test]
async fn acp_keeps_other_mcp_behaviour() {
    let tool = serde_json::json!({"toolCallId":"t","title":"list_agents (other MCP Server)","kind":"other"});
    let (tx, _rx) = mpsc::channel(4);
    let req = request(policy(PresetId::ReadOnly), None);
    assert!(!acp::acp_permission(&req, &tx, &tool).await.unwrap());
}

#[test]
fn codex_approves_only_the_reserved_server_config() {
    use kotoyose_domain::McpServer;
    let mut req = request(policy(PresetId::ReadOnly), None);
    for name in ["kotoyose", "other"] {
        req.mcps.insert(
            name.into(),
            McpServer::Http {
                url: "http://127.0.0.1:1/mcp".into(),
                headers: Default::default(),
            },
        );
    }
    let servers = codex::codex_mcp_servers(&req).unwrap();
    assert_eq!(
        servers["kotoyose"]["default_tools_approval_mode"],
        "approve"
    );
    assert!(
        servers["other"]
            .get("default_tools_approval_mode")
            .is_none()
    );
}
