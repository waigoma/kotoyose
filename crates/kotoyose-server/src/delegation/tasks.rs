//! 子 agent の記録。上限の判定、会話の持ち主、終了後の保持を扱う。
use super::{ToolError, grants::Scope};
use crate::turns::{LiveTurn, TurnRegistry, TurnUsage};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::watch;

/// 終了した子の結果を残す時間。
pub(super) const RETENTION: Duration = Duration::from_secs(3600);
const HOUR: Duration = Duration::from_secs(3600);

/// 呼び出しが結果を待つか (同期) 、task id を返して離れるか (非同期)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Sync,
    Async,
}

impl Mode {
    /// メタデータと進捗で使う実行方式の名前。
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Sync => "sync",
            Self::Async => "async",
        }
    }
}

/// 主体ごとの上限。値はここだけに置く。
struct Limits {
    running: usize,
    per_hour: Option<usize>,
    /// 同期呼び出しも同時実行数に数えるか。API キーは非同期だけを数える。
    counts_sync: bool,
}

const CONVERSATION_LIMITS: Limits = Limits {
    running: 4,
    per_hour: Some(60),
    counts_sync: true,
};
const KEY_LIMITS: Limits = Limits {
    running: 4,
    per_hour: None,
    counts_sync: false,
};

impl Scope {
    fn limits(&self) -> &'static Limits {
        match self {
            Self::Conversation { .. } => &CONVERSATION_LIMITS,
            Self::Key(_) => &KEY_LIMITS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    /// ツールと通知に共通する状態名。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// 子を取り消した理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelReason {
    Owner,
    Tool,
    Timeout { limit_seconds: u64 },
    HostRestart,
    HostUpdate,
    ConversationDeleted,
    ParentTurnEnded,
    Abandoned,
}

impl CancelReason {
    /// ツールの結果に表示する理由。
    pub fn text(&self) -> String {
        match self {
            Self::Owner => "Cancelled by the owner.".into(),
            Self::Tool => "Cancelled by cancel_agent.".into(),
            Self::Timeout { limit_seconds } => {
                let duration = if limit_seconds.is_multiple_of(60) {
                    let minutes = limit_seconds / 60;
                    let unit = if minutes == 1 { "minute" } else { "minutes" };
                    format!("{minutes} {unit}")
                } else {
                    let unit = if *limit_seconds == 1 {
                        "second"
                    } else {
                        "seconds"
                    };
                    format!("{limit_seconds} {unit}")
                };
                format!("Stopped because it ran longer than {duration}.")
            }
            Self::HostUpdate => "Cancelled because the Host is installing an update.".into(),
            Self::HostRestart => "Cancelled because the Host restarted.".into(),
            Self::ConversationDeleted => {
                "Cancelled because the parent conversation was deleted.".into()
            }
            Self::ParentTurnEnded => "Cancelled because the parent turn ended.".into(),
            Self::Abandoned => "Cancelled because the caller stopped waiting.".into(),
        }
    }
}

/// 子の終了結果。
pub(super) struct Ended {
    pub status: TaskStatus,
    pub text: String,
    pub error: Option<String>,
    pub reason: Option<CancelReason>,
    pub usage: Option<TurnUsage>,
    pub worktree: Option<Value>,
    at: Instant,
    ended_at: chrono::DateTime<chrono::Utc>,
}

/// 実行中または保持期間内の子。
pub(super) struct Task {
    pub id: String,
    pub scope: Scope,
    pub mode: Mode,
    pub grant: Option<String>,
    pub conversation_key: String,
    started: Instant,
    started_at: chrono::DateTime<chrono::Utc>,
    pub(super) presentation:
        OnceLock<(String, Option<kotoyose_domain::delegation::ComposeRequest>)>,
    pub(super) display: Mutex<Display>,
    pub(super) delivered: std::sync::atomic::AtomicBool,
    turn: OnceLock<Arc<LiveTurn>>,
    turns: Arc<TurnRegistry>,
    cancellation: Mutex<Cancellation>,
    ended: Mutex<Option<Ended>>,
    done: watch::Sender<bool>,
}

/// 子が現在使っている道具と、回答を待っている承認。
#[derive(Default)]
pub(super) struct Display {
    pub tool: Option<Value>,
    pub approvals: Vec<super::mirror::MirroredApproval>,
}

#[derive(Default)]
enum Cancellation {
    #[default]
    None,
    Reason(CancelReason),
}

impl Task {
    fn new(
        scope: Scope,
        mode: Mode,
        conversation_key: String,
        turns: Arc<TurnRegistry>,
        grant: Option<String>,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            scope,
            mode,
            grant,
            conversation_key,
            started: Instant::now(),
            started_at: chrono::Utc::now(),
            presentation: OnceLock::new(),
            display: Mutex::default(),
            delivered: Default::default(),
            turn: OnceLock::new(),
            turns,
            cancellation: Mutex::new(Cancellation::None),
            ended: Mutex::new(None),
            done: watch::channel(false).0,
        }
    }

