//! 委譲サービス。grant の発行と失効、子 turn の起動・待機・取り消し、作業フォルダの排他、
//! 進捗と承認の親への反映をまとめる。HTTP は知らず、`/v1/mcp` の入口から呼ばれる。
mod grants;
mod guidance;
mod worktrees;
pub(crate) use target::add_parent_place;
mod console;
mod locks;
mod mirror;
mod notices;
mod recover;
pub use recover::recover;
mod wake;
pub use wake::TurnSettings;
mod target;
mod tasks;

pub use grants::{Caller, GRANT_PREFIX, Grant, GrantSpec};
pub use notices::{Notice, TakenNotices, prepend_notices, render_notices};
pub use tasks::{CancelReason, TaskStatus};

pub(crate) use grants::GrantChannel;

use self::{
    grants::Scope,
    locks::{LockGuard, LockKey, Locks},
    mirror::Mirror,
    target::{Resolved, background_of, named_names, resolve},
    tasks::{Book, Mode, Task},
};
use crate::{
    error::AppError,
    routes::{
        chat_turn::{TurnOrigin, TurnStart, start_turn},
        folders::inside_roots,
    },
    state::AppState,
    turns::LiveTurn,
};
use axum::http::StatusCode;
use kotoyose_domain::{
    Placement, TagKind,
    delegation::{Target, agent_cards},
};
use kotoyose_protocol::ChatCompletionRequest;
use kotoyose_storage::{InteractionRecord, SessionRepository, StoragePool, sessions::meta};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::Duration,
};

/// `agent_status` が子の終了を待つ上限。
const STATUS_WAIT_MAX: Duration = Duration::from_secs(300);

/// `cancel_agent` が子の終了を待つ上限。
const CANCEL_WAIT: Duration = Duration::from_secs(10);

/// ツールの失敗。`isError: true` の結果に入れる一文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError(pub String);

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<AppError> for ToolError {
    fn from(error: AppError) -> Self {
        Self(match error.status {
            StatusCode::CONFLICT => "That conversation already has a running agent".into(),
            _ => error.detail,
        })
    }
}

/// 委譲先の既存の cwd を使うか、専用 worktree を作るか。
pub enum Workspace {
    Shared,
    Worktree,
}

/// `ask_agent` / `start_agent` の入力。
pub struct AgentCall {
    pub target: Target,
    pub task: String,
    pub conversation_id: Option<String>,
    pub cwd: Option<String>,
    pub effort: Option<String>,
    /// 呼び出し側が依頼したときだけ別の作業コピーを作る。
    pub workspace: Workspace,
}

/// 委譲サービス。`AppState` が 1 つ持つ。
pub struct Delegation {
    sessions: Arc<SessionRepository>,
    grants: Mutex<HashMap<String, Arc<Grant>>>,
    book: Mutex<Book>,
    locks: Arc<Locks>,
    notices: Mutex<notices::NoticeQueue>,
    // 配送済みの確認・子の登録と、削除時の配送抑止を直列化する。
    delivery_barrier: tokio::sync::Mutex<()>,
    wakes: Mutex<HashMap<(String, String), wake::WakeState>>,
}

impl Default for Delegation {
    fn default() -> Self {
        Self::new(Arc::new(SessionRepository::new(StoragePool::memory())))
    }
}

impl Delegation {
    pub(crate) fn new(sessions: Arc<SessionRepository>) -> Self {
        Self {
            sessions,
            grants: Mutex::default(),
            book: Mutex::default(),
            locks: Arc::default(),
            notices: Mutex::default(),
            delivery_barrier: tokio::sync::Mutex::default(),
            wakes: Mutex::default(),
        }
    }

    /// 会話予約の保持中に、通知を抑止してから子を取り消す。
    pub async fn forget_conversation(
        &self,
        state: &AppState,
        owner: &str,
        key: &str,
    ) -> kotoyose_storage::error::Result<()> {
        let _barrier = self.delivery_barrier.lock().await;
        state
            .sessions
            .suppress_children_of(owner, key, chrono::Utc::now())
            .await?;
        let conversation = (owner.into(), key.into());
        let scope = Scope::Conversation {
            owner: owner.into(),
            key: key.into(),
        };
        let mut book = self.book.lock().unwrap();
        self.notices.lock().unwrap().forget(conversation.clone());
        self.wakes.lock().unwrap().remove(&conversation);
        for task in book
            .tasks_in(&scope)
            .into_iter()
            .filter(|task| task.is_running())
        {
            task.cancel_for(CancelReason::ConversationDeleted);
        }
        book.forget_conversations(&scope);
        self.clear_forgotten_when_idle(&book, &scope);
        Ok(())
    }

    /// 子の登録と同じ台帳ロックの下で、再利用可能になった会話の削除フラグを外す。
    fn clear_forgotten_when_idle(&self, book: &Book, scope: &Scope) {
        if let Scope::Conversation { owner, key } = scope
            && !book.has_running_in(scope)
        {
            self.notices.lock().unwrap().clear_forgotten(owner, key);
        }
    }

