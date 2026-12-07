//! Child 経由の turn で、Host が alias の承認方針を適用する経路の検証。
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use futures_util::StreamExt;
use http_body_util::BodyExt;
use kotoyose_domain::{
    Alias, ApprovalDecision, ApprovalMode, AuthConfig, ConfigV2, Connection, DataPolicy, Driver,
    Placement, Surface, TurnEvent,
    approval::{ApprovalPolicy, PresetId, TurnApproval},
};
use kotoyose_protocol::{Frame, TurnStartRequest};
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnApprovals, TurnRequest, TurnStream};
use kotoyose_server::{AdminAuthConfig, AppState, ChildHub, build_router};
use kotoyose_storage::StoragePool;
use serde_json::json;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tower::ServiceExt;

const WAIT: Duration = Duration::from_secs(2);

fn policy_of(id: PresetId) -> TurnApproval {
    TurnApproval::Policy(ApprovalPolicy::preset(id))
}

fn start_request() -> TurnStartRequest {
    serde_json::from_value(json!({"alias":"remote","prompt":"hi"})).unwrap()
}

fn permission_frame(stream: u64, request_id: &str, kind: &str) -> Frame {
    Frame {
        stream,
        kind: "permission_request".into(),
        payload: json!({"type":"permission_request","request_id":request_id,
            "tool_call_id":"tool","title":kind,"tool_kind":kind}),
    }
}

fn result_frame(stream: u64) -> Frame {
    Frame {
        stream,
        kind: "result".into(),
        payload: json!({"text":"","finish_reason":"stop"}),
    }
}

