//! 委譲サービス: grant、子 turn、作業フォルダの排他、進捗と承認の親への反映。
use async_trait::async_trait;
use futures_util::StreamExt;
use kotoyose_domain::{
    ApprovalDecision, ClientPolicy, ConfigV2, Placement, Surface, TurnEvent,
    delegation::{ComposeRequest, Target},
};
use kotoyose_protocol::MessageContent;
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use kotoyose_server::{
    AdminAuthConfig, AppState,
    delegation::{AgentCall, Caller, Grant, GrantSpec, ToolError},
    turn_start::TurnOrigin,
    turns::{LiveTurn, TurnMeta},
};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(10);
const NOT_A_DELEGATE: &str = "Not a delegate of this agent";

/// タスク文で振る舞いを選ぶ driver。受け取った入力は記録する。
#[derive(Default)]
struct Script {
    seen: Mutex<Vec<TurnRequest>>,
}

fn task_of(request: &TurnRequest) -> String {
    match &request.messages.last().expect("a message").content {
        MessageContent::Text(text) => text.clone(),
        MessageContent::Parts(_) => panic!("text expected"),
    }
}

fn done() -> TurnEvent {
    TurnEvent::Done {
        runtime_session_id: None,
        finish_reason: "stop".into(),
    }
}

#[async_trait]
impl AgentDriver for Script {
    async fn run_turn(&self, request: TurnRequest) -> Result<TurnStream, RuntimeError> {
        let task = task_of(&request);
        let approvals = request.approvals.clone();
        self.seen.lock().unwrap().push(request);
        Ok(Box::pin(async_stream::stream! {
            if task == "hang" {
                yield TurnEvent::TextDelta { text: "working".into(), block: None };
                futures_util::future::pending::<()>().await;
            } else if let Some(count) = task.strip_prefix("tools:") {
                for index in 0..count.parse::<usize>().unwrap() {
                    yield TurnEvent::ToolCall {
                        id: format!("call-{index}"),
                        name: "shell".into(),
                        kind: "execute".into(),
                        title: format!("Tool {index}"),
                        status: "completed".into(),
                        input: Some(json!({"command": "secret child input"})),
                    };
                }
                yield TurnEvent::TextDelta { text: "secret child text".into(), block: None };
                yield done();
            } else if task == "approve" {
                let approvals = approvals.expect("approvals are on");
                let (event, pending) = approvals.request("tool", "Run a command", "execute").unwrap();
                yield event;
                let decision = pending.wait().await.unwrap();
                yield TurnEvent::TextDelta { text: format!("decided:{decision:?}"), block: None };
                yield done();
            } else {
                yield TurnEvent::TextDelta { text: format!("ok:{task}"), block: None };
                yield done();
            }
        }))
    }
}

impl Script {
    fn requests(&self) -> Vec<TurnRequest> {
        self.seen.lock().unwrap().clone()
    }
}

const YAML: &str = "
version: 2
connections:
  local: {driver: openai, auth: {kind: local_llm, base_url: 'http://localhost:9'}}
  gpu: {driver: openai, auth: {kind: local_llm, base_url: 'http://localhost:9'}, on: 'child:gpu'}
models:
  openai/m-fast: {cost: low, efforts: [low, high]}
places:
  host: {on: host, cwd: ROOT/a, roots: [ROOT]}
  cloud: {on: 'child:gpu', roots: [/srv]}
toolsets:
  coding:
    approval: edit-auto-ask
    delegates: [worker, reader, group, remote, writer, looker]
    team: {models: [openai/m-fast], toolsets: [coding, ro], places: [host], max_approval: edit-auto-ask}
  ro: {approval: read-only}
  work: {approval: edit-auto-ask}
aliases:
  boss: {compose: {model: openai/m-fast, toolset: coding, place: host}}
  worker: {connection: local, model: m-worker, surface: write}
  reader: {connection: local, model: m-reader}
  idler: {connection: local, model: m-idle}
  remote: {connection: gpu, model: m-remote, place: 'child:gpu', surface: write}
  writer: {compose: {model: openai/m-fast, toolset: work, place: host}}
  looker: {compose: {model: openai/m-fast, toolset: ro, place: host}}
  group: {compose: {model: grp, toolset: work, place: host}}
pools:
  grp: {candidates: [{model: openai/m-fast}]}
clients:
  caller: {aliases: [worker, idler], places: [local], max_surface: write}
";

struct Harness {
    state: Arc<AppState>,
    script: Arc<Script>,
    root: tempfile::TempDir,
}

fn harness() -> Harness {
    harness_with(str::to_owned)
}