    fn remove_unstarted(&self, task: &Task) {
        let mut book = self.book.lock().unwrap();
        book.remove(&task.id);
        self.clear_forgotten_when_idle(&book, &task.scope);
    }

    /// 親 turn から決まる値で grant を発行する。委譲された子 turn には発行せず `None`。
    pub fn issue(&self, spec: GrantSpec) -> Option<Arc<Grant>> {
        self.issue_via(spec, GrantChannel::Loopback)
    }

    pub(crate) fn issue_via(&self, spec: GrantSpec, channel: GrantChannel) -> Option<Arc<Grant>> {
        let grant = Grant::issue(spec, channel)?;
        self.grants
            .lock()
            .unwrap()
            .insert(grant.token.clone(), grant.clone());
        Some(grant)
    }

    /// grant を親の `LiveTurn` に結び付け、親が終わったら失効させる。
    pub fn attach(self: &Arc<Self>, grant: &Arc<Grant>, parent: Arc<LiveTurn>) {
        if !grant.bind(parent.clone()) {
            return;
        }
        let service = self.clone();
        let token = grant.token.clone();
        tokio::spawn(async move {
            parent.wait_end().await;
            service.revoke(&token);
        });
    }

    /// grant を失効させ、その grant の実行中の同期の子を取り消す。
    pub fn revoke(&self, token: &str) {
        let Some(grant) = self.grants.lock().unwrap().remove(token) else {
            return;
        };
        grant.revoke();
        let children = self.book.lock().unwrap().running_sync_for_grant(token);
        for task in children {
            task.cancel_for(CancelReason::ParentTurnEnded);
        }
    }

    /// 有効な grant を返す。失効後・未発行のトークンは `None`。
    pub fn caller_for_token(&self, token: &str) -> Option<Arc<Grant>> {
        self.grants
            .lock()
            .unwrap()
            .get(token)
            .filter(|grant| !grant.is_revoked())
            .cloned()
    }

    /// 実行中の子の数 (全主体)。
    pub fn running(&self) -> usize {
        self.book.lock().unwrap().running()
    }

    /// `list_agents`。呼び出し主体が今呼べる名前付きの対象と、親のチームの枠。
    pub async fn list(&self, state: &AppState, caller: &Caller) -> Result<Value, ToolError> {
        let tags = state.tags.all().await.map_err(|error| {
            tracing::error!(%error, "reading alias tags failed");
            ToolError("The agent list is unavailable right now".into())
        })?;
        let tags: BTreeMap<String, Vec<String>> =
            tags.get(&TagKind::Alias).cloned().unwrap_or_default();
        let config = state.config.read().await;
        let names = named_names(&config, caller);
        let mut value = json!({ "agents": agent_cards(&config, &names, &tags) });
        guidance::add(state, &config, caller, &mut value);
        Ok(value)
    }

    /// 同期で呼ぶ。子が終わるまで待ち、本文を返す。呼び出しが破棄されたら子も取り消す。
    pub async fn ask(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        caller: &Caller,
        call: AgentCall,
    ) -> Result<Value, ToolError> {
        let task = self.launch(state, caller, call, Mode::Sync).await?;
        let abandoned = CancelOnDrop(Some(task.clone()));
        task.wait().await;
        abandoned.disarm();
        task.with_ended(|ended| match ended.status {
            TaskStatus::Completed => {
                let mut value = json!({
                    "text": ended.text,
                    "conversation_id": task.conversation_key,
                });
                if let Some(usage) = &ended.usage {
                    value["usage"] = json!(usage);
                }
                if let Some(worktree) = &ended.worktree {
                    value["worktree"] = worktree.clone();
                }
                Ok(value)
            }
            _ if ended.worktree.is_some() => Ok(json!({
                "status": ended.status, "conversation_id": task.conversation_key,
                "worktree": ended.worktree, "error": ended.error,
            })),
            TaskStatus::Cancelled => Err(ToolError("The agent was cancelled".into())),
            TaskStatus::Running | TaskStatus::Failed => Err(ToolError(format!(
                "The agent failed: {}",
                ended.error.as_deref().unwrap_or("no reason was reported")
            ))),
        })
        .unwrap_or_else(|| Err(ToolError("The agent ended without a result".into())))
    }

    /// 非同期で呼ぶ。task id と会話 ID を返し、結果は `status` で受け取る。
    pub async fn start(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        caller: &Caller,
        call: AgentCall,
    ) -> Result<Value, ToolError> {
        let task = self.launch(state, caller, call, Mode::Async).await?;
        Ok(json!({ "task_id": task.id, "conversation_id": task.conversation_key }))
    }

