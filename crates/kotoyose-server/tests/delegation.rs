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
    delegation::{AgentCall, Caller, Grant, GrantSpec, ToolError, Workspace},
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
    request_approval: Arc<tokio::sync::Notify>,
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
        let timeout = Duration::from_secs(request.timeout_seconds);
        let request_approval = self.request_approval.clone();
        self.seen.lock().unwrap().push(request);
        Ok(Box::pin(async_stream::stream! {
            if task == "deadline" {
                // 秘匿処理の保留分を超える出力で preflight を完了させる。
                yield TurnEvent::TextDelta { text: "working ".repeat(128), block: None };
                let error = kotoyose_runtime::drivers::run_with_turn_deadline(
                    std::future::pending::<()>(), timeout, approvals.as_deref(),
                ).await.unwrap_err();
                yield error.event_with_message(error.to_string());
            } else if task == "finish-later" {
                tokio::time::sleep(Duration::from_secs(1)).await;
                yield TurnEvent::TextDelta { text: format!("ok:{task}"), block: None };
                yield done();
            } else if task == "silent" {
                futures_util::future::pending::<()>().await;
            } else if task == "hang" {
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
            } else if matches!(task.as_str(), "approve" | "approve-later") {
                if task == "approve-later" {
                    yield TurnEvent::TextDelta { text: "working ".repeat(128), block: None };
                    request_approval.notified().await;
                }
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
    harness_with_auth(edit, None)
}

fn harness_with_auth(edit: impl FnOnce(&str) -> String, token: Option<String>) -> Harness {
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
        AdminAuthConfig::new("admin", token),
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
                turn_origin: None,
                wake_notices: None,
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
        workspace: Workspace::Shared,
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
        place: Some("host".into()),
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
        json!({"name": "host", "on": "host", "default": true, "usable": true, "note": null})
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
                place: Some("host".into()),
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
            place: Some("host".into()),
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
                    place: Some("host".into()),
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
            place: Some("cloud".into()),
            approval: None,
        }),
        ..named("", "x")
    };
    assert_eq!(
        error(h.ask(&parent.caller(), outside).await),
        "place \"cloud\" is outside the team frame (allowed: host)"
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
async fn child_preset_carries_the_request_timeout() {
    let h = harness();
    let (outbox, mut inbox) = tokio::sync::mpsc::channel(8);
    h.state.child_hub.register_child("gpu", outbox);
    let hub = h.state.child_hub.clone();
    let remote = tokio::spawn(async move {
        let turn = inbox.recv().await.unwrap();
        assert_eq!(turn.kind, "turn");
        assert_eq!(turn.payload["preset"]["timeout_seconds"], 3600);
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
    let caller = parent.caller();
    let task = h.start(&caller, named("remote", "go")).await.unwrap();
    let result = h
        .state
        .delegation
        .status(&caller, task["task_id"].as_str().unwrap(), Some(WAIT))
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
        h.state.delegation.status(&caller, id, None).await.unwrap(),
        json!({"task_id": id, "status": "running", "conversation_id": key})
    );
    let cancelled = h.state.delegation.cancel(&caller, id).await.unwrap();
    assert_eq!(cancelled["status"], "cancelled");
    // 終了後も結果を保つ。取り消しの再実行も同じ状態を返す。
    assert_eq!(
        h.state.delegation.status(&caller, id, None).await.unwrap()["status"],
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
    assert_eq!(
        h.state
            .delegation
            .status(&caller, quick_id, Some(WAIT))
            .await
            .unwrap()["text"],
        "ok:quick"
    );
    // 他の主体の task は存在しないものとして扱う。
    let other = h.parent("other", false);
    assert_eq!(
        h.state
            .delegation
            .status(&other.caller(), id, None)
            .await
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
async fn sixty_first_start_in_hour_is_refused() {
    let h = harness();
    let parent = h.parent("parent", false);
    for index in 0..60 {
        h.ask(&parent.caller(), named("worker", &format!("n{index}")))
            .await
            .unwrap();
    }
    assert_eq!(
        error(h.ask(&parent.caller(), named("worker", "last")).await),
        "Too many agents were started in the last hour (limit 60)."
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
async fn parent_end_leaves_async_children_running_for_the_next_turn() {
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
    until(|| parent.grant.is_revoked()).await;
    let next = h.parent("parent", false);
    for id in &ids {
        assert_eq!(
            h.state
                .delegation
                .status(&next.caller(), id, None)
                .await
                .unwrap()["status"],
            "running"
        );
        assert_eq!(
            h.state.delegation.cancel(&next.caller(), id).await.unwrap()["status"],
            "cancelled"
        );
    }
    h.until_running(0).await;
    // 新しい grant でも同じ主体の子会話を継続できる。
    let status = h
        .state
        .delegation
        .status(&next.caller(), &ids[0], None)
        .await
        .unwrap();
    let mut resume = named("reader", "resume");
    resume.conversation_id = Some(status["conversation_id"].as_str().unwrap().to_owned());
    assert_eq!(
        h.ask(&next.caller(), resume).await.unwrap()["text"],
        "ok:resume"
    );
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
        h.state.delegation.status(&caller, id, None).await.unwrap()["status"],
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

mod delegation_tail;

mod delegation_b1;

#[tokio::test]
async fn async_child_without_alias_timeout_gets_60_minutes() {
    let h = harness();
    let parent = h.parent("parent", false);
    h.start(&parent.caller(), named("worker", "go"))
        .await
        .unwrap();
    until(|| !h.script.requests().is_empty()).await;
    assert_eq!(h.script.requests()[0].timeout_seconds, 3600);
}

#[tokio::test]
async fn async_child_uses_its_alias_timeout_when_set() {
    let h = harness_with(|yaml| {
        yaml.replace("model: m-worker,", "model: m-worker, timeout_seconds: 120,")
    });
    let parent = h.parent("parent", false);
    h.start(&parent.caller(), named("worker", "go"))
        .await
        .unwrap();
    until(|| !h.script.requests().is_empty()).await;
    assert_eq!(h.script.requests()[0].timeout_seconds, 120);
}

#[tokio::test]
async fn toolset_timeout_minutes_changes_the_default() {
    let h = harness_with(|yaml| {
        yaml.replace(
            "  coding:\n",
            "  coding:\n    background: {timeout_minutes: 10}\n",
        )
    });
    let parent = h.parent("parent", false);
    h.start(&parent.caller(), named("worker", "go"))
        .await
        .unwrap();
    until(|| !h.script.requests().is_empty()).await;
    assert_eq!(h.script.requests()[0].timeout_seconds, 600);
}

#[tokio::test]
async fn sync_child_and_parent_keep_300() {
    use kotoyose_server::turn_start::{TurnStart, start_turn};
    let h = harness();
    let turn = start_turn(
        h.state.clone(),
        TurnStart {
            owner: "admin".into(),
            policy: None,
            conversation_key: "direct-parent".into(),
            body: serde_json::from_value(json!({
                "model": "boss", "messages": [{"role": "user", "content": "parent"}]
            }))
            .unwrap(),
            approvals: false,
            origin: TurnOrigin::Direct,
            default_timeout_seconds: None,
        },
    )
    .await
    .unwrap();
    turn.wait_end().await;
    let parent = h.parent("parent", false);
    h.ask(&parent.caller(), named("worker", "go"))
        .await
        .unwrap();
    assert_eq!(
        h.script
            .requests()
            .iter()
            .map(|req| req.timeout_seconds)
            .collect::<Vec<_>>(),
        [300, 300]
    );
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_child_reports_the_limit() {
    let h = harness();
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    let task = h.start(&caller, named("worker", "deadline")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3601)).await;
    let snapshot = h
        .state
        .delegation
        .status(&caller, task["task_id"].as_str().unwrap(), Some(WAIT))
        .await
        .unwrap();
    assert_eq!(snapshot["status"], "cancelled", "{snapshot}");
    assert!(snapshot["error"].as_str().unwrap().contains("60 minutes"));
}

#[tokio::test(start_paused = true)]
async fn a_preflight_timeout_is_not_reported_as_the_limit() {
    let h = harness();
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    let task = h.start(&caller, named("worker", "silent")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(301)).await;
    let snapshot = h
        .state
        .delegation
        .status(&caller, task["task_id"].as_str().unwrap(), Some(WAIT))
        .await
        .unwrap();
    assert_eq!(snapshot["status"], "failed");
    assert!(!snapshot["error"].as_str().unwrap().contains("minutes"));
}

#[tokio::test]
async fn a_finished_async_child_queues_its_result_for_the_parent() {
    let h = harness();
    let parent = h.parent("notice-parent", false);
    let child = h
        .start(&parent.caller(), named("reader", "finished"))
        .await
        .unwrap();
    h.until_running(0).await;
    assert!(
        h.state
            .delegation
            .take_notices("admin", "other")
            .commit()
            .is_empty()
    );
    let notices = h
        .state
        .delegation
        .take_notices("admin", "notice-parent")
        .commit();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].task_id, child["task_id"]);
    assert_eq!(notices[0].label, "reader");
    assert_eq!(notices[0].text, "ok:finished");
}

#[tokio::test]
async fn owner_cancel_stops_the_agent_without_waking_the_parent() {
    use axum::{body::Body, http::Request};
    use kotoyose_server::turn_start::{StartFailure, TurnStart, try_start_turn};
    use tower::ServiceExt;

    let h = harness();
    let parent = h.parent("owner-stop", false);
    let child = h
        .start(&parent.caller(), named("reader", "hang"))
        .await
        .unwrap();
    let task_id = child["task_id"].as_str().unwrap();
    let start = |origin| TurnStart {
        owner: "admin".into(),
        policy: None,
        conversation_key: "owner-stop".into(),
        body: serde_json::from_value(json!({
            "model": "boss", "messages": [{"role":"user","content":"owner send"}]
        }))
        .unwrap(),
        approvals: false,
        origin,
        default_timeout_seconds: None,
    };
    assert!(matches!(
        try_start_turn(h.state.clone(), start(TurnOrigin::Wake { chain: 1 })).await,
        Err(StartFailure::Busy)
    ));

    let response = kotoyose_server::build_router(h.state.clone())
        .oneshot(
            Request::post(format!(
                "http://localhost/admin/chat/agents/{task_id}/cancel"
            ))
            .header("origin", "http://localhost")
            .header("x-kotoyose-admin", "1")
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["status"], "cancelled");
    assert_eq!(body["error"], "Cancelled by the owner.");
    h.until_running(0).await;
    let record = h
        .state
        .sessions
        .find_delegation(task_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.metadata["cancel_reason"], "Cancelled by the owner.");
    assert!(record.metadata.get("delivered_at").is_none());

    assert!(h.state.turns.cancel(&parent.turn.turn_id));
    parent.turn.wait_end().await;
    assert!(matches!(
        try_start_turn(h.state.clone(), start(TurnOrigin::Wake { chain: 1 })).await,
        Err(StartFailure::NothingToDeliver)
    ));
    assert_eq!(h.state.turns.list("admin").len(), 1);

    let next = try_start_turn(h.state.clone(), start(TurnOrigin::Direct))
        .await
        .unwrap();
    next.wait_end().await;
    let record = h
        .state
        .sessions
        .find_by_id(next.meta.interaction_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        record.metadata["wake_notices"],
        json!([{"task_id":task_id,"agent":"reader","status":"cancelled"}])
    );
    assert!(
        record.metadata["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("<error>Cancelled by the owner.</error>")
    );
}

#[tokio::test]
async fn an_owner_stop_of_the_child_turn_notifies_the_next_send_without_waking() {
    use axum::{body::Body, http::Request};
    use kotoyose_server::turn_start::{StartFailure, TurnStart, try_start_turn};
    use tower::ServiceExt;

    let h = harness();
    let parent = h.parent("child-turn-stop", false);
    let child = h
        .start(&parent.caller(), named("reader", "hang"))
        .await
        .unwrap();
    let task_id = child["task_id"].as_str().unwrap();
    let child_turn = h
        .state
        .turns
        .find_by_conversation("admin", child["conversation_id"].as_str().unwrap())
        .unwrap();
    assert!(
        h.state
            .turns
            .list("admin")
            .iter()
            .all(|turn| turn.turn_id != child_turn.turn_id)
    );
    let start = |origin| TurnStart {
        owner: "admin".into(),
        policy: None,
        conversation_key: "child-turn-stop".into(),
        body: serde_json::from_value(json!({
            "model": "boss", "messages": [{"role":"user","content":"owner send"}]
        }))
        .unwrap(),
        approvals: false,
        origin,
        default_timeout_seconds: None,
    };
    let response = kotoyose_server::build_router(h.state.clone())
        .oneshot(
            Request::post(format!(
                "http://localhost/admin/chat/turns/{}/cancel",
                child_turn.turn_id
            ))
            .header("origin", "http://localhost")
            .header("x-kotoyose-admin", "1")
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 202);
    h.until_running(0).await;
    let record = h
        .state
        .sessions
        .find_delegation(task_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.metadata["cancel_reason"], "Cancelled by the owner.");
    assert!(record.metadata.get("delivered_at").is_none());

    assert!(h.state.turns.cancel(&parent.turn.turn_id));
    parent.turn.wait_end().await;
    assert!(matches!(
        try_start_turn(h.state.clone(), start(TurnOrigin::Wake { chain: 1 })).await,
        Err(StartFailure::NothingToDeliver)
    ));
    let next = try_start_turn(h.state.clone(), start(TurnOrigin::Direct))
        .await
        .unwrap();
    next.wait_end().await;
    let record = h
        .state
        .sessions
        .find_by_id(next.meta.interaction_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        record.metadata["wake_notices"],
        json!([{"task_id":task_id,"agent":"reader","status":"cancelled"}])
    );
    assert!(
        record.metadata["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("<error>Cancelled by the owner.</error>")
    );
}

#[path = "delegation_wake/mod.rs"]
mod delegation_wake;

#[path = "delegation_tail/chat_agents.rs"]
mod chat_agents;