async fn reply(rx: &mut mpsc::Receiver<Frame>) -> Frame {
    let frame = tokio::time::timeout(WAIT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(frame.kind, "permission_response");
    frame
}

/// stream は読まれて初めて中継を進めるため、別 task で読み続けて受信側へ流す。
fn pump(mut stream: TurnStream) -> mpsc::Receiver<TurnEvent> {
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(async move {
        while let Some(event) = stream.next().await {
            if tx.send(event).await.is_err() {
                break;
            }
        }
    });
    rx
}

struct Relay {
    hub: Arc<ChildHub>,
    rx: mpsc::Receiver<Frame>,
    stream: u64,
    events: mpsc::Receiver<TurnEvent>,
    registry: Arc<kotoyose_runtime::ApprovalRegistry>,
    approvals: Arc<TurnApprovals>,
}

async fn relay(approval: TurnApproval, session_grants: bool) -> Relay {
    let hub = Arc::new(ChildHub::default());
    let (tx, mut rx) = mpsc::channel(16);
    hub.register_child("child", tx);
    let registry = Arc::new(kotoyose_runtime::ApprovalRegistry::new(WAIT));
    let mut turn = TurnApprovals::new(registry.clone(), "owner");
    if !session_grants {
        turn = turn.without_session_grants();
    }
    let approvals = Arc::new(turn);
    let events = pump(
        hub.dispatch_turn_with_approvals(
            "child",
            start_request(),
            Some(approvals.clone()),
            approval,
        )
        .await
        .unwrap(),
    );
    let stream = rx.recv().await.unwrap().stream;
    Relay {
        hub,
        rx,
        stream,
        events,
        registry,
        approvals,
    }
}

impl Relay {
    async fn ask(&self, request_id: &str, kind: &str) {
        self.hub
            .handle_incoming_frame("child", permission_frame(self.stream, request_id, kind))
            .await
            .unwrap();
    }
    /// 次に Host が surface したイベントの request_id を返す。
    async fn surfaced(&mut self) -> String {
        match tokio::time::timeout(WAIT, self.events.recv()).await {
            Ok(Some(TurnEvent::PermissionRequest { request_id, .. })) => request_id,
            other => panic!("expected a surfaced permission request: {other:?}"),
        }
    }
    /// 終端まで読み、surface されたイベントが無かったことを確かめる。
    async fn finish_without_events(mut self) {
        self.hub
            .handle_incoming_frame("child", result_frame(self.stream))
            .await
            .unwrap();
        match tokio::time::timeout(WAIT, self.events.recv()).await {
            Ok(Some(TurnEvent::Done { .. })) => {}
            other => panic!("unexpected event before done: {other:?}"),
        }
    }
}

#[tokio::test]
async fn child_relay_applies_rules_and_maps_session_grant() {
    let mut relay = relay(policy_of(PresetId::EditAutoAsk), true).await;
    // Allow のセルは Host が allow_once で答え、イベントは出ない。
    relay.ask("c1", "read").await;
    let answer = reply(&mut relay.rx).await;
    assert_eq!(answer.payload["request_id"], "c1");
    assert_eq!(answer.payload["decision"], "allow_once");
    // Ask のセルは surface される。
    relay.ask("c2", "execute").await;
    let id = relay.surfaced().await;
    assert!(
        relay
            .registry
            .decide("owner", &id, ApprovalDecision::AllowForSession)
    );
    // Child へは allow_for_session を送らず allow_once に変える。
    let answer = reply(&mut relay.rx).await;
    assert_eq!(answer.payload["request_id"], "c2");
    assert_eq!(answer.payload["decision"], "allow_once");
    // 同じ分類の次の要求は、許可済みとしてイベント無しで答える。
    relay.ask("c3", "execute").await;
    let answer = reply(&mut relay.rx).await;
    assert_eq!(answer.payload["request_id"], "c3");
    assert_eq!(answer.payload["decision"], "allow_once");
    // 別の分類 (other) の許可にはならない。
    relay.ask("c4", "other").await;
    relay.surfaced().await;
    assert!(
        relay
            .approvals
            .granted(kotoyose_domain::approval::ToolClass::Execute)
    );
    assert!(
        !relay
            .approvals
            .granted(kotoyose_domain::approval::ToolClass::Other)
    );
}

#[tokio::test]
async fn child_relay_rejects_deny_cells_without_surfacing() {
    let mut relay = relay(policy_of(PresetId::EditAuto), true).await;
    for (id, kind) in [("d1", "execute"), ("d2", "other")] {
        relay.ask(id, kind).await;
        let answer = reply(&mut relay.rx).await;
        assert_eq!(answer.payload["request_id"], id);
        assert_eq!(answer.payload["decision"], "reject_once");
    }
    relay.ask("a1", "edit").await;
    assert_eq!(reply(&mut relay.rx).await.payload["decision"], "allow_once");
    relay.finish_without_events().await;
}

#[tokio::test]
async fn child_relay_deny_cannot_be_overridden_by_a_grant() {
    let mut relay = relay(policy_of(PresetId::EditAuto), true).await;
    relay
        .approvals
        .grant(kotoyose_domain::approval::ToolClass::Execute);
    relay.ask("d1", "execute").await;
    assert_eq!(
        reply(&mut relay.rx).await.payload["decision"],
        "reject_once"
    );
    relay.finish_without_events().await;
}

#[tokio::test]
async fn legacy_child_relay_never_sends_allow_for_session() {
    let legacy = TurnApproval::Legacy {
        surface: Surface::Write,
        approval: ApprovalMode::Client,
    };
    let mut relay = relay(legacy, false).await;
    relay.ask("l1", "execute").await;
    let id = relay.surfaced().await;
    // admin 経路は 422 で止めるが、registry に直接届いても Child へ流さない。
    relay
        .registry
        .decide("owner", &id, ApprovalDecision::AllowForSession);
    let answer = reply(&mut relay.rx).await;
    assert_eq!(answer.payload["decision"], "allow_once");
    // 旧 alias は許可を記録せず、次の要求も surface される。
    relay.ask("l2", "execute").await;
    relay.surfaced().await;
    assert!(
        !relay
            .approvals
            .granted(kotoyose_domain::approval::ToolClass::Execute)
    );
}

#[tokio::test]
async fn child_relay_without_channel_rejects_ask_but_answers_allow() {
    let hub = Arc::new(ChildHub::default());
    let (tx, mut rx) = mpsc::channel(16);
    hub.register_child("child", tx);
    let mut events = pump(
        hub.dispatch_turn_with_approvals(
            "child",
            start_request(),
            None,
            policy_of(PresetId::EditAutoAsk),
        )
        .await
        .unwrap(),
    );
    let stream = rx.recv().await.unwrap().stream;
    for (id, kind, decision) in [
        ("n1", "read", "allow_once"),
        ("n2", "execute", "reject_once"),
    ] {
        hub.handle_incoming_frame("child", permission_frame(stream, id, kind))
            .await
            .unwrap();
        assert_eq!(reply(&mut rx).await.payload["decision"], decision);
    }
    hub.handle_incoming_frame("child", result_frame(stream))
        .await
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(WAIT, events.recv()).await,
        Ok(Some(TurnEvent::Done { .. }))
    ));
}