    /// 子の状態を返す。待ち時間が指定されたら終了を待つ。
    pub async fn status(
        &self,
        caller: &Caller,
        task_id: &str,
        wait: Option<Duration>,
    ) -> Result<Value, ToolError> {
        let task = match self.find(caller, task_id).await? {
            FoundTask::Live(task) => task,
            FoundTask::Recorded(record) => {
                self.suppress_in(Some(caller.scope()), task_id).await;
                return Ok(record);
            }
        };
        if let Some(wait) = wait {
            let _ = tokio::time::timeout(wait.min(STATUS_WAIT_MAX), task.wait()).await;
        }
        let snapshot = task.snapshot();
        if snapshot["status"] != "running" {
            self.suppress_in(Some(caller.scope()), task_id).await;
        }
        Ok(snapshot)
    }

    /// 子を取り消し、終了を待ってから状態を返す。終了済みの子は状態をそのまま返す。
    pub async fn cancel(&self, caller: &Caller, task_id: &str) -> Result<Value, ToolError> {
        let task = match self.find(caller, task_id).await? {
            FoundTask::Live(task) => task,
            FoundTask::Recorded(record) => {
                self.suppress_in(Some(caller.scope()), task_id).await;
                return Ok(record);
            }
        };
        if task.is_running() {
            task.cancel_for(CancelReason::Tool);
            let _ = tokio::time::timeout(CANCEL_WAIT, task.wait()).await;
        }
        let snapshot = task.snapshot();
        if snapshot["status"] != "running" {
            self.suppress_in(Some(caller.scope()), task_id).await;
        }
        Ok(snapshot)
    }

    /// オーナーの停止を子の終了理由に反映する。
    pub(crate) fn cancel_child_turn(&self, turn_id: &str) -> bool {
        let task = self.book.lock().unwrap().for_turn(turn_id);
        task.is_some_and(|task| {
            if !task.is_running() {
                return false;
            }
            task.cancel_for(CancelReason::Owner)
        })
    }

    fn find_live(&self, scope: &Scope, task_id: &str) -> Option<Arc<Task>> {
        self.book.lock().unwrap().find(scope, task_id)
    }

    /// 台帳の保持期間を過ぎた子は、同じ主体の終了済み記録から復元する。
    async fn find(&self, caller: &Caller, task_id: &str) -> Result<FoundTask, ToolError> {
        let scope = caller.scope();
        if let Some(task) = self.find_live(&scope, task_id) {
            return Ok(FoundTask::Live(task));
        }
        let record = self
            .sessions
            .find_delegation(task_id)
            .await
            .map_err(|error| {
                tracing::error!(%error, "reading a delegation record failed");
                ToolError("The task status is unavailable right now".into())
            })?;
        record
            .filter(|record| record_matches(&scope, record) && record.status != "in_progress")
            .map(|record| FoundTask::Recorded(snapshot_from_record(&record)))
            .ok_or_else(|| ToolError("Unknown task".into()))
    }

