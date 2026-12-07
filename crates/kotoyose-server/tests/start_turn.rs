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