/// YAML を差し替えてから設定を読む。
fn harness_with(edit: impl FnOnce(&str) -> String) -> Harness {
    let root = tempfile::tempdir().unwrap();
    for dir in ["a", "b"] {
        std::fs::create_dir(root.path().join(dir)).unwrap();
    }
    let yaml = edit(YAML).replace("ROOT", root.path().to_str().unwrap());
    let config = ConfigV2::from_yaml_str(&yaml).unwrap();
    let script = Arc::new(Script::default());
    let drivers: HashMap<String, Arc<dyn AgentDriver>> =
        HashMap::from([("local".into(), script.clone() as Arc<dyn AgentDriver>)]);
    let state = AppState::with_drivers(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    );
    Harness {
        state,
        script,
        root,
    }
}

struct Parent {
    turn: Arc<LiveTurn>,
    grant: Arc<Grant>,
}

impl Parent {
    fn caller(&self) -> Caller {
        Caller::Grant(self.grant.clone())
    }
}

impl Harness {
    fn dir(&self, name: &str) -> String {
        self.root.path().join(name).to_string_lossy().into_owned()
    }

    /// 取り消されるまで動く親 turn と、その grant。
    fn parent(&self, key: &str, approvals: bool) -> Parent {
        let lease = self.state.turns.reserve("admin", key).unwrap();
        let turn = self.state.turns.start_reserved(
            TurnMeta {
                owner: "admin".into(),
                conversation_key: key.into(),
                interaction_id: 1,
                model: "boss".into(),
                request_id: "request".into(),
                context_breakdown: None,
                requested_pool: None,
                origin_child: false,
            },
            lease,
            |mut cancel, _| {
                Box::pin(async_stream::stream! {
                    let _ = cancel.changed().await;
                    yield TurnEvent::Error {
                        code: "cancelled".into(),
                        message: "turn cancelled".into(),
                        retryable: false,
                    };
                })
            },
        );
        let grant = self
            .state
            .delegation
            .issue(GrantSpec {
                owner: "admin".into(),
                policy: None,
                parent_alias: "boss".into(),
                parent_conversation_key: key.into(),
                approvals,
                parent_compose: None,
                origin: TurnOrigin::Direct,
            })
            .unwrap();
        self.state.delegation.attach(&grant, turn.clone());
        Parent { turn, grant }
    }

    async fn ask(&self, caller: &Caller, call: AgentCall) -> Result<Value, ToolError> {
        tokio::time::timeout(WAIT, self.state.delegation.ask(&self.state, caller, call))
            .await
            .expect("ask finished")
    }

    async fn start(&self, caller: &Caller, call: AgentCall) -> Result<Value, ToolError> {
        self.state.delegation.start(&self.state, caller, call).await
    }

    async fn until_running(&self, count: usize) {
        until(|| self.state.delegation.running() == count).await;
    }
}

async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(WAIT, async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("condition became true");
}

fn named(name: &str, task: &str) -> AgentCall {
    AgentCall {
        target: Target::Named(name.into()),
        task: task.into(),
        conversation_id: None,
        cwd: None,
        effort: None,
    }
}

fn compose(toolset: Option<&str>, approval: Option<kotoyose_domain::approval::PresetId>) -> Target {
    Target::Compose(ComposeRequest {
        model: "openai/m-fast".into(),
        effort: None,
        toolset: toolset.map(Into::into),
        place: "host".into(),
        approval,
    })
}

fn at(mut call: AgentCall, cwd: &str) -> AgentCall {
    call.cwd = Some(cwd.into());
    call
}

fn error(result: Result<Value, ToolError>) -> String {
    result.expect_err("a tool error").0
}

/// 親 turn が今までに受け取ったイベントを集める。
async fn events_of(turn: &LiveTurn) -> Vec<TurnEvent> {
    let stream = turn.subscribe(-1);
    futures_util::pin_mut!(stream);
    let mut events = Vec::new();
    while let Ok(Some((_, event))) =
        tokio::time::timeout(Duration::from_millis(150), stream.next()).await
    {
        events.push(event);
    }
    events
}