    async fn launch(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        caller: &Caller,
        call: AgentCall,
        mode: Mode,
    ) -> Result<Arc<Task>, ToolError> {
        let (parent, grant) = match caller {
            Caller::Grant(grant) => {
                if grant.is_revoked() {
                    return Err(ToolError("This agent's turn has ended".into()));
                }
                let parent = grant.parent().cloned().ok_or_else(|| {
                    ToolError("The parent turn is not ready for delegation yet".into())
                })?;
                (Some(parent), Some(grant.as_ref()))
            }
            Caller::ApiKey { .. } => (None, None),
        };
        if call.task.trim().is_empty() {
            return Err(ToolError("task is required".into()));
        }
        let (resolved, default_timeout_seconds) = {
            let config = state.config.read().await;
            let resolved = resolve(&config, caller, &call)?;
            let default = (mode == Mode::Async)
                .then(|| u64::from(background_of(&config, caller).timeout_minutes) * 60);
            (resolved, default)
        };
        let worktree = match call.workspace {
            Workspace::Shared => None,
            Workspace::Worktree => Some(worktrees::Request::new(
                &resolved,
                call.cwd.clone(),
                caller.policy(),
            )?),
        };
        let cwd = match &call.cwd {
            _ if worktree.is_some() => None,
            Some(cwd) => Some(checked_cwd(&resolved, cwd).await?),
            None => None,
        };
        let (conversation_key, existing) = self
            .conversation(caller, call.conversation_id.as_deref())
            .await?;
        let body = child_body(&resolved, &call, cwd.clone())?;
        let guard = if worktree.is_none() {
            Some(self.lock_workspaces(&resolved, cwd.as_deref()).await?)
        } else {
            None
        };
        let booking = state
            .work
            .enter()
            .map_err(|_| ToolError(crate::work_gauge::Draining::MESSAGE.into()))?;
        // 失効側は旗を立ててから台帳を見る。登録が先なら失効側が同期の子を取り消す。
        let task = {
            let mut book = self.book.lock().unwrap();
            if grant.is_some_and(Grant::is_revoked) {
                return Err(ToolError("This agent's turn has ended".into()));
            }
            let scope = caller.scope();
            if let Scope::Conversation { owner, key } = &scope
                && self.is_forgotten(owner, key)
            {
                return Err(ToolError(CancelReason::ConversationDeleted.text()));
            }
            let task = book.admit(
                scope,
                mode,
                conversation_key.clone(),
                state.turns.clone(),
                grant.map(|grant| grant.token.clone()),
            )?;
            let _ = task
                .presentation
                .set((resolved.label.clone(), resolved.compose.clone()));
            task
        };
        let start = TurnStart {
            policy: caller.policy().cloned(),
            owner: caller.owner().to_owned(),
            conversation_key: conversation_key.clone(),
            body,
            approvals: caller.approvals(),
            origin: TurnOrigin::Delegated(caller.delegated_from(task.id.clone(), mode)),
            default_timeout_seconds,
        };
        let mirror = Mirror {
            parent,
            approvals: state.approvals.clone(),
            owner: caller.owner().to_owned(),
            conversation_key,
            label: resolved.label.clone(),
            compose: resolved.compose.clone(),
            mode,
        };
        // admit 後は別 task で起動する。会話に属する非同期の子は呼び出しの破棄後も起動を続ける。
        let abandoned = CancelOnDrop((mode == Mode::Sync || grant.is_none()).then(|| task.clone()));
        let unit = tokio::spawn(run_child(RunChild {
            service: self.clone(),
            state: state.clone(),
            task: task.clone(),
            start,
            mirror,
            guard,
            resolved,
            worktree,
            booking,
            register: (!existing).then(|| caller.scope()),
        }));
        let started = unit.await;
        abandoned.disarm();
        match started {
            Ok(Ok(())) => Ok(task),
            Ok(Err(error)) => Err(error),
            Err(_) => {
                self.remove_unstarted(&task);
                Err(ToolError("The agent could not be started".into()))
            }
        }
    }

    /// 新しい子の会話キーか、同じ主体が作った会話の継続。他の主体の会話は存在しないものとして扱う。
    async fn conversation(
        &self,
        caller: &Caller,
        conversation_id: Option<&str>,
    ) -> Result<(String, bool), ToolError> {
        let Some(key) = conversation_id else {
            return Ok((format!("delegate-{}", uuid::Uuid::new_v4().simple()), false));
        };
        let scope = caller.scope();
        let known = self.book.lock().unwrap().conversation_owner(key).cloned();
        let matches = match known {
            Some(owner) => owner == scope,
            None => self
                .sessions
                .first_conversation_interaction(caller.owner(), key)
                .await
                .map_err(|error| {
                    tracing::error!(%error, "reading a child conversation failed");
                    ToolError("The conversation is unavailable right now".into())
                })?
                .is_some_and(|record| {
                    record.metadata[meta::TASK_ID].is_string() && record_matches(&scope, &record)
                }),
        };
        if matches {
            Ok((key.to_owned(), true))
        } else {
            Err(ToolError("Unknown conversation".into()))
        }
    }

    /// 書き込める子だけが、`(マシン, 実効フォルダ)` を排他する。実効フォルダは、呼び出しの cwd、
    /// なければ alias / place の cwd、なければ Host ならサーバーの現在のフォルダ、
    /// 子マシンなら子の既定 (`CHILD_DEFAULT`)。
    async fn lock_workspaces(
        &self,
        resolved: &Resolved,
        cwd: Option<&str>,
    ) -> Result<LockGuard, ToolError> {
        let mut keys = Vec::new();
        for workspace in resolved.workspaces.iter().filter(|w| w.writes()) {
            let dir = match cwd.or(workspace.cwd.as_deref()) {
                Some(dir) => normalized(&workspace.placement, dir).await,
                None => default_dir(&workspace.placement).await,
            };
            keys.push(LockKey::new(&workspace.placement, &dir));
        }
        self.locks.acquire(keys).map_err(|taken| {
            ToolError(format!(
                "Another agent that can write is already working in {}.",
                taken.cwd()
            ))
        })
    }
}

enum FoundTask {
    Live(Arc<Task>),
    Recorded(Value),
}

/// 同じ owner でも API キーと親会話では委譲の主体が異なる。
fn record_matches(scope: &Scope, record: &InteractionRecord) -> bool {
    let owner = record.api_key_name.as_deref();
    let kind = record.metadata[meta::SCOPE].as_str();
    match scope {
        Scope::Conversation { owner: name, key } => {
            owner == Some(name)
                && kind == Some("grant")
                && record.metadata["parent_conversation_key"].as_str() == Some(key)
        }
        Scope::Key(name) => owner == Some(name) && kind == Some("api_key"),
    }
}

