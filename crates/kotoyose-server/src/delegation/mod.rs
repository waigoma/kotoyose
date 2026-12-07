//! 委譲サービス。grant の発行と失効、子 turn の起動・待機・取り消し、作業フォルダの排他、
//! 進捗と承認の親への反映をまとめる。HTTP は知らず、`/v1/mcp` の入口から呼ばれる。
mod grants;
mod guidance;
mod worktrees;
pub(crate) use target::add_parent_place;
mod locks;
mod mirror;
mod target;
mod tasks;

pub use grants::{Caller, GRANT_PREFIX, Grant, GrantSpec};
pub use tasks::{CancelReason, TaskStatus};

pub(crate) use grants::GrantChannel;

use self::{
    grants::Scope,
    locks::{LockGuard, LockKey, Locks},
    mirror::Mirror,
    target::{Resolved, named_names, resolve},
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
#[derive(Default)]
pub struct Delegation {
    grants: Mutex<HashMap<String, Arc<Grant>>>,
    book: Mutex<Book>,
    locks: Arc<Locks>,
}

impl Delegation {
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
        let task = self.find(caller, task_id)?;
        if let Some(wait) = wait {
            let _ = tokio::time::timeout(wait.min(STATUS_WAIT_MAX), task.wait()).await;
        }
        Ok(task.snapshot())
    }

    /// 子を取り消し、終了を待ってから状態を返す。終了済みの子は状態をそのまま返す。
    pub async fn cancel(&self, caller: &Caller, task_id: &str) -> Result<Value, ToolError> {
        let task = self.find(caller, task_id)?;
        if task.is_running() {
            task.cancel_for(CancelReason::Tool);
            let _ = tokio::time::timeout(CANCEL_WAIT, task.wait()).await;
        }
        Ok(task.snapshot())
    }

    fn find(&self, caller: &Caller, task_id: &str) -> Result<Arc<Task>, ToolError> {
        self.book
            .lock()
            .unwrap()
            .find(&caller.scope(), task_id)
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
        let resolved = {
            let config = state.config.read().await;
            resolve(&config, caller, &call)?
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
        let (conversation_key, existing) = self.conversation(caller, &call)?;
        let body = child_body(&resolved, &call, cwd.clone())?;
        let guard = if worktree.is_none() {
            Some(self.lock_workspaces(&resolved, cwd.as_deref()).await?)
        } else {
            None
        };
        // 失効側は旗を立ててから台帳を見る。登録が先なら失効側が同期の子を取り消す。
        let task = {
            let mut book = self.book.lock().unwrap();
            if grant.is_some_and(Grant::is_revoked) {
                return Err(ToolError("This agent's turn has ended".into()));
            }
            book.admit(
                caller.scope(),
                mode,
                conversation_key.clone(),
                state.turns.clone(),
                grant.map(|grant| grant.token.clone()),
            )?
        };
        let start = TurnStart {
            policy: caller.policy().cloned(),
            owner: caller.owner().to_owned(),
            conversation_key: conversation_key.clone(),
            body,
            approvals: caller.approvals(),
            origin: TurnOrigin::Delegated(caller.delegated_from(task.id.clone(), mode)),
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
            register: (!existing).then(|| caller.scope()),
        }));
        let started = unit.await;
        abandoned.disarm();
        match started {
            Ok(Ok(())) => Ok(task),
            Ok(Err(error)) => Err(error),
            Err(_) => {
                self.book.lock().unwrap().remove(&task.id);
                Err(ToolError("The agent could not be started".into()))
            }
        }
    }

    /// 新しい子の会話キーか、同じ主体が作った会話の継続。他の主体の会話は存在しないものとして扱う。
    fn conversation(&self, caller: &Caller, call: &AgentCall) -> Result<(String, bool), ToolError> {
        let Some(key) = &call.conversation_id else {
            return Ok((format!("delegate-{}", uuid::Uuid::new_v4().simple()), false));
        };
        let book = self.book.lock().unwrap();
        match book.conversation_owner(key) {
            Some(owner) if *owner == caller.scope() => Ok((key.clone(), true)),
            _ => Err(ToolError("Unknown conversation".into())),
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
                        service.book.lock().unwrap().remove(&task.id);
                        return Err(error);
                    }
                }
                if let (Some(child), TurnOrigin::Delegated(from)) =
                    (worktree.child(), &start.origin)
                {
                    start.origin = TurnOrigin::DelegatedChildWorktree {
                        from: from.clone(),
                        child: child.to_owned(),
                    };
                }
                start.body.cwd = Some(cwd);
                created = Some(worktree);
            }
            Err(error) => {
                service.book.lock().unwrap().remove(&task.id);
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
            service.book.lock().unwrap().remove(&task.id);
            return Err(error.into());
        }
    };
    if let Some(scope) = register {
        service
            .book
            .lock()
            .unwrap()
            .register_conversation(conversation_key, scope);
    }
    task.bind(turn.clone());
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
    let followed = mirror.follow(&turn).await;
    let outcome = turn.wait_end().await;
    // 結果を受け取った呼び出しがすぐ同じフォルダで書く子を起動できるよう、排他は終了の記録より先に外す。
    let worktree = match worktree {
        Some(worktree) => Some(worktree.finish(&state).await),
        None => None,
    };
    drop(guard);
    task.finish(outcome, worktree);
    let status = task
        .with_ended(|ended| ended.status)
        .unwrap_or(TaskStatus::Failed);
    mirror.finished(status, &followed);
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
                .find(&Caller::Grant(grant(&service)), &task.id)
                .is_ok()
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
            assert!(service.find(&Caller::Grant(other), &task.id).is_err());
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
