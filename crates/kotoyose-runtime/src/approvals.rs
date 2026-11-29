use crate::RuntimeError;
use kotoyose_domain::{ApprovalDecision, TurnEvent};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::oneshot;

type Pending = HashMap<String, HashMap<String, oneshot::Sender<ApprovalDecision>>>;
/// principal ごとに承認を分離する。HTTP 層は decide だけを呼ぶ。
pub struct ApprovalRegistry {
    pending: Mutex<Pending>,
    timeout: Duration,
}
impl Default for ApprovalRegistry {
    fn default() -> Self {
        Self::new(Duration::from_secs(120))
    }
}
impl ApprovalRegistry {
    /// 待機時間を設定する。principal あたり最大 64 件。
    pub fn new(timeout: Duration) -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            timeout,
        }
    }
    /// 所有 principal と一致する未回答の要求に一度だけ回答する。
    pub fn decide(&self, principal: &str, request_id: &str, decision: ApprovalDecision) -> bool {
        let mut map = self.pending.lock().expect("approval mutex");
        let sender = map.get_mut(principal).and_then(|p| p.remove(request_id));
        if map.get(principal).is_some_and(HashMap::is_empty) {
            map.remove(principal);
        }
        sender.is_some_and(|s| s.send(decision).is_ok())
    }
    fn register(self: &Arc<Self>, principal: &str) -> Result<PendingApproval, RuntimeError> {
        let mut map = self.pending.lock().expect("approval mutex");
        let requests = map.entry(principal.into()).or_default();
        if requests.len() >= 64 {
            return Err(RuntimeError::CapacityExhausted);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        requests.insert(id.clone(), tx);
        Ok(PendingApproval {
            registry: self.clone(),
            principal: principal.into(),
            id,
            rx: Some(rx),
        })
    }
}
/// 登録済みの承認要求。破棄すると未回答の登録も解除する。
pub struct PendingApproval {
    registry: Arc<ApprovalRegistry>,
    principal: String,
    pub id: String,
    rx: Option<oneshot::Receiver<ApprovalDecision>>,
}
impl PendingApproval {
    /// 回答を待つ。期限切れは当該要求だけを RejectOnce とし、登録を解除する。
    pub async fn wait(mut self) -> Result<ApprovalDecision, RuntimeError> {
        match tokio::time::timeout(self.registry.timeout, self.rx.take().expect("receiver")).await {
            Ok(result) => result.map_err(|_| RuntimeError::Cancelled),
            Err(_) => Ok(ApprovalDecision::RejectOnce),
        }
    }
}
impl Drop for PendingApproval {
    fn drop(&mut self) {
        self.registry
            .decide(&self.principal, &self.id, ApprovalDecision::RejectOnce);
    }
}
/// turn に束縛された principal。クライアントへ通知する前に登録することで回答競合を防ぐ。
pub struct TurnApprovals {
    registry: Arc<ApprovalRegistry>,
    principal: String,
}
impl TurnApprovals {
    /// 認証済み principal を束縛する。
    pub fn new(registry: Arc<ApprovalRegistry>, principal: impl Into<String>) -> Self {
        Self {
            registry,
            principal: principal.into(),
        }
    }
    /// HTTP 配信前に要求を登録し、配信イベントと待機ハンドルを返す。
    pub fn request(
        &self,
        tool_call_id: &str,
        title: &str,
        kind: &str,
    ) -> Result<(TurnEvent, PendingApproval), RuntimeError> {
        let pending = self.registry.register(&self.principal)?;
        Ok((
            TurnEvent::PermissionRequest {
                request_id: pending.id.clone(),
                tool_call_id: tool_call_id.into(),
                title: title.into(),
                tool_kind: kind.into(),
            },
            pending,
        ))
    }
}