/// 終了済みの interaction を台帳と同じ応答形式へ戻す。
pub(crate) fn snapshot_from_record(record: &InteractionRecord) -> Value {
    let restart = (record.error_message.as_deref() == Some(kotoyose_storage::RESTART_REASON))
        .then(|| CancelReason::HostRestart.text());
    let cancelled = record.metadata[meta::CANCEL_REASON]
        .as_str()
        .or(restart.as_deref());
    let status = match record.status.as_str() {
        "completed" => TaskStatus::Completed,
        _ if cancelled.is_some() => TaskStatus::Cancelled,
        _ => TaskStatus::Failed,
    };
    let mut value = json!({
        "task_id": record.metadata[meta::TASK_ID],
        "conversation_id": record.conversation_key,
        "status": status,
    });
    if status == TaskStatus::Completed {
        value["text"] = json!(record.response.as_deref().unwrap_or_default());
    } else if let Some(error) = cancelled.or(record.error_message.as_deref()) {
        value["error"] = json!(error);
    }
    if let Some(usage) = record.metadata.get("delegation_usage") {
        value["usage"] = usage.clone();
    }
    if let Some(worktree) = record
        .metadata
        .get(meta::WORKTREE)
        .and_then(Value::as_object)
    {
        let mut worktree = worktree.clone();
        worktree.entry("changed").or_insert(Value::Null);
        value["worktree"] = Value::Object(worktree);
    }
    value
}

/// 子マシンで cwd が決まらないときの排他の鍵。
const CHILD_DEFAULT: &str = "<child default>";

/// cwd がどこにも無いときに子が動くフォルダ。Host はサーバーの現在のフォルダ。
async fn default_dir(placement: &Placement) -> String {
    match placement {
        Placement::Child(_) => CHILD_DEFAULT.to_owned(),
        Placement::Local | Placement::Isolated => match std::env::current_dir() {
            Ok(dir) => normalized(placement, &dir.to_string_lossy()).await,
            Err(_) => CHILD_DEFAULT.to_owned(),
        },
    }
}

/// 字句を正規化し、Host 上で実在するフォルダは実パスにそろえる。子マシンのパスは字句だけ。
async fn normalized(placement: &Placement, dir: &str) -> String {
    let lexical = kotoyose_domain::policy::normalize_path(dir).unwrap_or_else(|_| dir.to_owned());
    if matches!(placement, Placement::Child(_)) {
        return lexical;
    }
    tokio::fs::canonicalize(&lexical)
        .await
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or(lexical)
}

/// `cwd` が対象の Place の roots の内側かを確かめる。
async fn checked_cwd(resolved: &Resolved, cwd: &str) -> Result<String, ToolError> {
    let Some(place) = resolved.place.clone() else {
        return Err(ToolError(format!(
            "{} has no place with folder roots; cwd is not accepted",
            resolved.label
        )));
    };
    let path = cwd.to_owned();
    let inside = tokio::task::spawn_blocking(move || inside_roots(&place, &path))
        .await
        .map_err(|_| ToolError("Checking cwd failed".into()))?;
    inside
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(ToolError)
}

fn child_body(
    resolved: &Resolved,
    call: &AgentCall,
    cwd: Option<String>,
) -> Result<ChatCompletionRequest, ToolError> {
    serde_json::from_value(json!({
        "model": resolved.model,
        "stream": true,
        "messages": [{"role": "user", "content": call.task}],
        "cwd": cwd,
        "reasoning_effort": call.effort,
        "selection": resolved.selection,
    }))
    .map_err(|_| ToolError("The task could not be sent".into()))
}

struct RunChild {
    service: Arc<Delegation>,
    state: Arc<AppState>,
    task: Arc<Task>,
    start: TurnStart,
    mirror: Mirror,
    guard: Option<LockGuard>,
    resolved: Resolved,
    worktree: Option<worktrees::Request>,
    register: Option<Scope>,
    booking: crate::work_gauge::WorkGuard,
}