fn progress(events: &[TurnEvent]) -> Vec<(String, String, Option<String>)> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::SubagentProgress {
                alias,
                status,
                summary,
                ..
            } => Some((alias.clone(), status.clone(), summary.clone())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn ask_runs_named_delegate_and_returns_text() {
    let h = harness();
    let parent = h.parent("parent", false);
    let result = h
        .ask(&parent.caller(), named("worker", "hello"))
        .await
        .unwrap();
    assert_eq!(result["text"], "ok:hello");
    let key = result["conversation_id"].as_str().unwrap();
    assert!(key.starts_with("delegate-") && key.len() == "delegate-".len() + 32);
    assert!(result.get("usage").is_none());
    let events = events_of(&parent.turn).await;
    assert_eq!(
        progress(&events),
        [
            ("worker".into(), "in_progress".into(), None),
            ("worker".into(), "completed".into(), None),
        ]
    );
    match &events[0] {
        TurnEvent::SubagentProgress {
            id,
            conversation_key,
            compose,
            ..
        } => {
            assert_eq!(id, &format!("delegate:{key}"));
            assert_eq!(conversation_key.as_deref(), Some(key));
            assert!(compose.is_none());
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(h.state.delegation.running(), 0);
}

#[tokio::test]
async fn ask_refuses_non_delegate() {
    let h = harness();
    let parent = h.parent("parent", false);
    for name in ["clients", "boss", "missing"] {
        assert_eq!(
            error(h.ask(&parent.caller(), named(name, "x")).await),
            NOT_A_DELEGATE
        );
    }
    assert!(h.script.requests().is_empty());
}

#[tokio::test]
async fn removed_delegate_is_refused_on_next_call() {
    let h = harness();
    let parent = h.parent("parent", false);
    h.ask(&parent.caller(), named("worker", "one"))
        .await
        .unwrap();
    let listed = h
        .state
        .delegation
        .list(&h.state, &parent.caller())
        .await
        .unwrap();
    let names: Vec<_> = listed["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| agent["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"worker"));
    h.state
        .config
        .write()
        .await
        .aliases
        .get_mut("boss")
        .unwrap()
        .delegates
        .retain(|name| name != "worker");
    assert_eq!(
        error(h.ask(&parent.caller(), named("worker", "two")).await),
        NOT_A_DELEGATE
    );
    let listed = h
        .state
        .delegation
        .list(&h.state, &parent.caller())
        .await
        .unwrap();
    assert!(
        listed["agents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|agent| agent["name"] != "worker")
    );
}

#[tokio::test]
async fn list_shows_cards_with_efforts_and_the_team_frame() {
    let h = harness();
    let parent = h.parent("parent", false);
    let listed = h
        .state
        .delegation
        .list(&h.state, &parent.caller())
        .await
        .unwrap();
    let worker = listed["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["name"] == "worker")
        .unwrap();
    assert_eq!(worker["kind"], "alias");
    assert_eq!(worker["place"], "local");
    assert_eq!(
        worker["efforts"],
        json!(["none", "minimal", "low", "medium", "high"])
    );
    assert_eq!(listed["team"]["max_approval"], "edit-auto-ask");
    assert_eq!(listed["team"]["models"][0]["model_ref"], "openai/m-fast");
    assert_eq!(
        listed["team"]["models"][0]["efforts"],
        json!(["low", "high"])
    );
    assert_eq!(
        listed["team"]["places"][0],
        json!({"name": "host", "on": "host"})
    );
}

/// combo の候補として動く親は、保存された alias を持たない。toolset の team と delegates を候補の組み合わせから引き直す。
#[tokio::test]
async fn a_combo_candidate_parent_keeps_the_toolset_team_and_delegates() {
    let h = harness();
    let parent = h.parent("combo-parent", false);
    let grant = h
        .state
        .delegation
        .issue(GrantSpec {
            owner: "admin".into(),
            policy: None,
            parent_alias: "adhoc:openai/m-fast/coding/host".into(),
            parent_conversation_key: "combo-parent".into(),
            approvals: false,
            parent_compose: Some(ComposeRequest {
                model: "openai/m-fast".into(),
                effort: None,
                toolset: Some("coding".into()),
                place: "host".into(),
                approval: None,
            }),
            origin: TurnOrigin::Direct,
        })
        .unwrap();
    h.state.delegation.attach(&grant, parent.turn.clone());
    let listed = h
        .state
        .delegation
        .list(&h.state, &Caller::Grant(grant))
        .await
        .unwrap();
    assert_eq!(listed["team"]["models"][0]["model_ref"], "openai/m-fast");
    let names: Vec<_> = listed["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| agent["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(names.contains(&"worker".to_owned()), "{names:?}");
}

#[tokio::test]
async fn composing_a_combo_with_an_effort_is_refused() {
    let h = harness();
    let parent = h.parent("parent", false);
    let call = AgentCall {
        effort: None,
        ..named("ignored", "task")
    };
    let call = AgentCall {
        target: Target::Compose(ComposeRequest {
            model: "grp".into(),
            effort: Some("low".into()),
            toolset: Some("work".into()),
            place: "host".into(),
            approval: None,
        }),
        ..call
    };
    let message = error(h.ask(&parent.caller(), call).await);
    assert!(message.contains("a combo takes no effort"), "{message}");
}

#[tokio::test]
async fn compose_within_frame_runs_adhoc_child_and_mirrors_compose() {
    let h = harness();
    let parent = h.parent("parent", false);
    let call = AgentCall {
        target: compose(Some("ro"), None),
        ..named("", "compose me")
    };
    let result = h.ask(&parent.caller(), call).await.unwrap();
    assert_eq!(result["text"], "ok:compose me");
    let request = &h.script.requests()[0];
    assert_eq!(request.alias_name, "adhoc:openai/m-fast/ro/host");
    let events = events_of(&parent.turn).await;
    match &events[0] {
        TurnEvent::SubagentProgress { alias, compose, .. } => {
            assert_eq!(alias, "openai/m-fast");
            assert_eq!(
                compose.as_ref().unwrap(),
                &ComposeRequest {
                    model: "openai/m-fast".into(),
                    effort: None,
                    toolset: Some("ro".into()),
                    place: "host".into(),
                    approval: Some(kotoyose_domain::approval::PresetId::ReadOnly),
                }
            );
        }
        other => panic!("{other:?}"),
    }
    // 枠の外と、枠より緩い承認は断る。
    let outside = AgentCall {
        target: Target::Compose(ComposeRequest {
            model: "openai/m-fast".into(),
            effort: None,
            toolset: None,
            place: "cloud".into(),
            approval: None,
        }),
        ..named("", "x")
    };
    assert_eq!(
        error(h.ask(&parent.caller(), outside).await),
        "place \"cloud\" is outside the team frame"
    );
    let loose = AgentCall {
        target: compose(None, Some(kotoyose_domain::approval::PresetId::Full)),
        ..named("", "x")
    };
    assert_eq!(
        error(h.ask(&parent.caller(), loose).await),
        "approval \"full\" is above the team limit \"edit-auto-ask\""
    );
    assert_eq!(h.script.requests().len(), 1);
}

#[tokio::test]
async fn compose_refused_for_api_key_caller() {
    let h = harness();
    let key = Caller::ApiKey {
        name: "caller".into(),
        policy: h.state.config.read().await.clients["caller"].clone(),
    };
    let call = AgentCall {
        target: compose(None, None),
        ..named("", "x")
    };
    assert_eq!(
        error(h.ask(&key, call).await),
        "API keys can call named agents only"
    );
    // 管理者以外の親 (client policy 付き) も組み合わせは使えない。
    let grant = h
        .state
        .delegation
        .issue(GrantSpec {
            owner: "caller".into(),
            policy: Some(h.state.config.read().await.clients["caller"].clone()),
            parent_alias: "boss".into(),
            parent_conversation_key: "p".into(),
            approvals: false,
            parent_compose: None,
            origin: TurnOrigin::Direct,
        })
        .unwrap();
    let parent = h.parent("other", false);
    h.state.delegation.attach(&grant, parent.turn.clone());
    let call = AgentCall {
        target: compose(None, None),
        ..named("", "x")
    };
    assert_eq!(
        error(h.ask(&Caller::Grant(grant), call).await),
        "Compose is available only to agents run by an administrator"
    );
    assert!(h.script.requests().is_empty());
}

#[tokio::test]
async fn api_key_runs_allowed_alias_only_and_counts_only_async_children() {
    let h = harness();
    let key = Caller::ApiKey {
        name: "caller".into(),
        policy: h.state.config.read().await.clients["caller"].clone(),
    };
    assert_eq!(
        h.ask(&key, named("worker", "hi")).await.unwrap()["text"],
        "ok:hi"
    );
    assert_eq!(
        error(h.ask(&key, named("reader", "hi")).await),
        "Unknown agent"
    );
    let listed = h.state.delegation.list(&h.state, &key).await.unwrap();
    assert_eq!(listed["agents"].as_array().unwrap().len(), 2);
    assert!(listed.get("team").is_none());
    for _ in 0..4 {
        h.start(&key, named("idler", "hang")).await.unwrap();
    }
    // 非同期の 4 件が埋まっていても、同期の呼び出しは数えない。
    assert_eq!(
        h.ask(&key, named("idler", "sync")).await.unwrap()["text"],
        "ok:sync"
    );
    assert_eq!(
        error(h.start(&key, named("idler", "hang")).await),
        "Too many agents are running at once (limit 4)."
    );
}

#[tokio::test]
async fn ask_targets_child_alias_via_child_hub() {
    let h = harness();
    let (outbox, mut inbox) = tokio::sync::mpsc::channel(8);
    h.state.child_hub.register_child("gpu", outbox);
    let hub = h.state.child_hub.clone();
    let remote = tokio::spawn(async move {
        let turn = inbox.recv().await.unwrap();
        assert_eq!(turn.kind, "turn");
        hub.handle_incoming_frame(
            "gpu",
            kotoyose_protocol::Frame {
                stream: turn.stream,
                kind: "result".into(),
                payload: json!({"text": "from child", "finish_reason": "stop"}),
            },
        )
        .await
        .unwrap();
    });
    let parent = h.parent("parent", false);
    let result = h
        .ask(&parent.caller(), named("remote", "go"))
        .await
        .unwrap();
    assert_eq!(result["text"], "from child");
    remote.await.unwrap();
}

#[tokio::test]
async fn start_status_cancel_lifecycle() {
    let h = harness();
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    let started = h.start(&caller, named("worker", "hang")).await.unwrap();
    let id = started["task_id"].as_str().unwrap();
    let key = started["conversation_id"].as_str().unwrap();
    assert_eq!(
        h.state.delegation.status(&caller, id).unwrap(),
        json!({"task_id": id, "status": "running", "conversation_id": key})
    );
    let cancelled = h.state.delegation.cancel(&caller, id).await.unwrap();
    assert_eq!(cancelled["status"], "cancelled");
    // 終了後も結果を保つ。取り消しの再実行も同じ状態を返す。
    assert_eq!(
        h.state.delegation.status(&caller, id).unwrap()["status"],
        "cancelled"
    );
    assert_eq!(
        h.state.delegation.cancel(&caller, id).await.unwrap()["status"],
        "cancelled"
    );
    assert_eq!(h.state.delegation.running(), 0);
    // 完了した子は本文を保つ。
    let quick = h.start(&caller, named("worker", "quick")).await.unwrap();
    let quick_id = quick["task_id"].as_str().unwrap();
    until(|| h.state.delegation.status(&caller, quick_id).unwrap()["status"] == "completed").await;
    assert_eq!(
        h.state.delegation.status(&caller, quick_id).unwrap()["text"],
        "ok:quick"
    );
    // 他の主体の task は存在しないものとして扱う。
    let other = h.parent("other", false);
    assert_eq!(
        h.state
            .delegation
            .status(&other.caller(), id)
            .unwrap_err()
            .0,
        "Unknown task"
    );
    assert_eq!(
        h.state
            .delegation
            .cancel(&other.caller(), id)
            .await
            .unwrap_err()
            .0,
        "Unknown task"
    );
}

#[tokio::test]
async fn fifth_concurrent_child_is_refused() {
    let h = harness();
    let parent = h.parent("parent", false);
    for _ in 0..4 {
        h.start(&parent.caller(), named("reader", "hang"))
            .await
            .unwrap();
    }
    assert_eq!(
        error(h.start(&parent.caller(), named("reader", "hang")).await),
        "Too many agents are running at once (limit 4)."
    );
    assert_eq!(h.state.delegation.running(), 4);
}

#[tokio::test]
async fn thirty_third_start_in_hour_is_refused() {
    let h = harness();
    let parent = h.parent("parent", false);
    for index in 0..32 {
        h.ask(&parent.caller(), named("worker", &format!("n{index}")))
            .await
            .unwrap();
    }
    assert_eq!(
        error(h.ask(&parent.caller(), named("worker", "last")).await),
        "Too many agents were started in the last hour (limit 32)."
    );
}

#[tokio::test]
async fn parent_cancel_cancels_sync_child_and_frees_lock() {
    let h = harness();
    let parent = h.parent("parent", false);
    let cwd = h.dir("a");
    let caller = parent.caller();
    let waiting = {
        let (state, call) = (h.state.clone(), at(named("writer", "hang"), &cwd));
        tokio::spawn(async move { state.delegation.ask(&state, &caller, call).await })
    };
    h.until_running(1).await;
    assert!(h.state.turns.cancel(&parent.turn.turn_id));
    let result = tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap();
    assert_eq!(result.unwrap_err().0, "The agent was cancelled");
    h.until_running(0).await;
    // 排他が残っていなければ、別の親の書き込む子が同じフォルダで動ける。
    let next = h.parent("next", false);
    let result = h
        .ask(&next.caller(), at(named("writer", "after"), &cwd))
        .await
        .unwrap();
    assert_eq!(result["text"], "ok:after");
    // 失効した grant はもう使えない。
    assert!(
        h.state
            .delegation
            .caller_for_token(&parent.grant.token)
            .is_none()
    );
    assert_eq!(
        error(h.ask(&parent.caller(), named("worker", "late")).await),
        "This agent's turn has ended"
    );
}

#[tokio::test]
async fn parent_end_cancels_async_children() {
    let h = harness();
    let parent = h.parent("parent", false);
    let ids: Vec<String> = {
        let mut ids = Vec::new();
        for _ in 0..2 {
            let started = h
                .start(&parent.caller(), named("reader", "hang"))
                .await
                .unwrap();
            ids.push(started["task_id"].as_str().unwrap().to_owned());
        }
        ids
    };
    h.until_running(2).await;
    assert!(h.state.turns.cancel(&parent.turn.turn_id));
    h.until_running(0).await;
    for id in &ids {
        assert_eq!(
            h.state.delegation.status(&parent.caller(), id).unwrap()["status"],
            "cancelled"
        );
    }
}

#[tokio::test]
async fn read_children_share_cwd_writers_exclude() {
    let h = harness();
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    let cwd = h.dir("a");
    for _ in 0..2 {
        h.start(&caller, at(named("looker", "hang"), &cwd))
            .await
            .unwrap();
    }
    let first = h
        .start(&caller, at(named("writer", "hang"), &cwd))
        .await
        .unwrap();
    // 読み取り専用の子は、書き込む子がいても止まらない。
    h.start(&caller, at(named("looker", "hang"), &cwd))
        .await
        .unwrap();
    assert_eq!(h.state.delegation.running(), 4);
    assert_eq!(
        error(h.start(&caller, at(named("writer", "hang"), &cwd)).await),
        format!("Another agent that can write is already working in {cwd}.")
    );
    // 先の子には影響しない。別フォルダなら同時に書ける。
    let id = first["task_id"].as_str().unwrap();
    assert_eq!(
        h.state.delegation.status(&caller, id).unwrap()["status"],
        "running"
    );
    assert_eq!(h.state.delegation.running(), 4);
    h.state.delegation.cancel(&caller, id).await.unwrap();
    h.start(&caller, at(named("writer", "hang"), &cwd))
        .await
        .unwrap();
}

#[tokio::test]
async fn cwd_outside_place_roots_is_refused() {
    let h = harness();
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    let outside = at(named("writer", "x"), "/etc");
    assert_eq!(
        error(h.ask(&caller, outside).await),
        "cwd \"/etc\" is outside the place roots"
    );
    let relative = at(named("writer", "x"), "../x");
    assert_eq!(
        error(h.ask(&caller, relative).await),
        "cwd \"../x\" must be an absolute path without '..'"
    );
    // `..` で root の外へ出る指定も、正規化したうえで断る。
    let up = at(named("writer", "x"), &format!("{}/../..", h.dir("a")));
    assert!(error(h.ask(&caller, up).await).ends_with("is outside the place roots"));
    // Place を持たない旧 alias は cwd を受け付ける場所が無い。
    assert_eq!(
        error(h.ask(&caller, at(named("worker", "x"), &h.dir("a"))).await),
        "worker has no place with folder roots; cwd is not accepted"
    );
    // roots の内側なら通り、子には正規化した cwd が渡る。
    h.ask(&caller, at(named("writer", "in"), &h.dir("b")))
        .await
        .unwrap();
    assert_eq!(
        h.script.requests()[0].cwd.as_deref(),
        Some(h.dir("b").as_str())
    );
}

#[tokio::test]
async fn effort_is_checked_against_the_target_and_passed_on() {
    let h = harness();
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    let with = |call: AgentCall, effort: &str| AgentCall {
        effort: Some(effort.into()),
        ..call
    };
    assert_eq!(
        error(h.ask(&caller, with(named("worker", "x"), "ultra")).await),
        "effort \"ultra\" is not offered by worker; choose one of: none, minimal, low, medium, high"
    );
    let composed = AgentCall {
        target: compose(None, None),
        ..named("", "x")
    };
    assert_eq!(
        error(h.ask(&caller, with(composed, "max")).await),
        "effort \"max\" is not offered by openai/m-fast; choose one of: low, high"
    );
    assert_eq!(
        error(h.ask(&caller, with(named("group", "x"), "low")).await),
        "group takes no effort"
    );
    h.ask(&caller, with(named("worker", "ok"), "high"))
        .await
        .unwrap();
    assert_eq!(
        h.script.requests()[0].reasoning_effort.as_deref(),
        Some("high")
    );
}

#[tokio::test]
async fn continue_only_own_child_conversation() {
    let h = harness();
    let parent = h.parent("parent", false);
    let first = h
        .ask(&parent.caller(), named("worker", "one"))
        .await
        .unwrap();
    let key = first["conversation_id"].as_str().unwrap();
    let again = AgentCall {
        conversation_id: Some(key.into()),
        ..named("worker", "two")
    };
    let second = h.ask(&parent.caller(), again).await.unwrap();
    assert_eq!(second["conversation_id"], key);
    let continued = |name: &str| AgentCall {
        conversation_id: Some(key.into()),
        ..named(name, "three")
    };
    // 別の grant、API キー、知らない会話は、どれも存在しない会話として扱う。
    let other = h.parent("other", false);
    assert_eq!(
        error(h.ask(&other.caller(), continued("worker")).await),
        "Unknown conversation"
    );
    let api_key = Caller::ApiKey {
        name: "caller".into(),
        policy: h.state.config.read().await.clients["caller"].clone(),
    };
    assert_eq!(
        error(h.ask(&api_key, continued("worker")).await),
        "Unknown conversation"
    );
    let unknown = AgentCall {
        conversation_id: Some("delegate-unknown".into()),
        ..named("worker", "x")
    };
    assert_eq!(
        error(h.ask(&parent.caller(), unknown).await),
        "Unknown conversation"
    );
}

#[tokio::test]
async fn mirror_caps_tool_updates_at_32_and_never_carries_text() {
    let h = harness();
    let parent = h.parent("parent", false);
    h.ask(&parent.caller(), named("worker", "tools:40"))
        .await
        .unwrap();
    let events = events_of(&parent.turn).await;
    let updates: Vec<_> = progress(&events)
        .into_iter()
        .filter_map(|(_, _, summary)| summary)
        .collect();
    assert_eq!(updates.len(), 32);
    assert_eq!(updates[0], "Tool 0 — completed");
    assert_eq!(updates[31], "Tool 31 — completed");
    // 進捗の状態: 開始 1 件 + 道具 32 件 + 終了 1 件。
    assert_eq!(progress(&events).len(), 34);
    let wire = serde_json::to_string(&events).unwrap();
    assert!(!wire.contains("secret child text"), "{wire}");
    assert!(!wire.contains("secret child input"), "{wire}");
}

#[tokio::test]
async fn child_approval_mirrors_and_clears_in_parent() {
    let h = harness();
    let parent = h.parent("parent", true);
    let started = h
        .start(&parent.caller(), named("worker", "approve"))
        .await
        .unwrap();
    until(|| !parent.turn.pending_approval_ids().is_empty()).await;
    let ids = parent.turn.pending_approval_ids();
    assert_eq!(ids.len(), 1);
    let listed = serde_json::to_value(h.state.turns.list("admin")).unwrap();
    let summary = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|turn| turn["turn_id"] == parent.turn.turn_id.as_str())
        .unwrap();
    assert_eq!(summary["status"], "awaiting_approval");
    assert_eq!(
        summary["pending_approvals"][0]["request_id"],
        ids[0].as_str()
    );
    // 親自身の要求と見分けられるよう、題は子の名前で始まる。
    assert_eq!(
        summary["pending_approvals"][0]["title"],
        "worker: Run a command"
    );
    // 親のチャットから ID で答えると、子が続きを進める。
    assert!(
        h.state
            .approvals
            .decide("admin", &ids[0], ApprovalDecision::AllowOnce)
    );
    let id = started["task_id"].as_str().unwrap().to_owned();
    until(|| h.state.delegation.status(&parent.caller(), &id).unwrap()["status"] == "completed")
        .await;
    assert_eq!(
        h.state.delegation.status(&parent.caller(), &id).unwrap()["text"],
        "decided:AllowOnce"
    );
    assert!(parent.turn.pending_approval_ids().is_empty());
    // 答えないまま子が終わった場合も、親の一覧から外れる。
    let hung = h
        .start(&parent.caller(), named("worker", "approve"))
        .await
        .unwrap();
    until(|| !parent.turn.pending_approval_ids().is_empty()).await;
    h.state
        .delegation
        .cancel(&parent.caller(), hung["task_id"].as_str().unwrap())
        .await
        .unwrap();
    until(|| parent.turn.pending_approval_ids().is_empty()).await;
}

#[tokio::test]
async fn child_turn_gets_no_grant() {
    let h = harness();
    let spec = |origin| GrantSpec {
        owner: "admin".into(),
        policy: None,
        parent_alias: "boss".into(),
        parent_conversation_key: "p".into(),
        approvals: false,
        parent_compose: None,
        origin,
    };
    let from = kotoyose_server::turn_start::DelegatedFrom {
        parent_conversation_key: "p".into(),
        parent_turn_id: "t".into(),
        parent_alias: "boss".into(),
    };
    assert!(
        h.state
            .delegation
            .issue(spec(TurnOrigin::Delegated(from)))
            .is_none()
    );
    let grant = h.state.delegation.issue(spec(TurnOrigin::Direct)).unwrap();
    assert!(grant.token.starts_with("kyd_") && grant.token.len() == 4 + 32);
    assert!(h.state.delegation.caller_for_token(&grant.token).is_some());
    h.state.delegation.revoke(&grant.token);
    assert!(h.state.delegation.caller_for_token(&grant.token).is_none());
    assert!(Path::new(&h.dir("a")).exists());
    let _ = (Placement::Local, Surface::Read, ClientPolicy::default());
}

fn here() -> String {
    std::fs::canonicalize(std::env::current_dir().unwrap())
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

#[tokio::test]
async fn writers_without_any_cwd_still_exclude_each_other_on_the_host() {
    let h = harness();
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    // 読み取りの子は cwd が無くても排他しない。
    for _ in 0..2 {
        h.start(&caller, named("reader", "hang")).await.unwrap();
    }
    let first = h.start(&caller, named("worker", "hang")).await.unwrap();
    assert_eq!(
        error(h.start(&caller, named("worker", "hang")).await),
        format!(
            "Another agent that can write is already working in {}.",
            here()
        )
    );
    h.state
        .delegation
        .cancel(&caller, first["task_id"].as_str().unwrap())
        .await
        .unwrap();
    h.start(&caller, named("worker", "hang")).await.unwrap();
}

#[tokio::test]
async fn writers_without_any_cwd_exclude_each_other_on_a_child() {
    let h = harness();
    let (outbox, _inbox) = tokio::sync::mpsc::channel(8);
    h.state.child_hub.register_child("gpu", outbox);
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    h.start(&caller, named("remote", "hang")).await.unwrap();
    assert_eq!(
        error(h.start(&caller, named("remote", "hang")).await),
        "Another agent that can write is already working in <child default>."
    );
}

#[tokio::test]
async fn the_lock_is_free_by_the_time_the_caller_gets_the_result() {
    let h = harness();
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    let cwd = h.dir("a");
    for index in 0..16 {
        let result = h
            .ask(&caller, at(named("writer", &format!("w{index}")), &cwd))
            .await
            .unwrap();
        assert_eq!(result["text"], format!("ok:w{index}"));
    }
}

#[tokio::test]
async fn a_dropped_ask_cancels_the_child_and_returns_the_slot() {
    let h = harness();
    let parent = h.parent("parent", false);
    let cwd = h.dir("a");
    // 起動前・起動中・起動後のどこで破棄しても、子は止まり枠と排他が戻る。
    for yields in [0usize, 1, 2, 4, 8, 16] {
        let waiting = {
            let (state, caller) = (h.state.clone(), parent.caller());
            let call = at(named("writer", "hang"), &cwd);
            tokio::spawn(async move { state.delegation.ask(&state, &caller, call).await })
        };
        for _ in 0..yields {
            tokio::task::yield_now().await;
        }
        waiting.abort();
        let _ = waiting.await;
        h.until_running(0).await;
    }
    // 起動済みの子を確かに破棄する。
    let waiting = {
        let (state, caller) = (h.state.clone(), parent.caller());
        let call = at(named("writer", "hang"), &cwd);
        tokio::spawn(async move { state.delegation.ask(&state, &caller, call).await })
    };
    h.until_running(1).await;
    until(|| !h.script.requests().is_empty()).await;
    waiting.abort();
    let _ = waiting.await;
    h.until_running(0).await;
    let result = h
        .ask(&parent.caller(), at(named("writer", "after"), &cwd))
        .await
        .unwrap();
    assert_eq!(result["text"], "ok:after");
}

/// 動かせる候補が無い combo の 503 は、API キーの呼び出し側に候補の理由を見せない。
#[tokio::test]
async fn an_unrunnable_combo_hides_its_reasons_from_api_key_callers() {
    let h = harness_with(|yaml| {
        yaml.replace(
            "  cloud: {on: 'child:gpu', roots: [/srv]}",
            "  cloud: {on: 'child:gpu', roots: [/srv]}\n  nowhere: {on: 'child:nowhere'}",
        )
        .replace(
            "  group: {compose",
            "  dead: {compose: {model: deadcombo, toolset: ro, place: nowhere}}\n  group: {compose",
        )
        .replace(
            "pools:\n",
            "pools:\n  deadcombo: {candidates: [{model: openai/m-fast}]}\n",
        )
        .replace(
            "caller: {aliases: [worker, idler]",
            "caller: {aliases: [worker, idler, dead]",
        )
        .replace(
            "delegates: [worker, reader,",
            "delegates: [dead, worker, reader,",
        )
    });
    let key = Caller::ApiKey {
        name: "caller".into(),
        policy: h.state.config.read().await.clients["caller"].clone(),
    };
    let message = error(h.ask(&key, named("dead", "hi")).await);
    assert_eq!(message, "no available combo members");
    // 管理者が起こした親には、理由が付く。
    let parent = h.parent("p", false);
    let message = error(h.ask(&parent.caller(), named("dead", "hi")).await);
    assert!(
        message.starts_with("no available combo members: "),
        "{message}"
    );
}
