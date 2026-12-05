//! 子 agent の記録。上限の判定、会話の持ち主、終了後の保持を扱う。
use super::{ToolError, grants::Scope};
use crate::turns::{LiveTurn, TurnRegistry, TurnUsage};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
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

/// 主体ごとの上限。値はここだけに置く。
struct Limits {
    running: usize,
    per_hour: Option<usize>,
    /// 同期呼び出しも同時実行数に数えるか。API キーは非同期だけを数える。
    counts_sync: bool,
}

const GRANT_LIMITS: Limits = Limits {
    running: 4,
    per_hour: Some(32),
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
            Self::Grant(_) => &GRANT_LIMITS,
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

/// 子の終了結果。
pub(super) struct Ended {
    pub status: TaskStatus,
    pub text: String,
    pub error: Option<String>,
    pub usage: Option<TurnUsage>,
    pub worktree: Option<Value>,
    at: Instant,
}

/// 実行中または保持期間内の子。
pub(super) struct Task {
    pub id: String,
    pub scope: Scope,
    pub mode: Mode,
    pub conversation_key: String,
    started: Instant,
    turn: OnceLock<Arc<LiveTurn>>,
    turns: Arc<TurnRegistry>,
    cancel_requested: AtomicBool,
    ended: Mutex<Option<Ended>>,
    done: watch::Sender<bool>,
}

impl Task {
    fn new(scope: Scope, mode: Mode, conversation_key: String, turns: Arc<TurnRegistry>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            scope,
            mode,
            conversation_key,
            started: Instant::now(),
            turn: OnceLock::new(),
            turns,
            cancel_requested: AtomicBool::new(false),
            ended: Mutex::new(None),
            done: watch::channel(false).0,
        }
    }

    /// 起動した turn を結び付ける。起動前に取り消されていたら、ここで取り消す。
    pub(super) fn bind(&self, turn: Arc<LiveTurn>) {
        let _ = self.turn.set(turn);
        if self.cancel_requested.load(Ordering::SeqCst) {
            self.cancel_turn();
        }
    }

    pub(super) fn cancel(&self) {
        self.cancel_requested.store(true, Ordering::SeqCst);
        self.cancel_turn();
    }

    fn cancel_turn(&self) {
        if let Some(turn) = self.turn.get() {
            self.turns.cancel(&turn.turn_id);
        }
    }

    pub(super) fn cancel_requested(&self) -> bool {
        self.cancel_requested.load(Ordering::SeqCst)
    }

    pub(super) fn is_running(&self) -> bool {
        self.ended.lock().unwrap().is_none()
    }

    /// 終了結果を記録して待っている呼び出しを起こす。取り消し要求後の失敗は取り消しとして扱う。
    pub(super) fn finish(&self, outcome: crate::turns::TurnOutcome, worktree: Option<Value>) {
        let status = match outcome.status {
            crate::turns::Status::Completed => TaskStatus::Completed,
            _ if self.cancel_requested() => TaskStatus::Cancelled,
            _ => TaskStatus::Failed,
        };
        *self.ended.lock().unwrap() = Some(Ended {
            status,
            text: outcome.text,
            error: outcome.error,
            usage: outcome.usage,
            worktree,
            at: Instant::now(),
        });
        self.done.send_replace(true);
    }

    /// 終了するまで待つ。終了済みなら直ちに返る。
    pub(super) async fn wait(&self) {
        let mut done = self.done.subscribe();
        let _ = done.wait_for(|ended| *ended).await;
    }

    pub(super) fn with_ended<T>(&self, read: impl FnOnce(&Ended) -> T) -> Option<T> {
        self.ended.lock().unwrap().as_ref().map(read)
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
        if let Some(error) = &ended.error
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
        let task = Arc::new(Task::new(scope, mode, conversation_key, turns));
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

    pub(super) fn running_in(&self, scope: &Scope) -> Vec<Arc<Task>> {
        self.tasks
            .values()
            .filter(|task| &task.scope == scope && task.is_running())
            .cloned()
            .collect()
    }

    pub(super) fn running(&self) -> usize {
        self.tasks.values().filter(|task| task.is_running()).count()
    }

    pub(super) fn conversation_owner(&self, key: &str) -> Option<&Scope> {
        self.conversations.get(key)
    }

    pub(super) fn register_conversation(&mut self, key: String, scope: Scope) {
        self.conversations.insert(key, scope);
    }

    pub(super) fn forget_scope(&mut self, scope: &Scope) {
        self.conversations.retain(|_, owner| owner != scope);
    }

    fn prune(&mut self) {
        self.tasks.retain(|_, task| {
            task.with_ended(|ended| ended.at.elapsed() < RETENTION)
                .unwrap_or(true)
        });
    }
}
