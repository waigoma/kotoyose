//! `start_turn` (デタッチ実行の共通入口) と、実行中ターンへの注入・終了待ちを確かめる。
use async_trait::async_trait;
use futures_util::StreamExt;
use kotoyose_domain::{
    Alias, AuthConfig, ClientPolicy, ConfigV2, Connection, DataPolicy, Driver, Placement,
    TurnEvent, delegation::ComposeRequest,
};
use kotoyose_protocol::{ChatCompletionRequest, TurnSelection};
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use kotoyose_server::{
    AdminAuthConfig, AppState,
    turn_start::{DelegatedFrom, TurnOrigin, TurnStart, start_turn},
    turns::{FIRST_EVENT_SEQ, MISSING_TERMINAL, Status, TurnMeta, TurnOutcome},
};
use kotoyose_storage::StoragePool;
use serde_json::json;
use std::{collections::HashMap, sync::Arc, time::Duration};

struct Mock;

#[async_trait]
impl AgentDriver for Mock {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        if req.messages.iter().any(|message| matches!(&message.content, kotoyose_protocol::MessageContent::Text(text) if text == "delay")) {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if req.model == "fail-wake" {
            return Err(RuntimeError::ProviderError("wake failed".into()));
        }
        if req.model == "slow-start" {
            tokio::time::sleep(Duration::from_secs(301)).await;
        }
        Ok(Box::pin(futures_util::stream::iter([
            TurnEvent::TextDelta {
                text: "ok".into(),
                block: None,
            },
            TurnEvent::Usage {
                prompt_tokens: 3,
                completion_tokens: 2,
                cache_read_tokens: 0,
                input_includes_cache: false,
                cache_read_unknown: false,
                cache_write_tokens: 0,
                cost_usd: None,
                context_tokens: None,
                context_window: None,
            },
            TurnEvent::Done {
                runtime_session_id: None,
                finish_reason: "stop".into(),
            },
        ])))
    }
}

fn state() -> Arc<AppState> {
    let mut config = ConfigV2::default();
    config.connections.insert(
        "local".into(),
        Connection {
            driver: Driver::Openai,
            auth: AuthConfig::LocalLlm {
                base_url: "http://localhost:9".into(),
            },
            on: Placement::Local,
            provider: None,
            data_policy: DataPolicy::NoTraining,
            show_quota: false,
        },
    );
    config.aliases.insert(
        "fast".into(),
        Alias {
            connection: "local".into(),
            model: "ok".into(),
            ..Default::default()
        },
    );
    config.clients.insert(
        "caller".into(),
        ClientPolicy {
            aliases: vec!["*".into()],
            places: vec![Placement::Local],
            ..Default::default()
        },
    );
    let drivers: HashMap<String, Arc<dyn AgentDriver>> =
        HashMap::from([("local".into(), Arc::new(Mock) as Arc<dyn AgentDriver>)]);
    AppState::with_drivers(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    )
}

fn body(model: &str) -> ChatCompletionRequest {
    serde_json::from_value(json!({
        "model": model,
        "stream": true,
        "messages": [{"role": "user", "content": "hi"}],
    }))
    .unwrap()
}

fn start(key: &str, origin: TurnOrigin) -> TurnStart {
    TurnStart {
        policy: None,
        owner: "admin".into(),
        conversation_key: key.into(),
        body: body("fast"),
        approvals: false,
        origin,
        default_timeout_seconds: None,
    }
}

fn parent() -> DelegatedFrom {
    DelegatedFrom {
        task_id: "task".into(),
        mode: "async",
        scope: "grant",
        parent_conversation_key: "parent-key".into(),
        parent_turn_id: "parent-turn".into(),
        parent_alias: "boss".into(),
    }
}

#[tokio::test]
async fn start_turn_runs_named_alias_and_wait_end_returns_text() {
    let state = state();
    let turn = start_turn(state.clone(), start("direct", TurnOrigin::Direct))
        .await
        .unwrap();
    assert!(!turn.meta.origin_child);
    let outcome = tokio::time::timeout(Duration::from_secs(5), turn.wait_end())
        .await
        .unwrap();
    assert_eq!(outcome.text, "ok");
    assert!(matches!(outcome.status, Status::Completed));
    assert!(outcome.error.is_none());
    assert_eq!(outcome.usage.unwrap().completion_tokens, 2);
}