// ---- route 経由 ----

struct Capture(std::sync::Mutex<Vec<TurnRequest>>);
#[async_trait]
impl AgentDriver for Capture {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        self.0.lock().unwrap().push(req);
        Ok(Box::pin(futures_util::stream::iter([TurnEvent::Done {
            runtime_session_id: None,
            finish_reason: "stop".into(),
        }])))
    }
}

fn config(driver: Driver, place: Placement, data_policy: DataPolicy, preset: PresetId) -> ConfigV2 {
    let mut config = ConfigV2::default();
    config.connections.insert(
        "conn".into(),
        Connection {
            driver,
            auth: AuthConfig::LocalLlm {
                base_url: "http://localhost:9".into(),
            },
            on: place.clone(),
            provider: None,
            data_policy,
            show_quota: false,
        },
    );
    config.aliases.insert(
        "remote".into(),
        Alias {
            connection: "conn".into(),
            model: "m".into(),
            place,
            surface: Surface::Full,
            approval_preset: Some(preset),
            ..Default::default()
        },
    );
    config
}

fn app_with(
    config: ConfigV2,
    drivers: HashMap<String, Arc<dyn AgentDriver>>,
) -> (Router, Arc<AppState>) {
    app_with_storage(config, drivers, StoragePool::memory())
}

fn app_with_storage(
    config: ConfigV2,
    drivers: HashMap<String, Arc<dyn AgentDriver>>,
    storage: StoragePool,
) -> (Router, Arc<AppState>) {
    let state = AppState::with_drivers(
        config,
        None,
        storage,
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    );
    (build_router(state.clone()), state)
}

fn admin_chat() -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("http://localhost/admin/chat/completions")
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json")
        .header("x-conversation-key", "conversation")
        .header("x-kotoyose-events", "1")
        .header("x-kotoyose-approvals", "1")
        .body(Body::from(
            json!({"model":"remote","stream":true,"messages":[{"role":"user","content":"hi"}]})
                .to_string(),
        ))
        .unwrap()
}

#[tokio::test]
async fn preset_alias_on_child_enforces_deny_without_surfacing() {
    assert_child_turn_metrics(StoragePool::memory(), "child-metrics").await;
}

#[tokio::test]
async fn child_machine_turn_metrics_are_persisted_in_postgres() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    kotoyose_storage::init_schema(&pool).await.unwrap();
    let key = format!("child-metrics-{}", uuid::Uuid::new_v4());
    assert_child_turn_metrics(pool.clone().into(), &key).await;
    sqlx::query("DELETE FROM kotoyose.interactions WHERE conversation_key=$1")
        .bind(key)
        .execute(&pool)
        .await
        .unwrap();
}

