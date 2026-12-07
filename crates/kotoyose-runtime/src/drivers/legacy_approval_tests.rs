use super::*;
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
        fork_from: None,
        turn_reference: Default::default(),
        resume_session_id: None,
        system_prompt: None,
        mcps: Default::default(),
        resolved_secret: None,
        approvals,
        isolated: false,
        read_only_mounts: Vec::new(),
    }
}

fn legacy(surface: Surface, approval: ApprovalMode) -> TurnApproval {
    TurnApproval::Legacy { surface, approval }
}

const KINDS: [&str; 10] = [
    "read", "search", "think", "edit", "write", "delete", "move", "execute", "fetch", "",
];

#[tokio::test]
async fn legacy_matrix_unchanged() {
    let (tx, _rx) = mpsc::channel(1);
    for (surface, allowed) in [
        (Surface::Read, &["read", "search"][..]),
        (Surface::Write, &["read", "search", "edit", "write"][..]),
        (Surface::Full, &KINDS[..]),
    ] {
        for (approval, allowed) in [
            (ApprovalMode::Auto, allowed),
            (ApprovalMode::Client, &[][..]),
        ] {
            let req = request(legacy(surface, approval), None);
            for kind in KINDS {
                assert_eq!(
                    permission(&req, &tx, "id", "tool", kind).await.unwrap(),
                    allowed.contains(&kind),
                    "{surface:?}/{approval:?}: {kind:?}",
                );
            }
        }
    }
}

/// B18: 旧 write/auto は分類へ変換されない。delete / move / think は自動許可されず、確認も出ない。
#[tokio::test]
async fn legacy_write_auto_does_not_allow_delete_move_think() {
    let (tx, mut rx) = mpsc::channel(8);
    let req = request(legacy(Surface::Write, ApprovalMode::Auto), None);
    for kind in ["delete", "move", "think"] {
        assert!(!permission(&req, &tx, "id", "tool", kind).await.unwrap());
    }
    assert!(rx.try_recv().is_err());
}

/// B18: 旧 write/client は delete / move / think を含む全種別で確認を出す。
#[tokio::test]
async fn legacy_write_client_asks_for_delete_move_think() {
    let (tx, mut rx) = mpsc::channel(8);
    let registry = Arc::new(crate::ApprovalRegistry::default());
    let approvals = Arc::new(TurnApprovals::new(registry.clone(), "owner"));
    let req = request(
        legacy(Surface::Write, ApprovalMode::Client),
        Some(approvals),
    );
    for kind in ["delete", "move", "think"] {
        let answer = {
            let registry = registry.clone();
            tokio::spawn(async move {
                let Some(TurnEvent::PermissionRequest {
                    request_id,
                    tool_kind,
                    ..
                }) = rx.recv().await
                else {
                    panic!("no permission request");
                };
                assert!(registry.decide("owner", &request_id, ApprovalDecision::AllowOnce));
                (tool_kind, rx)
            })
        };
        assert!(permission(&req, &tx, "id", "tool", kind).await.unwrap());
        let (asked, back) = answer.await.unwrap();
        assert_eq!(asked, kind);
        rx = back;
    }
}