#[tokio::test(start_paused = true)]
async fn start_turn_does_not_count_driver_startup_against_preflight() {
    let state = state();
    {
        let mut config = state.config.write().await;
        let alias = config.aliases.get_mut("fast").unwrap();
        alias.model = "slow-start".into();
        alias.timeout_seconds = Some(3600);
    }
    let turn = start_turn(state, start("slow", TurnOrigin::Direct))
        .await
        .unwrap();
    let outcome = turn.wait_end().await;
    assert!(
        matches!(outcome.status, Status::Completed),
        "{:?}",
        outcome.error
    );
    assert_eq!(outcome.text, "ok");
}

#[tokio::test]
async fn start_turn_delegated_records_subagent_metadata_and_hides_from_sidebar() {
    let state = state();
    let turn = start_turn(
        state.clone(),
        start("delegate-abc", TurnOrigin::Delegated(parent())),
    )
    .await
    .unwrap();
    assert!(turn.meta.origin_child);
    tokio::time::timeout(Duration::from_secs(5), turn.wait_end())
        .await
        .unwrap();
    // 記録が終わるまで待つ。退行したときに止まらず失敗するよう、期限を付ける。
    let detail = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let detail = state
                .sessions
                .get_session_detail("delegate-abc", None, None, Some("admin"))
                .await
                .unwrap();
            if detail
                .as_ref()
                .is_some_and(|d| d.interactions.iter().all(|r| r.completed_at.is_some()))
            {
                break detail.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the interaction was recorded");
    let metadata = &detail.interactions[0].metadata;
    assert_eq!(metadata["agent_origin"], "subagent");
    assert_eq!(metadata["parent_conversation_key"], "parent-key");
    assert_eq!(metadata["parent_turn_id"], "parent-turn");
    assert_eq!(metadata["delegated_by"], "boss");
    let shown = state
        .sessions
        .list_sessions(50, 0, None, true, None)
        .await
        .unwrap();
    assert!(shown.iter().any(|s| s.conversation_key == "delegate-abc"));
    let hidden = state
        .sessions
        .list_sessions(50, 0, None, false, None)
        .await
        .unwrap();
    assert!(hidden.iter().all(|s| s.conversation_key != "delegate-abc"));
}

#[tokio::test]
async fn start_turn_compose_requires_admin_policy() {
    let state = state();
    let policy = state.config.read().await.clients["caller"].clone();
    let mut request = start("composed", TurnOrigin::Direct);
    request.policy = Some(policy);
    request.owner = "caller".into();
    request.body.selection = Some(TurnSelection::from(ComposeRequest {
        model: "claude/claude-opus-5-5".into(),
        effort: None,
        toolset: None,
        place: Some("host".into()),
        approval: None,
    }));
    let error = start_turn(state, request).await.err().unwrap();
    assert_eq!(error.status.as_u16(), 422);
}

fn pending_turn(state: &AppState, key: &str) -> Arc<kotoyose_server::turns::LiveTurn> {
    let lease = state.turns.reserve("admin", key).unwrap();
    state.turns.start_reserved(
        TurnMeta {
            owner: "admin".into(),
            conversation_key: key.into(),
            interaction_id: 1,
            model: "fast".into(),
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
    )
}

#[tokio::test]
async fn inject_appends_progress_with_next_seq_and_refuses_terminal() {
    let state = state();
    let turn = pending_turn(&state, "inject");
    let progress = |id: &str| TurnEvent::SubagentProgress {
        mode: None,
        id: id.into(),
        alias: "worker".into(),
        status: "in_progress".into(),
        summary: None,
        conversation_key: Some("delegate-1".into()),
        compose: None,
    };
    assert!(turn.inject(progress("a")));
    assert!(turn.inject(progress("b")));
    assert!(!turn.inject(TurnEvent::Done {
        runtime_session_id: None,
        finish_reason: "stop".into(),
    }));
    assert!(!turn.inject(TurnEvent::Error {
        code: "x".into(),
        message: "y".into(),
        retryable: false,
    }));
    let mut frames = Box::pin(turn.subscribe(-1));
    let first = frames.next().await.unwrap();
    let second = frames.next().await.unwrap();
    assert_eq!(first.0, FIRST_EVENT_SEQ);
    assert_eq!(second.0, FIRST_EVENT_SEQ + 1);
    drop(frames);
    assert!(state.turns.cancel(&turn.turn_id));
    let outcome = turn.wait_end().await;
    assert!(matches!(outcome.status, Status::Failed));
    assert_eq!(outcome.error.as_deref(), Some("turn cancelled"));
    // 終了後の注入は受け付けない。
    assert!(!turn.inject(progress("late")));
}

#[tokio::test]
async fn start_turn_busy_conversation_is_409() {
    let state = state();
    let held = pending_turn(&state, "busy-key");
    let error = start_turn(state.clone(), start("busy-key", TurnOrigin::Direct))
        .await
        .err()
        .unwrap();
    assert_eq!(error.status.as_u16(), 409);
    assert_eq!(
        error.detail,
        "A turn is already running in this conversation."
    );
    assert!(state.turns.cancel(&held.turn_id));
}

#[tokio::test]
async fn start_turn_empty_key_is_422() {
    let error = start_turn(state(), start("", TurnOrigin::Direct))
        .await
        .err()
        .unwrap();
    assert_eq!(error.status.as_u16(), 422);
    assert_eq!(error.detail, "conversation_key is required");
}

#[tokio::test]
async fn start_turn_alias_outside_the_policy_is_403() {
    let state = state();
    let policy = ClientPolicy {
        aliases: vec!["other".into()],
        places: vec![Placement::Local],
        ..Default::default()
    };
    let mut request = start("denied", TurnOrigin::Direct);
    request.policy = Some(policy);
    request.owner = "caller".into();
    let error = start_turn(state, request).await.err().unwrap();
    assert_eq!(error.status.as_u16(), 403);
}

#[test]
fn outcome_keeps_every_usage_field() {
    let outcome = TurnOutcome::from_events([
        TurnEvent::Usage {
            prompt_tokens: 10,
            completion_tokens: 4,
            cache_read_tokens: 6,
            input_includes_cache: true,
            cache_read_unknown: true,
            cache_write_tokens: 2,
            cost_usd: Some(0.5),
            context_tokens: Some(100),
            context_window: Some(1000),
        },
        TurnEvent::Done {
            runtime_session_id: None,
            finish_reason: "stop".into(),
        },
    ]);
    assert!(matches!(outcome.status, Status::Completed));
    assert_eq!(
        serde_json::to_value(outcome.usage.unwrap()).unwrap(),
        json!({
            "prompt_tokens": 10, "completion_tokens": 4, "cache_read_tokens": 6,
            "input_includes_cache": true, "cache_read_unknown": true,
            "cache_write_tokens": 2, "cost_usd": 0.5,
            "context_tokens": 100, "context_window": 1000
        })
    );
}

#[test]
fn outcome_reports_a_missing_terminal_event_explicitly() {
    let outcome = TurnOutcome::from_events([TurnEvent::TextDelta {
        text: "partial".into(),
        block: None,
    }]);
    assert_eq!(outcome.text, "partial");
    assert!(matches!(outcome.status, Status::Failed));
    assert_eq!(outcome.error.as_deref(), Some(MISSING_TERMINAL));
    assert_eq!(MISSING_TERMINAL, "turn ended without a terminal event");
}

async fn queued_child(state: &Arc<AppState>, key: &str) {
    let mut from = parent();
    from.parent_conversation_key = key.into();
    let child = start_turn(state.clone(), start("child", TurnOrigin::Delegated(from)))
        .await
        .unwrap();
    child.wait_end().await;
    enqueue(state, key, "task");
}

fn enqueue(state: &AppState, key: &str, id: &str) {
    state.delegation.notify(
        "admin",
        key,
        kotoyose_server::delegation::Notice {
            task_id: id.into(),
            label: "worker".into(),
            conversation_id: "child".into(),
            status: kotoyose_server::delegation::TaskStatus::Completed,
            text: "child result".into(),
            error: None,
            worktree: None,
            wake: true,
        },
    );
}

async fn metadata(state: &AppState, key: &str) -> serde_json::Value {
    state
        .sessions
        .get_session_detail(key, None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap()
        .interactions[0]
        .metadata
        .clone()
}

#[tokio::test]
async fn an_owner_send_carries_pending_notices() {
    let state = state();
    queued_child(&state, "owner").await;
    let turn = start_turn(state.clone(), start("owner", TurnOrigin::Direct))
        .await
        .unwrap();
    turn.wait_end().await;
    let metadata = metadata(&state, "owner").await;
    assert_eq!(
        metadata["wake_notices"],
        json!([{"task_id":"task","agent":"worker","status":"completed"}])
    );
    assert!(
        metadata["messages"][0]["content"]
            .as_str()
            .unwrap()
            .ends_with("</agent-notification>\n\nhi")
    );
    eventually(|| async {
        state
            .sessions
            .find_delegation("task")
            .await
            .unwrap()
            .unwrap()
            .metadata
            .get("delivered_at")
            .is_some()
    })
    .await;
}

async fn eventually(mut check: impl AsyncFnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while !check().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn notices_survive_a_busy_reservation() {
    let state = state();
    queued_child(&state, "busy").await;
    let lease = state.turns.reserve("admin", "busy").unwrap();
    assert_eq!(
        start_turn(state.clone(), start("busy", TurnOrigin::Direct))
            .await
            .err()
            .unwrap()
            .status
            .as_u16(),
        409
    );
    drop(lease);
    assert_eq!(
        state
            .delegation
            .take_notices("admin", "busy")
            .commit()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_failed_parent_turn_puts_the_notices_back() {
    let state = state();
    queued_child(&state, "failed").await;
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .model = "fail-wake".into();
    start_turn(state.clone(), start("failed", TurnOrigin::Direct))
        .await
        .unwrap()
        .wait_end()
        .await;
    eventually(|| async { metadata(&state, "failed").await.get("wake_error").is_some() }).await;
    assert!(state.delegation.is_held("admin", "failed"));
    assert_eq!(
        state
            .delegation
            .take_notices("admin", "failed")
            .commit()
            .len(),
        1
    );
    assert!(
        metadata(&state, "child")
            .await
            .get("delivered_at")
            .is_none()
    );
}

#[tokio::test]
async fn an_owner_stop_holds_the_notices_without_a_wake_error() {
    let state = state();
    queued_child(&state, "owner-stop").await;
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .model = "slow-start".into();
    let turn = start_turn(state.clone(), start("owner-stop", TurnOrigin::Direct))
        .await
        .unwrap();
    assert!(state.turns.cancel(&turn.turn_id));
    turn.wait_end().await;
    eventually(|| async { state.delegation.is_held("admin", "owner-stop") }).await;
    eventually(|| async { state.turns.reserve("admin", "owner-stop").is_ok() }).await;
    assert_eq!(
        state.delegation.wake_status("admin", "owner-stop"),
        (false, None)
    );
    assert!(
        metadata(&state, "owner-stop")
            .await
            .get("wake_error")
            .is_none()
    );
    assert_eq!(
        state
            .delegation
            .take_notices("admin", "owner-stop")
            .commit()
            .len(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn a_send_that_fails_before_launch_rechecks_the_wake() {
    let state = state();
    send(&state, "recheck").await;
    enqueue(&state, "recheck", "late");
    let mut request = start("recheck", TurnOrigin::Direct);
    request.body.cwd = Some("/not-an-allowed-test-directory".into());
    assert_eq!(
        start_turn(state.clone(), request)
            .await
            .err()
            .unwrap()
            .status
            .as_u16(),
        403
    );
    wait_for_chain(&state, "recheck", 1).await;
    assert_eq!(
        latest_metadata(&state, "recheck").await["wake_notices"][0]["task_id"],
        "late"
    );
}

#[tokio::test]
async fn an_admit_failure_after_taking_restores_the_notices() {
    let state = state();
    queued_child(&state, "invalid").await;
    let mut request = start("invalid", TurnOrigin::Direct);
    request.body.cwd = Some("/not-an-allowed-test-directory".into());
    assert_eq!(
        start_turn(state.clone(), request)
            .await
            .err()
            .unwrap()
            .status
            .as_u16(),
        403
    );
    assert_eq!(
        state
            .delegation
            .take_notices("admin", "invalid")
            .commit()
            .len(),
        1
    );
    assert!(!state.delegation.is_held("admin", "invalid"));
    assert!(
        state
            .sessions
            .get_session_detail("invalid", None, None, Some("admin"))
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_stopped_turn_without_notices_records_no_wake_error() {
    let state = state();
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .model = "slow-start".into();
    let turn = start_turn(state.clone(), start("stopped", TurnOrigin::Direct))
        .await
        .unwrap();
    assert!(state.turns.cancel(&turn.turn_id));
    turn.wait_end().await;
    tokio::task::yield_now().await;
    eventually(|| async { state.turns.reserve("admin", "stopped").is_ok() }).await;
    assert!(
        metadata(&state, "stopped")
            .await
            .get("wake_error")
            .is_none()
    );
    assert!(!state.delegation.is_held("admin", "stopped"));
}

#[tokio::test]
async fn a_send_and_a_wake_never_deliver_twice() {
    let state = state();
    queued_child(&state, "race").await;
    let (direct, wake) = tokio::join!(
        start_turn(state.clone(), start("race", TurnOrigin::Direct)),
        start_turn(state.clone(), start("race", TurnOrigin::Wake { chain: 1 })),
    );
    for turn in [direct, wake].into_iter().flatten() {
        turn.wait_end().await;
    }
    let detail = state
        .sessions
        .get_session_detail("race", None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        detail
            .interactions
            .iter()
            .filter(|row| row.metadata.get("wake_notices").is_some())
            .count(),
        1
    );
}

#[tokio::test]
async fn status_after_the_end_suppresses_the_notice() {
    use kotoyose_server::delegation::{Caller, GrantSpec};
    let state = state();
    queued_child(&state, "status").await;
    let grant = state
        .delegation
        .issue(GrantSpec {
            owner: "admin".into(),
            policy: None,
            parent_alias: "boss".into(),
            parent_conversation_key: "status".into(),
            approvals: false,
            parent_compose: None,
            origin: TurnOrigin::Direct,
        })
        .unwrap();
    let status = state
        .delegation
        .status(&Caller::Grant(grant), "task", None)
        .await
        .unwrap();
    assert_eq!(status["status"], "completed");
    assert!(
        state
            .delegation
            .take_notices("admin", "status")
            .commit()
            .is_empty()
    );
    assert!(
        metadata(&state, "child")
            .await
            .get("delivered_at")
            .is_some()
    );
}

#[tokio::test]
async fn a_wake_does_not_overwrite_session_settings() {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let state = state();
    start_turn(state.clone(), start("settings", TurnOrigin::Direct))
        .await
        .unwrap()
        .wait_end()
        .await;
    eventually(|| async { state.turns.reserve("admin", "settings").is_ok() }).await;
    queued_child(&state, "settings").await;
    let response = kotoyose_server::build_router(state.clone())
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("http://localhost/admin/sessions/settings")
                .header("authorization", "Basic YWRtaW46dGVzdA==")
                .header("origin", "http://localhost")
                .header("x-kotoyose-admin", "1")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"conversation_key":"settings","reasoning_effort":"high"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let mut wake = start("settings", TurnOrigin::Wake { chain: 1 });
    wake.body.reasoning_effort = Some("low".into());
    wake.body.messages.clear();
    start_turn(state.clone(), wake)
        .await
        .unwrap()
        .wait_end()
        .await;
    let turn = state
        .sessions
        .get_session_detail("settings", None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap();
    let wake = turn
        .interactions
        .iter()
        .find(|row| row.metadata["turn_origin"] == "wake")
        .unwrap();
    assert_eq!(wake.metadata["wake_chain"], 1);
    assert!(
        wake.metadata["messages"][0]["content"]
            .as_str()
            .unwrap()
            .starts_with("<agent-notification>")
    );
    assert_eq!(
        state
            .sessions
            .get_session_settings("settings")
            .await
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
}

#[tokio::test]
async fn a_failed_parent_does_not_hold_when_all_notices_were_suppressed() {
    let state = state();
    queued_child(&state, "suppressed").await;
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .model = "slow-start".into();
    let turn = start_turn(state.clone(), start("suppressed", TurnOrigin::Direct))
        .await
        .unwrap();
    state.delegation.suppress("task").await;
    assert!(state.turns.cancel(&turn.turn_id));
    turn.wait_end().await;
    // 通知を載せたターンの予約は、失敗時の再投入判定が済むまで保持される。
    eventually(|| async { state.turns.reserve("admin", "suppressed").is_ok() }).await;
    assert!(!state.delegation.is_held("admin", "suppressed"));
    assert!(
        metadata(&state, "suppressed")
            .await
            .get("wake_error")
            .is_none()
    );
    assert!(
        state
            .delegation
            .take_notices("admin", "suppressed")
            .commit()
            .is_empty()
    );
}

#[tokio::test(start_paused = true)]
async fn a_busy_parent_is_woken_after_its_turn() {
    let state = state();
    let mut direct = start("automatic", TurnOrigin::Direct);
    direct.body.messages[0].content = kotoyose_protocol::MessageContent::Text("delay".into());
    let turn = start_turn(state.clone(), direct).await.unwrap();
    queued_child(&state, "automatic").await;
    state.delegation.try_wake(&state, "admin", "automatic");
    assert!(state.turns.reserve("admin", "automatic").is_err());
    turn.wait_end().await;
    eventually(|| async {
        state
            .sessions
            .latest_parent_turn("admin", "automatic")
            .await
            .unwrap()
            .is_some_and(|row| row.metadata["wake_chain"] == 1)
    })
    .await;
}

async fn latest_metadata(state: &AppState, key: &str) -> serde_json::Value {
    state
        .sessions
        .latest_parent_turn("admin", key)
        .await
        .unwrap()
        .unwrap()
        .metadata
}

async fn wait_for_chain(state: &AppState, key: &str, chain: u32) {
    eventually(|| async {
        state
            .sessions
            .latest_parent_turn("admin", key)
            .await
            .unwrap()
            .is_some_and(|row| row.metadata["wake_chain"] == chain)
            && state.turns.reserve("admin", key).is_ok()
    })
    .await;
}

async fn send(state: &Arc<AppState>, key: &str) {
    start_turn(state.clone(), start(key, TurnOrigin::Direct))
        .await
        .unwrap()
        .wait_end()
        .await;
    eventually(|| async { state.turns.reserve("admin", key).is_ok() }).await;
}

#[tokio::test]
async fn agents_finishing_together_share_one_wake() {
    let state = state();
    let key = "batch";
    send(&state, key).await;
    for id in ["first", "second"] {
        enqueue(&state, key, id);
        state.delegation.try_wake(&state, "admin", key);
    }
    wait_for_chain(&state, key, 1).await;
    let row = state
        .sessions
        .latest_parent_turn("admin", key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.metadata["wake_notices"].as_array().unwrap().len(), 2);
    let detail = state
        .sessions
        .get_session_detail(key, None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.interactions.len(), 2);
}

#[tokio::test]
async fn automatic_wake_does_not_launch_while_draining() {
    let state = state();
    let key = "draining-wake";
    send(&state, key).await;
    enqueue(&state, key, "completed-child");
    state.work.drain(true);
    assert!(state.delegation.try_wake(&state, "admin", key).is_none());
    assert!(state.turns.reserve("admin", key).is_ok());
    assert_eq!(state.delegation.wake_status("admin", key), (false, None));

    state.work.drain(false);
    state
        .delegation
        .try_wake(&state, "admin", key)
        .unwrap()
        .await
        .unwrap();
    wait_for_chain(&state, key, 1).await;
}

#[tokio::test]
async fn the_chain_stops_at_the_limit() {
    let state = state();
    let key = "limit";
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .background = Some(kotoyose_domain::BackgroundSettings {
        auto_wake: 2,
        ..Default::default()
    });
    send(&state, key).await;
    for chain in 1..=2 {
        enqueue(&state, key, &format!("task-{chain}"));
        state.delegation.try_wake(&state, "admin", key);
        wait_for_chain(&state, key, chain).await;
    }
    enqueue(&state, key, "third");
    state.delegation.try_wake(&state, "admin", key);
    eventually(|| async { state.delegation.wake_status("admin", key).0 }).await;
    send(&state, key).await;
    assert_eq!(state.delegation.wake_status("admin", key), (false, None));
    assert_eq!(
        latest_metadata(&state, key).await["wake_notices"][0]["task_id"],
        "third"
    );
    enqueue(&state, key, "fourth");
    state.delegation.try_wake(&state, "admin", key);
    wait_for_chain(&state, key, 1).await;
}

#[tokio::test]
async fn auto_wake_zero_never_wakes() {
    let state = state();
    let key = "disabled";
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .background = Some(kotoyose_domain::BackgroundSettings {
        auto_wake: 0,
        ..Default::default()
    });
    send(&state, key).await;
    enqueue(&state, key, "disabled-task");
    state
        .delegation
        .try_wake(&state, "admin", key)
        .unwrap()
        .await
        .unwrap();
    assert!(
        latest_metadata(&state, key)
            .await
            .get("turn_origin")
            .is_none()
    );
    send(&state, key).await;
    assert_eq!(
        latest_metadata(&state, key).await["wake_notices"][0]["task_id"],
        "disabled-task"
    );
}

#[tokio::test]
async fn a_wake_that_cannot_start_keeps_the_notices() {
    let state = state();
    let key = "removed";
    send(&state, key).await;
    state.config.write().await.aliases.remove("fast");
    enqueue(&state, key, "retained");
    state.delegation.try_wake(&state, "admin", key);
    eventually(|| async { state.delegation.wake_status("admin", key).1.is_some() }).await;
    assert_eq!(
        state.delegation.take_notices("admin", key).commit()[0].task_id,
        "retained"
    );
}

#[tokio::test]
async fn losing_the_race_to_a_send_is_not_an_error() {
    let state = state();
    let key = "race";
    send(&state, key).await;
    enqueue(&state, key, "racing");
    let reservation = state.turns.reserve("admin", key).unwrap();
    state
        .delegation
        .try_wake(&state, "admin", key)
        .unwrap()
        .await
        .unwrap();
    assert_eq!(state.delegation.wake_status("admin", key), (false, None));
    drop(reservation);
    send(&state, key).await;
    assert_eq!(state.delegation.wake_status("admin", key), (false, None));
    assert_eq!(
        latest_metadata(&state, key).await["wake_notices"][0]["task_id"],
        "racing"
    );
    let empty_wake = kotoyose_server::turn_start::try_start_turn(
        state.clone(),
        start(key, TurnOrigin::Wake { chain: 1 }),
    )
    .await;
    assert!(matches!(
        empty_wake,
        Err(kotoyose_server::turn_start::StartFailure::NothingToDeliver)
    ));
    assert_eq!(state.delegation.wake_status("admin", key), (false, None));
}

#[tokio::test]
async fn a_failed_wake_turn_does_not_retry() {
    let state = state();
    let key = "failed-wake";
    send(&state, key).await;
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .model = "fail-wake".into();
    enqueue(&state, key, "retry-on-send");
    state.delegation.try_wake(&state, "admin", key);
    eventually(|| async { state.delegation.wake_status("admin", key).1.is_some() }).await;
    assert!(state.delegation.is_held("admin", key));
    wait_for_chain(&state, key, 1).await;
    enqueue(&state, key, "later");
    assert!(state.delegation.try_wake(&state, "admin", key).is_none());
    let detail = state
        .sessions
        .get_session_detail(key, None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        detail
            .interactions
            .iter()
            .filter(|row| row.metadata["turn_origin"] == "wake")
            .count(),
        1
    );
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .model = "ok".into();
    send(&state, key).await;
    assert_eq!(
        latest_metadata(&state, key).await["wake_notices"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(!state.delegation.is_held("admin", key));
}

async fn recovery_child(state: &AppState, key: &str, id: Option<&str>, days: i64, restart: bool) {
    let mut metadata = json!({
        "agent_origin": "subagent",
        "parent_conversation_key": key,
        "delegation_scope": "grant",
        "delegation_mode": "async",
    });
    if let Some(id) = id {
        metadata["delegation_task_id"] = json!(id);
    }
    let interaction = state
        .sessions
        .record_received(kotoyose_storage::InteractionRecord {
            api_key_name: Some("admin".into()),
            conversation_key: Some("recovered-child".into()),
            model: "worker".into(),
            received_at: chrono::Utc::now() - chrono::Duration::days(days),
            metadata,
            ..Default::default()
        })
        .await
        .unwrap();
    if restart {
        state
            .sessions
            .fail_stale_in_progress(chrono::Utc::now(), kotoyose_storage::RESTART_REASON)
            .await
            .unwrap();
    } else {
        state
            .sessions
            .record_completed(interaction, "child result", None, None)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn startup_wakes_undelivered_children_once() {
    let state = state();
    let key = "recover-batch";
    send(&state, key).await;
    for id in ["one", "two"] {
        recovery_child(&state, key, Some(id), 0, false).await;
    }
    kotoyose_server::delegation::recover(state.clone()).await;
    wait_for_chain(&state, key, 1).await;
    assert_eq!(
        latest_metadata(&state, key).await["wake_notices"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    for id in ["one", "two"] {
        let row = state.sessions.find_delegation(id).await.unwrap().unwrap();
        assert!(row.metadata.get("delivered_at").is_some(), "{id}");
    }
    kotoyose_server::delegation::recover(state.clone()).await;
    assert_eq!(latest_metadata(&state, key).await["wake_chain"], 1);
}

#[tokio::test]
async fn startup_ignores_records_without_task_id() {
    let state = state();
    send(&state, "legacy").await;
    recovery_child(&state, "legacy", None, 0, false).await;
    kotoyose_server::delegation::recover(state.clone()).await;
    assert!(latest_metadata(&state, "legacy").await["wake_chain"].is_null());
}

#[tokio::test]
async fn startup_ignores_records_older_than_7_days() {
    let state = state();
    send(&state, "old").await;
    recovery_child(&state, "old", Some("old-task"), 8, false).await;
    kotoyose_server::delegation::recover(state.clone()).await;
    assert!(latest_metadata(&state, "old").await["wake_chain"].is_null());
}

#[tokio::test]
async fn restart_resumes_the_chain_count() {
    let state = state();
    let key = "recover-chain";
    send(&state, key).await;
    let row = state
        .sessions
        .latest_parent_turn("admin", key)
        .await
        .unwrap()
        .unwrap();
    state
        .sessions
        .merge_interaction_metadata(row.id, &json!({"turn_origin":"wake","wake_chain":29}))
        .await
        .unwrap();
    recovery_child(&state, key, Some("last"), 0, false).await;
    kotoyose_server::delegation::recover(state.clone()).await;
    wait_for_chain(&state, key, 30).await;
    recovery_child(&state, key, Some("over-limit"), 0, false).await;
    kotoyose_server::delegation::recover(state.clone()).await;
    assert!(state.delegation.wake_status("admin", key).0);
    assert_eq!(latest_metadata(&state, key).await["wake_chain"], 30);
}

#[tokio::test(start_paused = true)]
async fn recovery_waits_for_the_child_without_blocking_host_conversations() {
    let state = state();
    let host = "host-parent";
    send(&state, host).await;
    recovery_child(&state, host, Some("host-task"), 0, false).await;
    let mut remote = state.config.read().await.aliases["fast"].clone();
    remote.place = kotoyose_domain::Placement::Child("offline".into());
    state
        .config
        .write()
        .await
        .aliases
        .insert("remote".into(), remote);
    for key in ["child-a", "child-b", "child-c", "child-d"] {
        send(&state, key).await;
        let row = state
            .sessions
            .latest_parent_turn("admin", key)
            .await
            .unwrap()
            .unwrap();
        let mut settings = row.metadata["turn_settings"].clone();
        settings["model"] = json!("remote");
        state
            .sessions
            .merge_interaction_metadata(row.id, &json!({"turn_settings":settings}))
            .await
            .unwrap();
        recovery_child(&state, key, Some(key), 0, false).await;
    }
    let recovery = tokio::spawn(kotoyose_server::delegation::recover(state.clone()));
    wait_for_chain(&state, host, 1).await;
    assert!(!recovery.is_finished());
    send(&state, "child-a").await;
    assert_eq!(
        latest_metadata(&state, "child-a").await["wake_notices"][0]["task_id"],
        "child-a"
    );
    recovery.await.unwrap();
    assert_eq!(
        state.delegation.wake_status("admin", "child-a"),
        (false, None)
    );
    assert!(latest_metadata(&state, "child-a").await["wake_chain"].is_null());
    for key in ["child-b", "child-c", "child-d"] {
        assert!(
            state
                .delegation
                .wake_status("admin", key)
                .1
                .unwrap()
                .contains("10 minutes")
        );
        assert_eq!(
            state.delegation.take_notices("admin", key).commit().len(),
            1
        );
    }
}

#[tokio::test]
async fn startup_reports_a_restart_as_cancelled() {
    let state = state();
    let key = "restart-error";
    send(&state, key).await;
    recovery_child(&state, key, Some("interrupted"), 0, true).await;
    kotoyose_server::delegation::recover(state.clone()).await;
    wait_for_chain(&state, key, 1).await;
    assert_eq!(
        latest_metadata(&state, key).await["wake_notices"][0]["status"],
        "cancelled"
    );
    let detail = state
        .sessions
        .get_session_detail(key, None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap();
    let wake = detail
        .interactions
        .iter()
        .find(|row| row.metadata["turn_origin"] == "wake")
        .unwrap();
    assert!(
        wake.prompt
            .contains(&kotoyose_server::delegation::CancelReason::HostRestart.text())
    );
    assert!(wake.prompt.ends_with("</agent-notification>"));
}

#[tokio::test(start_paused = true)]
async fn a_fifth_host_conversation_keeps_its_notice_for_the_owner() {
    let state = state();
    let keys = ["host-a", "host-b", "host-c", "host-d", "host-e"];
    for key in keys {
        send(&state, key).await;
        recovery_child(&state, key, Some(key), 0, false).await;
    }
    // 先頭の 4 ターンを実行中に保ち、5 件目の予約を管理者が先に取る。
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .model = "slow-start".into();
    let reservation = state.turns.reserve("admin", "host-e").unwrap();
    let recovery = tokio::spawn(kotoyose_server::delegation::recover(state.clone()));
    eventually(|| async {
        for key in &keys[..4] {
            if latest_metadata(&state, key).await["wake_chain"] != 1 {
                return false;
            }
        }
        true
    })
    .await;
    // 5 件目の起床試行にも予約を保持したまま、4 件の起床を完了させる。
    recovery.await.unwrap();
    drop(reservation);
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .model = "ok".into();
    send(&state, "host-e").await;
    assert_eq!(
        latest_metadata(&state, "host-e").await["wake_notices"][0]["task_id"],
        "host-e"
    );
}
