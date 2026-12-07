#![allow(dead_code)]
use futures_util::StreamExt;
use kotoyose_domain::{ApprovalMode, Surface, approval::TurnApproval};
use kotoyose_protocol::{ChatMessage, MessageContent};
use kotoyose_runtime::{
    ApprovalDecision, ApprovalRegistry, TurnApprovals, TurnEvent, TurnRequest, TurnStream,
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
pub fn legacy(surface: Surface, approval: ApprovalMode) -> TurnApproval {
    TurnApproval::Legacy { surface, approval }
}
pub fn request() -> TurnRequest {
    TurnRequest {
        conversation_key: "conversation".into(),
        alias_name: "test".into(),
        model: "test-model".into(),
        messages: vec![ChatMessage {
            role: "user".into(),
            content: MessageContent::Text("hello".into()),
        }],
        cwd: None,
        reasoning_effort: None,
        approval: legacy(Surface::Read, ApprovalMode::Auto),
        timeout_seconds: 5,
        fork_from: None,
        turn_reference: Default::default(),
        resume_session_id: None,
        system_prompt: None,
        mcps: BTreeMap::new(),
        resolved_secret: None,
        approvals: None,
        isolated: false,
        read_only_mounts: Vec::new(),
    }
}
pub fn approvals(req: &mut TurnRequest) -> Arc<ApprovalRegistry> {
    let registry = Arc::new(ApprovalRegistry::new(Duration::from_secs(2)));
    req.approval = legacy(req.approval.ceiling(), ApprovalMode::Client);
    req.approvals = Some(Arc::new(TurnApprovals::new(registry.clone(), "owner")));
    registry
}
pub async fn collect(
    mut stream: TurnStream,
    registry: Option<&ApprovalRegistry>,
) -> Vec<TurnEvent> {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut events = vec![];
        while let Some(e) = stream.next().await {
            if let TurnEvent::PermissionRequest { request_id, .. } = &e
                && let Some(r) = registry
            {
                assert!(!r.decide("other", request_id, ApprovalDecision::AllowOnce));
                assert!(r.decide("owner", request_id, ApprovalDecision::AllowOnce));
                assert!(!r.decide("owner", request_id, ApprovalDecision::AllowOnce));
            }
            events.push(e);
        }
        events
    })
    .await
    .expect("bounded test")
}
pub fn success(events: &[TurnEvent], id: Option<&str>) {
    assert!(
        !events.iter().any(|e| matches!(e, TurnEvent::Error { .. })),
        "{events:?}"
    );
    assert!(events.iter().any(|e|matches!(e,TurnEvent::Done {runtime_session_id,..} if runtime_session_id.as_deref()==id)),"{events:?}");
}
#[cfg(unix)]
pub fn script(dir: &std::path::Path, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("fake-cli");
    std::fs::write(&path,format!("#!/usr/bin/env python3\nimport sys,json,os\ndef emit(v):\n print(json.dumps(v),flush=True)\ndef read():\n return json.loads(sys.stdin.readline())\ndef reply(v,result):\n emit({{'jsonrpc':'2.0','id':v['id'],'result':result}})\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path.to_string_lossy().into()
}