async fn assert_child_turn_metrics(storage: StoragePool, conversation_key: &str) {
    let config = config(
        Driver::Openai,
        Placement::Child("child".into()),
        DataPolicy::NoTraining,
        PresetId::EditAuto,
    );
    let (app, state) = app_with_storage(config, HashMap::new(), storage);
    let (tx, mut rx) = mpsc::channel(8);
    state.child_hub.register_child("child", tx);
    let hub = state.child_hub.clone();
    let child = tokio::spawn(async move {
        let turn = rx.recv().await.unwrap();
        assert_eq!(turn.kind, "turn");
        // Host はルールを Child へ渡す。
        assert_eq!(
            turn.payload["preset"]["approval_policy"],
            serde_json::to_value(ApprovalPolicy::preset(PresetId::EditAuto)).unwrap()
        );
        hub.handle_incoming_frame("child", permission_frame(turn.stream, "x1", "execute"))
            .await
            .unwrap();
        let answer = reply(&mut rx).await;
        assert_eq!(answer.payload["decision"], "reject_once");
        hub.handle_incoming_frame(
            "child",
            Frame {
                stream: turn.stream,
                kind: "delta".into(),
                payload: json!({"text":"abcde"}),
            },
        )
        .await
        .unwrap();
        hub.handle_incoming_frame("child", result_frame(turn.stream))
            .await
            .unwrap();
    });
    let mut request = admin_chat();
    request
        .headers_mut()
        .insert("x-conversation-key", conversation_key.parse().unwrap());
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8_lossy(&body);
    assert!(!body.contains("request_id"), "{body}");
    assert!(!body.contains("tool_kind"), "{body}");
    child.await.unwrap();
    let rows = state
        .sessions
        .list_paginated(
            &kotoyose_storage::InteractionListFilter {
                owners: vec!["admin".into()],
                conversation_key: Some(conversation_key.into()),
                ..Default::default()
            },
            10,
            0,
        )
        .await
        .unwrap()
        .0;
    let metrics = rows[0].metrics.as_ref().unwrap();
    assert!(metrics.ttft_ms.is_some());
    assert_eq!(metrics.tokens, Some(2));
    assert_eq!(metrics.estimated, Some(true));
}

#[tokio::test]
async fn data_policy_restricted_preset_alias_stays_read_only() {
    for policy in [DataPolicy::TrainingAllowed, DataPolicy::Unknown] {
        let capture = Arc::new(Capture(Default::default()));
        let drivers = HashMap::from([("conn".to_owned(), capture.clone() as Arc<dyn AgentDriver>)]);
        let config = config(Driver::Claude, Placement::Local, policy, PresetId::Full);
        let (app, _) = app_with(config, drivers);
        let response = app.clone().oneshot(admin_chat()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.into_body().collect().await.unwrap();
        let requests = capture.0.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let req: &TurnRequest = &requests[0];
        assert_eq!(req.approval, policy_of(PresetId::ReadOnly));
        assert_eq!(req.approval.ceiling(), Surface::Read);
        assert!(req.approvals.is_none());
        assert!(req.cwd.is_none() && req.mcps.is_empty());
    }
}

#[tokio::test]
async fn data_policy_restricted_legacy_alias_stays_read_auto() {
    for policy in [DataPolicy::TrainingAllowed, DataPolicy::Unknown] {
        let capture = Arc::new(Capture(Default::default()));
        let drivers = HashMap::from([("conn".to_owned(), capture.clone() as Arc<dyn AgentDriver>)]);
        let mut config = config(Driver::Claude, Placement::Local, policy, PresetId::Full);
        // 旧 alias: プリセットなし、surface は write のまま。
        let alias = config.aliases.get_mut("remote").unwrap();
        alias.approval_preset = None;
        alias.surface = Surface::Write;
        let (app, _) = app_with(config, drivers);
        let response = app.clone().oneshot(admin_chat()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.into_body().collect().await.unwrap();
        let requests = capture.0.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].approval,
            TurnApproval::Legacy {
                surface: Surface::Read,
                approval: ApprovalMode::Auto
            }
        );
        assert!(requests[0].cwd.is_none() && requests[0].mcps.is_empty());
    }
}
