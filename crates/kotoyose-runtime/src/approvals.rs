use crate::RuntimeError;
use kotoyose_domain::{ApprovalDecision, TurnEvent, approval::ToolClass};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Notify, oneshot},
    time::Instant,
};

type Pending = HashMap<String, HashMap<String, oneshot::Sender<ApprovalDecision>>>;
#[derive(Default)]
struct WaitClock {
    timing: Mutex<WaitTiming>,
    resumed: Notify,
}

#[derive(Default)]
struct WaitTiming {
    total: Duration,
    started: Option<Instant>,
    active: usize,
}

struct WaitGuard<'a>(&'a WaitClock);

impl WaitClock {
    fn enter(&self) -> WaitGuard<'_> {
        let mut timing = self.timing.lock().expect("approval wait clock");
        if timing.active == 0 {
            timing.started = Some(Instant::now());
        }
        timing.active += 1;
        WaitGuard(self)
    }
}

impl Drop for WaitGuard<'_> {
    fn drop(&mut self) {
        let mut timing = self.0.timing.lock().expect("approval wait clock");
        timing.active -= 1;
        if timing.active == 0 {
            let started = timing.started.take().expect("active approval wait");
            timing.total += started.elapsed();
            self.0.resumed.notify_one();
        }
    }
}

/// principal ごとに未回答の承認を管理する。
pub struct ApprovalRegistry {
    pending: Mutex<Pending>,
    /// セッション許可を受け付けない要求の id。旧 alias の turn が登録する。
    one_shot_only: Mutex<HashSet<String>>,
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
            one_shot_only: Mutex::new(HashSet::new()),
            timeout,
        }
    }
    /// 個別の指定がないターンの承認待機上限を返す。
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// 指定した principal の要求がまだ回答可能かを返す。
    pub fn is_pending(&self, principal: &str, request_id: &str) -> bool {
        self.pending
            .lock()
            .expect("approval mutex")
            .get(principal)
            .is_some_and(|requests| requests.contains_key(request_id))
    }

    /// 要求がセッション許可を受け付けるかを返す。旧 alias の turn の要求は 1 回限りだけ。
    pub fn allows_session_grant(&self, request_id: &str) -> bool {
        !self
            .one_shot_only
            .lock()
            .expect("approval one-shot set")
            .contains(request_id)
    }

    /// 所有 principal と一致する未回答の要求に一度だけ回答する。
    pub fn decide(&self, principal: &str, request_id: &str, decision: ApprovalDecision) -> bool {
        let mut map = self.pending.lock().expect("approval mutex");
        let sender = map.get_mut(principal).and_then(|p| p.remove(request_id));
        if sender.is_some() {
            self.one_shot_only
                .lock()
                .expect("approval one-shot set")
                .remove(request_id);
        }
        if map.get(principal).is_some_and(HashMap::is_empty) {
            map.remove(principal);
        }
        sender.is_some_and(|s| s.send(decision).is_ok())
    }
    fn register(
        self: &Arc<Self>,
        principal: &str,
        clock: Arc<WaitClock>,
        timeout: Duration,
        session_grants: bool,
    ) -> Result<PendingApproval, RuntimeError> {
        let mut map = self.pending.lock().expect("approval mutex");
        let requests = map.entry(principal.into()).or_default();
        if requests.len() >= 64 {
            return Err(RuntimeError::CapacityExhausted);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        requests.insert(id.clone(), tx);
        if !session_grants {
            self.one_shot_only
                .lock()
                .expect("approval one-shot set")
                .insert(id.clone());
        }
        Ok(PendingApproval {
            registry: self.clone(),
            clock,
            timeout,
            principal: principal.into(),
            id,
            rx: Some(rx),
        })
    }
}
/// 登録済みの承認要求。破棄すると未回答の登録も解除する。
pub struct PendingApproval {
    timeout: Duration,
    clock: Arc<WaitClock>,
    registry: Arc<ApprovalRegistry>,
    principal: String,
    pub id: String,
    rx: Option<oneshot::Receiver<ApprovalDecision>>,
}
impl PendingApproval {
    /// 回答を待つ。期限切れは当該要求だけを RejectOnce とし、登録を解除する。
    pub async fn wait(mut self) -> Result<ApprovalDecision, RuntimeError> {
        let _waiting = self.clock.enter();
        match tokio::time::timeout(self.timeout, self.rx.take().expect("receiver")).await {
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
    timeout: Duration,
    clock: Arc<WaitClock>,
    registry: Arc<ApprovalRegistry>,
    principal: String,
    grants: Arc<Mutex<BTreeSet<ToolClass>>>,
    session_grants: bool,
}
impl TurnApprovals {
    /// 認証済み principal を束縛する。
    pub fn new(registry: Arc<ApprovalRegistry>, principal: impl Into<String>) -> Self {
        let timeout = registry.timeout();
        Self::with_timeout(registry, principal, timeout)
    }

    /// 共有レジストリに principal を束縛し、このターンの各承認に指定の待機上限を適用する。
    pub fn with_timeout(
        registry: Arc<ApprovalRegistry>,
        principal: impl Into<String>,
        timeout: Duration,
    ) -> Self {
        Self {
            registry,
            principal: principal.into(),
            clock: Arc::default(),
            timeout,
            grants: Arc::default(),
            session_grants: true,
        }
    }

    /// この turn の要求でセッション許可を受け付けない。旧 alias は 1 回限りの承認だけにする。
    pub fn without_session_grants(mut self) -> Self {
        self.session_grants = false;
        self
    }

    /// 許可済みの分類を引き継ぐ。
    pub fn with_grants(self, grants: BTreeSet<ToolClass>) -> Self {
        *self.grants.lock().expect("approval grants") = grants;
        self
    }

    /// この分類をターンの残りの間許可済みかを返す。
    pub fn granted(&self, class: ToolClass) -> bool {
        self.grants
            .lock()
            .expect("approval grants")
            .contains(&class)
    }

    /// この分類をターンの残りの間許可する。
    pub fn grant(&self, class: ToolClass) {
        self.grants.lock().expect("approval grants").insert(class);
    }

    /// 許可済みの分類を返す。
    pub fn granted_classes(&self) -> BTreeSet<ToolClass> {
        self.grants.lock().expect("approval grants").clone()
    }

    /// 進行中の待機を含め、承認待機に費やした時間を返す。重複する待機は一度だけ数える。
    /// 計測は `wait()` が最初にポーリングされた時点で始まる。
    pub fn waiting_total(&self) -> Duration {
        self.wait_timing().0
    }

    pub(crate) fn wait_timing(&self) -> (Duration, Option<Instant>) {
        let timing = self.clock.timing.lock().expect("approval wait clock");
        (
            timing.total
                + timing
                    .started
                    .map_or(Duration::ZERO, |start| start.elapsed()),
            timing.started,
        )
    }

    pub(crate) async fn resumed(&self) {
        self.clock.resumed.notified().await;
    }

    /// HTTP 配信前に要求を登録し、配信イベントと待機ハンドルを返す。
    pub fn request(
        &self,
        tool_call_id: &str,
        title: &str,
        kind: &str,
    ) -> Result<(TurnEvent, PendingApproval), RuntimeError> {
        let pending = self.registry.register(
            &self.principal,
            self.clock.clone(),
            self.timeout,
            self.session_grants,
        )?;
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