/// admit 後の起動。失敗したら task を表から外す (枠は戻り、排他は `guard` の破棄で戻る)。
async fn run_child(run: RunChild) -> Result<(), ToolError> {
    let RunChild {
        service,
        state,
        task,
        mut start,
        mirror,
        mut guard,
        resolved,
        worktree,
        register,
        booking,
    } = run;
    let mut created = None;
    if let Some(request) = worktree {
        match request.create(&state, &task.id).await {
            Ok(worktree) => {
                let cwd = worktree.created.cwd.to_string_lossy().into_owned();
                match service.lock_workspaces(&resolved, Some(&cwd)).await {
                    Ok(lock) => guard = Some(lock),
                    Err(error) => {
                        let _ = worktree.finish(&state).await;
                        service.remove_unstarted(&task);
                        return Err(error);
                    }
                }
                if let TurnOrigin::Delegated(from) = start.origin {
                    start.origin = TurnOrigin::DelegatedWorktree {
                        from,
                        child: worktree.child().map(str::to_owned),
                        worktree: worktree.record(),
                    };
                }
                start.body.cwd = Some(cwd);
                created = Some(worktree);
            }
            Err(error) => {
                service.remove_unstarted(&task);
                return Err(error);
            }
        }
    }
    let conversation_key = start.conversation_key.clone();
    let turn = match start_turn(state.clone(), start).await {
        Ok(turn) => turn,
        Err(error) => {
            if let Some(worktree) = created {
                let _ = worktree.finish(&state).await;
            }
            service.remove_unstarted(&task);
            return Err(error.into());
        }
    };
    let forgotten = {
        let _barrier = service.delivery_barrier.lock().await;
        let mut book = service.book.lock().unwrap();
        let forgotten = matches!(&task.scope, Scope::Conversation { owner, key }
            if service.is_forgotten(owner, key));
        if !forgotten && let Some(scope) = register {
            book.register_conversation(conversation_key, scope);
        }
        forgotten
    };
    // 削除時の DB 更新に間に合わなかった子も、配送済みにする。
    if forgotten {
        service.mark_delivered(std::slice::from_ref(&task.id)).await;
        task.cancel_for(CancelReason::ConversationDeleted);
    }
    merge_child_metadata(
        &state.sessions,
        turn.meta.interaction_id,
        &json!({
            "delegation_label": mirror.label,
            "delegation_compose": mirror.compose,
        }),
    )
    .await;
    task.bind(turn.clone());
    drop(booking);
    tokio::spawn(follow(task, turn, mirror, guard, state, created));
    Ok(())
}

/// 子の終了まで進捗を映し、結果を記録する。排他は終了時にここで解放する。
async fn follow(
    task: Arc<Task>,
    turn: Arc<LiveTurn>,
    mirror: Mirror,
    guard: Option<LockGuard>,
    state: Arc<AppState>,
    worktree: Option<worktrees::Worktree>,
) {
    mirror.started();
    let followed = mirror.follow(&task, &turn).await;
    let outcome = turn.wait_end().await;
    // 結果を受け取った呼び出しがすぐ同じフォルダで書く子を起動できるよう、排他は終了の記録より先に外す。
    let worktree = match worktree {
        Some(worktree) => Some(worktree.finish(&state).await),
        None => None,
    };
    drop(guard);
    let ended = task.end_result(outcome, worktree);
    persist_child_result(
        &state.sessions,
        turn.meta.interaction_id,
        ended.worktree.as_ref(),
        ended.reason.as_ref(),
        ended.usage.as_ref(),
    )
    .await;
    let status = ended.status;
    let limit_reason = ended
        .reason
        .as_ref()
        .filter(|reason| matches!(reason, CancelReason::Timeout { .. }))
        .map(CancelReason::text);
    if task.mode == Mode::Sync {
        state
            .delegation
            .suppress_in(Some(task.scope.clone()), &task.id)
            .await;
    } else if let Scope::Conversation { owner, key } = &task.scope
        && owner == crate::ADMIN_OWNER
    {
        let wake = !matches!(
            ended.reason,
            Some(CancelReason::Owner | CancelReason::HostUpdate)
        ) && !turn.cancelled_for_update();
        state.delegation.notify(
            owner,
            key,
            Notice {
                task_id: task.id.clone(),
                label: mirror.label.clone(),
                conversation_id: task.conversation_key.clone(),
                status,
                text: ended.text.clone(),
                error: ended
                    .reason
                    .as_ref()
                    .map(CancelReason::text)
                    .or_else(|| ended.error.clone()),
                worktree: ended.worktree.clone(),
                wake,
            },
        );
        if wake {
            state.delegation.try_wake(&state, owner, key);
        }
    }
    {
        let book = state.delegation.book.lock().unwrap();
        task.publish_end(ended);
        state
            .delegation
            .clear_forgotten_when_idle(&book, &task.scope);
    }
    mirror.finished(status, &followed, limit_reason);
}

/// 再起動後も終了理由・使用量・worktree を同じ形で返せるようにする。
async fn persist_child_result(
    sessions: &SessionRepository,
    id: i64,
    worktree: Option<&Value>,
    reason: Option<&CancelReason>,
    usage: Option<&crate::turns::TurnUsage>,
) {
    let mut patch = serde_json::Map::new();
    if let Some(worktree) = worktree {
        patch.insert(meta::WORKTREE.into(), worktree.clone());
    }
    if let Some(reason) = reason {
        patch.insert(meta::CANCEL_REASON.into(), json!(reason.text()));
    }
    if let Some(usage) = usage {
        patch.insert("delegation_usage".into(), json!(usage));
    }
    if !patch.is_empty() {
        merge_child_metadata(sessions, id, &Value::Object(patch)).await;
    }
}

