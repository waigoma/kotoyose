use super::*;

#[tokio::test]
async fn legacy_auto_allow_set() {
    let (tx, _rx) = mpsc::channel(1);
    let mut req = TurnRequest {
        conversation_key: String::new(),
        alias_name: String::new(),
        model: String::new(),
        messages: Vec::new(),
        cwd: None,
        reasoning_effort: None,
        surface: Surface::Write,
        approval: ApprovalMode::Auto,
        timeout_seconds: 30,
        resume_session_id: None,
        system_prompt: None,
        mcps: Default::default(),
        resolved_secret: None,
        approvals: None,
        isolated: false,
        read_only_mounts: Vec::new(),
    };
    let kinds = [
        "read", "search", "think", "edit", "write", "delete", "move", "execute", "fetch", "",
    ];
    for (surface, allowed) in [
        (Surface::Read, &["read", "search"][..]),
        (Surface::Write, &["read", "search", "edit", "write"][..]),
        (Surface::Full, &kinds[..]),
    ] {
        req.surface = surface;
        for (approval, allowed) in [
            (ApprovalMode::Auto, allowed),
            (ApprovalMode::Client, &[][..]),
        ] {
            req.approval = approval;
            for kind in kinds {
                assert_eq!(
                    permission(&req, &tx, "id", "tool", kind).await.unwrap(),
                    allowed.contains(&kind),
                    "{surface:?}/{approval:?}: {kind:?}",
                );
            }
        }
    }
}
