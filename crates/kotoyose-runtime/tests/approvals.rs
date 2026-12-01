use kotoyose_runtime::{
    ApprovalDecision, ApprovalRegistry, RuntimeError, TurnApprovals, TurnEvent,
};
use std::{sync::Arc, time::Duration};
#[tokio::test]
async fn principal_capacity_and_drop_cleanup() {
    let registry = Arc::new(ApprovalRegistry::new(Duration::from_secs(1)));
    let approvals = TurnApprovals::new(registry.clone(), "alice");
    let other = TurnApprovals::new(registry.clone(), "bob");
    let mut pending = vec![];
    for _ in 0..64 {
        pending.push(approvals.request("tool", "title", "read").unwrap());
    }
    assert!(matches!(
        approvals.request("tool", "title", "read"),
        Err(RuntimeError::CapacityExhausted)
    ));
    assert!(other.request("tool", "title", "read").is_ok());
    let (event, wait) = pending.pop().unwrap();
    let TurnEvent::PermissionRequest { request_id, .. } = event else {
        panic!()
    };
    assert!(!registry.decide("bob", &request_id, ApprovalDecision::AllowOnce));
    assert!(registry.decide("alice", &request_id, ApprovalDecision::AllowOnce));
    assert_eq!(wait.wait().await.unwrap(), ApprovalDecision::AllowOnce);
    assert!(!registry.decide("alice", &request_id, ApprovalDecision::AllowOnce));
    pending.clear();
    for _ in 0..64 {
        pending.push(approvals.request("tool", "title", "read").unwrap());
    }
}
#[tokio::test]
async fn timeout_and_reject_once() {
    let registry = Arc::new(ApprovalRegistry::new(Duration::from_millis(10)));
    let approvals = TurnApprovals::new(registry.clone(), "alice");
    let (event, wait) = approvals.request("tool", "title", "read").unwrap();
    let TurnEvent::PermissionRequest { request_id, .. } = event else {
        panic!()
    };
    assert_eq!(wait.wait().await.unwrap(), ApprovalDecision::RejectOnce);
    assert!(!registry.decide("alice", &request_id, ApprovalDecision::AllowOnce));
    let (_, wait) = approvals.request("tool", "title", "read").unwrap();
    assert!(registry.decide("alice", &wait.id, ApprovalDecision::RejectOnce));
    assert_eq!(wait.wait().await.unwrap(), ApprovalDecision::RejectOnce);
}