    /// 現在の親ターンを検索する。
    pub(super) fn live_parent(&self, owner: &str, key: &str) -> Option<Arc<LiveTurn>> {
        self.turns.live_parent(owner, key)
    }

    /// 起動した turn を結び付ける。起動前に取り消されていたら、ここで取り消す。
    pub(super) fn bind(&self, turn: Arc<LiveTurn>) {
        let _ = self.turn.set(turn);
        if self.cancel_requested() {
            self.cancel_turn();
        }
    }

    /// 待機していた呼び出しが破棄されたときに子を止める。
    pub(super) fn abandon(&self) {
        self.cancel_for(CancelReason::Abandoned);
    }

    /// 理由を保持して子を止める。
    pub(super) fn cancel_for(&self, reason: CancelReason) -> bool {
        self.request_cancel(Cancellation::Reason(reason))
    }

    fn request_cancel(&self, request: Cancellation) -> bool {
        {
            let mut cancellation = self.cancellation.lock().unwrap();
            if matches!(*cancellation, Cancellation::None) {
                *cancellation = request;
            }
        }
        self.cancel_turn()
    }

    fn cancel_turn(&self) -> bool {
        self.turn
            .get()
            .is_some_and(|turn| self.turns.cancel(&turn.turn_id))
    }

    pub(super) fn cancel_requested(&self) -> bool {
        !matches!(*self.cancellation.lock().unwrap(), Cancellation::None)
    }

    /// 回答待ちの承認を持っているか。持たない子は承認の監視を回さない。
    pub(super) fn has_approvals(&self) -> bool {
        !self.display.lock().unwrap().approvals.is_empty()
    }

    pub(super) fn is_running(&self) -> bool {
        self.ended.lock().unwrap().is_none()
    }

    /// 取り消し要求後の失敗は取り消しとして扱う。永続化と応答には同じ終了結果を使う。
    pub(super) fn end_result(
        &self,
        outcome: crate::turns::TurnOutcome,
        worktree: Option<Value>,
    ) -> Ended {
        let cancellation = self.cancellation.lock().unwrap();
        let reason = match (&*cancellation, outcome.status) {
            (_, crate::turns::Status::Completed) => None,
            (Cancellation::Reason(reason), _) => Some(reason.clone()),
            (Cancellation::None, _)
                if self
                    .turn
                    .get()
                    .is_some_and(|turn| turn.cancelled_for_update()) =>
            {
                Some(CancelReason::HostUpdate)
            }
            (Cancellation::None, _) if self.mode == Mode::Async => outcome
                .execution_limit_seconds
                .map(|limit_seconds| CancelReason::Timeout { limit_seconds }),
            (Cancellation::None, _) => None,
        };
        let status = match outcome.status {
            crate::turns::Status::Completed => TaskStatus::Completed,
            _ if reason.is_some() => TaskStatus::Cancelled,
            _ => TaskStatus::Failed,
        };
        Ended {
            status,
            text: outcome.text,
            error: outcome.error,
            reason,
            usage: outcome.usage,
            worktree,
            at: Instant::now(),
            ended_at: chrono::Utc::now(),
        }
    }