async fn merge_child_metadata(sessions: &SessionRepository, id: i64, patch: &Value) {
    if let Err(error) = sessions.merge_interaction_metadata(id, patch).await {
        tracing::error!(interaction_id = id, %error, "recording delegation metadata failed");
    }
}

/// 同期呼び出しが途中で破棄されたとき、子を取り消す。
struct CancelOnDrop(Option<Arc<Task>>);

impl CancelOnDrop {
    fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abandon();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::chat_turn::TurnOrigin;

    async fn recorded_child(scope: &str, error: Option<&str>) -> Delegation {
        let sessions = Arc::new(SessionRepository::new(StoragePool::memory()));
        let id = sessions
            .record_received(InteractionRecord {
                conversation_key: Some("delegate-child".into()),
                api_key_name: Some("alice".into()),
                metadata: json!({
                    "agent_origin": "subagent",
                    "parent_conversation_key": "api-key:alice",
                    (meta::TASK_ID): "recorded-task",
                    (meta::SCOPE): scope,
                    (meta::MODE): "async"
                }),
                ..Default::default()
            })
            .await
            .unwrap();
        if let Some(error) = error {
            sessions.record_failed(id, error).await.unwrap();
        } else {
            sessions
                .record_completed(id, "result", None, None)
                .await
                .unwrap();
        }
        Delegation::new(sessions)
    }

    fn recorded_parent(service: &Delegation, owner: &str) -> Caller {
        Caller::Grant(
            service
                .issue(GrantSpec {
                    owner: owner.into(),
                    policy: None,
                    parent_alias: "boss".into(),
                    parent_conversation_key: "api-key:alice".into(),
                    approvals: false,
                    parent_compose: None,
                    origin: TurnOrigin::Direct,
                })
                .unwrap(),
        )
    }

    #[tokio::test]
    async fn status_falls_back_to_the_record_after_the_book_forgot_the_task() {
        let service = recorded_child("grant", None).await;
        let caller = recorded_parent(&service, "alice");
        let status = service
            .status(&caller, "recorded-task", None)
            .await
            .unwrap();
        assert_eq!(
            status,
            json!({
                "task_id": "recorded-task", "conversation_id": "delegate-child",
                "status": "completed", "text": "result"
            })
        );
        assert_eq!(
            service.cancel(&caller, "recorded-task").await.unwrap(),
            status
        );
    }

    #[tokio::test]
    async fn a_restart_failure_reads_as_cancelled_with_a_reason() {
        let service = recorded_child("grant", Some(kotoyose_storage::RESTART_REASON)).await;
        let caller = recorded_parent(&service, "alice");
        let status = service
            .status(&caller, "recorded-task", None)
            .await
            .unwrap();
        assert_eq!(status["status"], "cancelled");
        assert_eq!(status["error"], CancelReason::HostRestart.text());
    }

    #[tokio::test]
    async fn db_fallback_keeps_api_key_and_conversation_scopes_apart() {
        for scope in ["grant", "api_key"] {
            let service = recorded_child(scope, None).await;
            let grant = recorded_parent(&service, "alice");
            let key = Caller::ApiKey {
                name: "alice".into(),
                policy: Default::default(),
            };
            let (allowed, denied) = if scope == "grant" {
                (grant, key)
            } else {
                (key, grant)
            };
            assert_eq!(
                service
                    .status(&denied, "recorded-task", None)
                    .await
                    .unwrap_err()
                    .0,
                "Unknown task"
            );
            assert_eq!(
                service
                    .cancel(&denied, "recorded-task")
                    .await
                    .unwrap_err()
                    .0,
                "Unknown task"
            );
            assert_eq!(
                service
                    .status(&allowed, "recorded-task", None)
                    .await
                    .unwrap()["status"],
                "completed"
            );
        }
    }

    #[tokio::test]
    async fn a_child_conversation_can_be_continued_after_a_restart() {
        let service = recorded_child("grant", None).await;
        let key = Some("delegate-child");
        assert_eq!(
            service
                .conversation(&recorded_parent(&service, "alice"), key)
                .await
                .unwrap(),
            ("delegate-child".into(), true)
        );
        assert_eq!(
            service
                .conversation(&recorded_parent(&service, "bob"), key)
                .await
                .unwrap_err()
                .0,
            "Unknown conversation"
        );
    }

    #[tokio::test]
    async fn an_abandoned_child_reads_as_cancelled_after_db_fallback() {
        let service = recorded_child("grant", Some("stopped")).await;
        let caller = recorded_parent(&service, "alice");
        let id = service
            .sessions
            .find_delegation("recorded-task")
            .await
            .unwrap()
            .unwrap()
            .id;
        let task = service
            .book
            .lock()
            .unwrap()
            .admit(
                caller.scope(),
                Mode::Sync,
                "delegate-child".into(),
                Default::default(),
                None,
            )
            .unwrap();
        drop(CancelOnDrop(Some(task.clone())));
        let ended = task.end_result(tasks::tests::outcome(crate::turns::Status::Failed), None);
        persist_child_result(&service.sessions, id, None, ended.reason.as_ref(), None).await;
        task.publish_end(ended);
        assert_eq!(task.snapshot()["status"], "cancelled");
        let status = service
            .status(&caller, "recorded-task", None)
            .await
            .unwrap();
        assert_eq!(status["status"], "cancelled");
        assert_eq!(status["error"], task.snapshot()["error"]);
    }

