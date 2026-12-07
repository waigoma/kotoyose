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

#[tokio::test]
async fn approval_wait_extends_turn_deadline() {
    use kotoyose_runtime::drivers::run_with_turn_deadline;

    tokio::time::pause();
    let registry = Arc::new(ApprovalRegistry::new(Duration::from_secs(2)));
    let approvals = TurnApprovals::new(registry.clone(), "alice");
    let work = async {
        let (_, pending) = approvals.request("tool", "title", "read").unwrap();
        let id = pending.id.clone();
        let (decision, ()) = tokio::join!(pending.wait(), async {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert!(registry.decide("alice", &id, ApprovalDecision::AllowOnce));
        });
        decision.unwrap()
    };

    assert_eq!(
        run_with_turn_deadline(work, Duration::from_secs(1), Some(&approvals))
            .await
            .unwrap(),
        ApprovalDecision::AllowOnce
    );
    assert!(
        (Duration::from_millis(1500)..=Duration::from_millis(1501))
            .contains(&approvals.waiting_total())
    );
}

#[test]
fn approval_timeout_from_settings() {
    let config: kotoyose_domain::ConfigV2 =
        serde_yaml_ng::from_str("version: 2\nsettings:\n  approval_timeout_seconds: 42\n").unwrap();
    assert_eq!(config.approval_timeout_seconds().unwrap(), Some(42));
    assert_eq!(
        kotoyose_domain::ConfigV2::default()
            .approval_timeout_seconds()
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn turn_deadline_resumes_after_approval_expires() {
    use kotoyose_runtime::drivers::run_with_turn_deadline;

    tokio::time::pause();
    let approval_timeout = Duration::from_secs(2);
    let approvals = TurnApprovals::new(Arc::new(ApprovalRegistry::new(approval_timeout)), "alice");
    let (_, pending) = approvals.request("tool", "title", "read").unwrap();
    let start = tokio::time::Instant::now();
    let turn_timeout = Duration::from_secs(1);
    let result = run_with_turn_deadline(
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!(pending.wait().await.unwrap(), ApprovalDecision::RejectOnce);
            std::future::pending::<()>().await;
        },
        turn_timeout,
        Some(&approvals),
    )
    .await;
    assert!(matches!(
        result,
        Err(RuntimeError::ExecutionLimit { limit_seconds: 1 })
    ));
    let expected = approval_timeout + turn_timeout;
    assert!((expected..=expected + Duration::from_millis(3)).contains(&start.elapsed()));
}

#[tokio::test]
async fn cancelled_wait_preserves_elapsed_time() {
    tokio::time::pause();
    let registry = Arc::new(ApprovalRegistry::new(Duration::from_secs(2)));
    let approvals = TurnApprovals::new(registry.clone(), "alice");
    let (_, pending) = approvals.request("tool", "title", "read").unwrap();
    let id = pending.id.clone();
    let elapsed = Duration::from_millis(500);
    {
        let mut wait = std::pin::pin!(pending.wait());
        assert!(futures_util::poll!(&mut wait).is_pending());
        tokio::time::advance(elapsed).await;
        assert_eq!(approvals.waiting_total(), elapsed);
    }
    assert!(!registry.decide("alice", &id, ApprovalDecision::AllowOnce));
    tokio::time::advance(elapsed).await;
    assert_eq!(approvals.waiting_total(), elapsed);
}

#[tokio::test]
async fn overlapping_approval_waits_count_once_and_exclude_gaps() {
    tokio::time::pause();
    let registry = Arc::new(ApprovalRegistry::new(Duration::from_secs(5)));
    let approvals = TurnApprovals::new(registry.clone(), "alice");
    let (_, a) = approvals.request("a", "title", "read").unwrap();
    let a_id = a.id.clone();
    let mut a = std::pin::pin!(a.wait());
    let half_second = Duration::from_millis(500);

    assert!(futures_util::poll!(&mut a).is_pending());
    tokio::time::advance(half_second).await;
    let (_, b) = approvals.request("b", "title", "read").unwrap();
    let b_id = b.id.clone();
    let mut b = std::pin::pin!(b.wait());
    assert!(futures_util::poll!(&mut b).is_pending());
    tokio::time::advance(half_second).await;
    assert!(registry.decide("alice", &a_id, ApprovalDecision::AllowOnce));
    assert_eq!(a.await.unwrap(), ApprovalDecision::AllowOnce);
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(registry.decide("alice", &b_id, ApprovalDecision::AllowOnce));
    assert_eq!(b.await.unwrap(), ApprovalDecision::AllowOnce);
    assert_eq!(approvals.waiting_total(), Duration::from_secs(2));

    let (_, c) = approvals.request("c", "title", "read").unwrap();
    let c_id = c.id.clone();
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(approvals.waiting_total(), Duration::from_secs(2));
    let mut c = std::pin::pin!(c.wait());
    assert!(futures_util::poll!(&mut c).is_pending());
    tokio::time::advance(half_second).await;
    assert!(registry.decide("alice", &c_id, ApprovalDecision::AllowOnce));
    assert_eq!(c.await.unwrap(), ApprovalDecision::AllowOnce);
    assert_eq!(approvals.waiting_total(), Duration::from_millis(2500));
}