    /// 保存を試みたあとに終了結果を公開し、待機中の呼び出しを起こす。
    pub(super) fn publish_end(&self, ended: Ended) {
        *self.ended.lock().unwrap() = Some(ended);
        self.done.send_replace(true);
    }

    #[cfg(test)]
    pub(super) fn finish(&self, outcome: crate::turns::TurnOutcome, worktree: Option<Value>) {
        self.publish_end(self.end_result(outcome, worktree));
    }

    /// 終了するまで待つ。終了済みなら直ちに返る。
    pub(super) async fn wait(&self) {
        let mut done = self.done.subscribe();
        let _ = done.wait_for(|ended| *ended).await;
    }

    pub(super) fn with_ended<T>(&self, read: impl FnOnce(&Ended) -> T) -> Option<T> {
        self.ended.lock().unwrap().as_ref().map(read)
    }

    /// Console に表示する子の状態。道具の入力と出力は含めない。
    pub(super) fn agent_row(
        &self,
        registry: &kotoyose_runtime::ApprovalRegistry,
        owner: &str,
    ) -> Value {
        let (status, error, ended_at) = self
            .with_ended(|ended| {
                (
                    ended.status,
                    (ended.status != TaskStatus::Completed)
                        .then(|| {
                            ended
                                .reason
                                .as_ref()
                                .map(CancelReason::text)
                                .or_else(|| ended.error.clone())
                        })
                        .flatten(),
                    Some(ended.ended_at),
                )
            })
            .unwrap_or((TaskStatus::Running, None, None));
        let display = self.display.lock().unwrap();
        let approvals: Vec<_> = display
            .approvals
            .iter()
            .filter_map(|approval| approval.row(registry, owner))
            .collect();
        json!({
            "task_id": self.id, "conversation_id": self.conversation_key,
            "label": self.presentation.get().map(|(label, _)| label),
            "compose": self.presentation.get().and_then(|(_, compose)| compose.as_ref()),
            "status": status, "error": error,
            "started_at": self.started_at, "ended_at": ended_at,
            "tool": if ended_at.is_none() { display.tool.as_ref() } else { None },
            "approvals": approvals, "delivered": self.delivered.load(std::sync::atomic::Ordering::Relaxed),
        })
    }

    /// `agent_status` が返す JSON。
    pub(super) fn snapshot(&self) -> Value {
        let ended = self.ended.lock().unwrap();
        let Some(ended) = ended.as_ref() else {
            return json!({
                "task_id": self.id,
                "status": TaskStatus::Running,
                "conversation_id": self.conversation_key,
            });
        };
        let mut value = json!({
            "task_id": self.id,
            "status": ended.status,
            "conversation_id": self.conversation_key,
        });
        if ended.status == TaskStatus::Completed {
            value["text"] = json!(ended.text);
        }
        if let Some(error) = ended
            .reason
            .as_ref()
            .map(CancelReason::text)
            .or_else(|| ended.error.clone())
            && ended.status != TaskStatus::Completed
        {
            value["error"] = json!(error);
        }
        if let Some(usage) = &ended.usage {
            value["usage"] = json!(usage);
        }
        if let Some(worktree) = &ended.worktree {
            value["worktree"] = worktree.clone();
        }
        value
    }
}

/// 子と会話の台帳。ロックの保持中に await しない。
#[derive(Default)]
pub(super) struct Book {
    tasks: HashMap<String, Arc<Task>>,
    conversations: HashMap<String, Scope>,
}