    #[tokio::test]
    async fn a_worktree_child_leaves_its_worktree_in_the_record() {
        let service = recorded_child("grant", Some("stopped")).await;
        let id = service
            .sessions
            .find_delegation("recorded-task")
            .await
            .unwrap()
            .unwrap()
            .id;
        let worktree =
            json!({"path": "/tmp/child", "branch": "child-branch", "base": "abc", "changed": true});
        persist_child_result(
            &service.sessions,
            id,
            Some(&worktree),
            Some(&CancelReason::Tool),
            None,
        )
        .await;
        let row = service.sessions.find_by_id(id).await.unwrap().unwrap();
        assert_eq!(row.metadata[meta::WORKTREE], worktree);
        let status = service
            .status(&recorded_parent(&service, "alice"), "recorded-task", None)
            .await
            .unwrap();
        assert_eq!(status["worktree"], worktree);
        assert_eq!(status["status"], "cancelled");
        assert_eq!(status["error"], CancelReason::Tool.text());
    }

    fn grant(service: &Delegation) -> Arc<Grant> {
        service
            .issue(GrantSpec {
                owner: "admin".into(),
                policy: None,
                parent_alias: "boss".into(),
                parent_conversation_key: "parent".into(),
                approvals: false,
                parent_compose: None,
                origin: TurnOrigin::Direct,
            })
            .unwrap()
    }

    fn admit(service: &Delegation, grant: &Arc<Grant>, mode: Mode) -> Arc<Task> {
        service
            .book
            .lock()
            .unwrap()
            .admit(
                Caller::Grant(grant.clone()).scope(),
                mode,
                "child".into(),
                Arc::new(crate::turns::TurnRegistry::default()),
                Some(grant.token.clone()),
            )
            .unwrap()
    }

    #[tokio::test]
    async fn async_children_survive_the_parent_turn_and_are_seen_by_the_next_turn() {
        let service = Delegation::default();
        let first = grant(&service);
        let task = admit(&service, &first, Mode::Async);
        service.revoke(&first.token);
        assert!(!task.cancel_requested());
        assert!(task.is_running());
        assert!(
            service
                .find_live(&Caller::Grant(grant(&service)).scope(), &task.id)
                .is_some()
        );
    }

    #[tokio::test]
    async fn sync_children_are_still_cancelled_when_the_parent_turn_ends() {
        let service = Delegation::default();
        let first = grant(&service);
        let second = grant(&service);
        let task = admit(&service, &first, Mode::Sync);
        let other = admit(&service, &second, Mode::Sync);
        service.revoke(&first.token);
        assert!(!other.cancel_requested());
        task.finish(tasks::tests::outcome(crate::turns::Status::Failed), None);
        assert_eq!(
            task.with_ended(|ended| ended.reason.clone()),
            Some(Some(CancelReason::ParentTurnEnded))
        );
    }

    #[test]
    fn another_conversation_cannot_see_the_task() {
        let service = Delegation::default();
        let task = admit(&service, &grant(&service), Mode::Async);
        for (owner, key) in [("admin", "other"), ("other", "parent")] {
            let other = service
                .issue(GrantSpec {
                    owner: owner.into(),
                    parent_conversation_key: key.into(),
                    parent_alias: "boss".into(),
                    policy: None,
                    approvals: false,
                    parent_compose: None,
                    origin: TurnOrigin::Direct,
                })
                .unwrap();
            assert!(
                service
                    .find_live(&Caller::Grant(other).scope(), &task.id)
                    .is_none()
            );
        }
    }

    #[tokio::test]
    async fn status_waits_until_the_task_ends_or_the_wait_runs_out() {
        let service = Delegation::default();
        let first = grant(&service);
        let task = admit(&service, &first, Mode::Async);
        let caller = Caller::Grant(first);
        let wait = Duration::from_secs(1);
        let start = tokio::time::Instant::now();
        assert_eq!(
            service.status(&caller, &task.id, Some(wait)).await.unwrap()["status"],
            "running"
        );
        assert!(start.elapsed() >= wait);
        let (result, ()) = tokio::join!(
            tokio::time::timeout(
                wait,
                service.status(&caller, &task.id, Some(Duration::from_secs(300)))
            ),
            async {
                tokio::time::sleep(Duration::from_millis(10)).await;
                task.finish(tasks::tests::outcome(crate::turns::Status::Completed), None);
            },
        );
        assert_eq!(result.unwrap().unwrap()["status"], "completed");
    }
}