impl Book {
    /// 上限を確かめて登録する。判定と登録は同じロックの中で行い、同時の起動で上限を超えない。
    pub(super) fn admit(
        &mut self,
        scope: Scope,
        mode: Mode,
        conversation_key: String,
        turns: Arc<TurnRegistry>,
        grant: Option<String>,
    ) -> Result<Arc<Task>, ToolError> {
        self.prune();
        let limits = scope.limits();
        let own = || self.tasks.values().filter(|task| task.scope == scope);
        let counted = |task: &&Arc<Task>| {
            task.is_running() && (limits.counts_sync || task.mode == Mode::Async)
        };
        if (limits.counts_sync || mode == Mode::Async)
            && own().filter(counted).count() >= limits.running
        {
            return Err(ToolError(format!(
                "Too many agents are running at once (limit {}).",
                limits.running
            )));
        }
        if let Some(per_hour) = limits.per_hour
            && own().filter(|task| task.started.elapsed() < HOUR).count() >= per_hour
        {
            return Err(ToolError(format!(
                "Too many agents were started in the last hour (limit {per_hour})."
            )));
        }
        let task = Arc::new(Task::new(scope, mode, conversation_key, turns, grant));
        self.tasks.insert(task.id.clone(), task.clone());
        Ok(task)
    }

    pub(super) fn remove(&mut self, id: &str) {
        self.tasks.remove(id);
    }

    /// 同じ主体の子だけを返す。他の主体の task id は存在しないものとして扱う。
    pub(super) fn find(&mut self, scope: &Scope, id: &str) -> Option<Arc<Task>> {
        self.prune();
        self.tasks
            .get(id)
            .filter(|task| &task.scope == scope)
            .cloned()
    }

    pub(super) fn for_turn(&self, turn_id: &str) -> Option<Arc<Task>> {
        self.tasks
            .values()
            .find(|task| task.turn.get().is_some_and(|turn| turn.turn_id == turn_id))
            .cloned()
    }

    pub(super) fn running_sync_for_grant(&self, token: &str) -> Vec<Arc<Task>> {
        self.tasks
            .values()
            .filter(|task| {
                task.mode == Mode::Sync && task.grant.as_deref() == Some(token) && task.is_running()
            })
            .cloned()
            .collect()
    }

    pub(super) fn running(&self) -> usize {
        self.tasks.values().filter(|task| task.is_running()).count()
    }

    pub(super) fn conversation_owner(&mut self, key: &str) -> Option<&Scope> {
        self.prune();
        self.conversations.get(key)
    }

    pub(super) fn register_conversation(&mut self, key: String, scope: Scope) {
        self.conversations.insert(key, scope);
    }

    /// 会話に属する子だけを列挙する。同名の API キーは含めない。
    pub(super) fn owned_tasks(&mut self, owner: &str) -> Vec<Arc<Task>> {
        self.prune();
        self.tasks
            .values()
            .filter(|task| {
                matches!(&task.scope,
            Scope::Conversation { owner: name, .. } if name == owner)
            })
            .cloned()
            .collect()
    }

    /// 更新対象の子が台帳に残っていれば配送済みとする。
    pub(super) fn mark_delivered(&self, ids: &[String]) {
        for id in ids {
            if let Some(task) = self.tasks.get(id) {
                task.delivered
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }

    pub(super) fn tasks_in(&mut self, scope: &Scope) -> Vec<Arc<Task>> {
        self.prune();
        self.tasks
            .values()
            .filter(|task| &task.scope == scope)
            .cloned()
            .collect()
    }

    pub(super) fn has_running_in(&self, scope: &Scope) -> bool {
        self.tasks
            .values()
            .any(|task| &task.scope == scope && task.is_running())
    }

    pub(super) fn forget_conversations(&mut self, scope: &Scope) {
        self.conversations.retain(|_, owner| owner != scope);
    }

    fn prune(&mut self) {
        self.tasks.retain(|_, task| {
            task.with_ended(|ended| ended.at.elapsed() < RETENTION)
                .unwrap_or(true)
        });
        let referenced: std::collections::HashSet<_> = self
            .tasks
            .values()
            .map(|task| task.conversation_key.as_str())
            .collect();
        self.conversations
            .retain(|key, _| referenced.contains(key.as_str()));
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::turns::{Status, TurnOutcome};

    pub(in crate::delegation) fn outcome(status: Status) -> TurnOutcome {
        TurnOutcome {
            status,
            text: String::new(),
            error: None,
            execution_limit_seconds: None,
            usage: None,
        }
    }

    #[test]
    fn conversation_scope_allows_60_starts_per_hour() {
        let mut book = Book::default();
        let scope = Scope::Conversation {
            owner: "admin".into(),
            key: "parent".into(),
        };
        let turns = Arc::new(TurnRegistry::default());
        for _ in 0..60 {
            let task = book
                .admit(
                    scope.clone(),
                    Mode::Async,
                    "child".into(),
                    turns.clone(),
                    None,
                )
                .unwrap();
            task.finish(outcome(Status::Completed), None);
        }
        assert_eq!(
            book.admit(scope, Mode::Async, "child".into(), turns, None)
                .err()
                .unwrap()
                .0,
            "Too many agents were started in the last hour (limit 60)."
        );
    }

    #[test]
    fn a_legacy_child_timeout_remains_failed() {
        let task = Task::new(
            Scope::Key("client".into()),
            Mode::Async,
            "child".into(),
            Arc::new(TurnRegistry::default()),
            None,
        );
        let outcome = TurnOutcome::from_events([kotoyose_domain::TurnEvent::Error {
            code: "timeout".into(),
            message: "turn timed out".into(),
            retryable: true,
        }]);
        task.finish(outcome, None);
        assert_eq!(task.snapshot()["status"], "failed");
        assert_eq!(task.snapshot()["error"], "turn timed out");
    }

    #[tokio::test]
    async fn a_child_cancelled_by_the_host_update_keeps_the_distinct_reason() {
        let turns = Arc::new(TurnRegistry::default());
        let task = Task::new(
            Scope::Key("client".into()),
            Mode::Async,
            "child".into(),
            turns.clone(),
            None,
        );
        let meta = crate::turns::TurnMeta {
            owner: "client".into(),
            conversation_key: task.conversation_key.clone(),
            interaction_id: 1,
            model: "model".into(),
            request_id: "request".into(),
            context_breakdown: None,
            requested_pool: None,
            origin_child: true,
            turn_origin: None,
            wake_notices: None,
        };
        let lease = turns.reserve(&meta.owner, &meta.conversation_key).unwrap();
        let turn = turns.start_reserved(meta, lease, |mut cancel, _| {
            Box::pin(async_stream::stream! {
                let _ = cancel.wait_for(|cancelled| *cancelled).await;
                yield crate::turns::cancelled_event();
            })
        });
        task.bind(turn.clone());
        assert_eq!(turns.cancel_all_for_update(), 1);
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), turn.wait_end())
            .await
            .unwrap();
        task.finish(outcome, None);
        assert_eq!(task.snapshot()["status"], "cancelled");
        assert_eq!(task.snapshot()["error"], CancelReason::HostUpdate.text());
    }

    #[test]
    fn a_cancelled_snapshot_carries_the_reason() {
        let task = Task::new(
            Scope::Key("client".into()),
            Mode::Async,
            "child".into(),
            Arc::new(TurnRegistry::default()),
            None,
        );
        task.cancel_for(CancelReason::Tool);
        task.finish(outcome(Status::Failed), None);
        assert_eq!(task.snapshot()["status"], "cancelled");
        assert_eq!(task.snapshot()["error"], "Cancelled by cancel_agent.");
    }
}
