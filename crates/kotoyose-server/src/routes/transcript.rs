//! ターンのイベントを配信と並行して保存する。
use crate::state::AppState;
use futures_util::StreamExt;
use kotoyose_domain::{TurnEvent, turn_metrics::TurnMetrics};
use kotoyose_runtime::TurnStream;
use kotoyose_storage::{
    InteractionEventRow, InteractionRecord, SessionRecord, SessionRepository, StorageError,
};
use serde_json::json;
use std::{
    panic::AssertUnwindSafe,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{sync::mpsc, time::Instant};

const FLUSH_EVENT_COUNT: usize = 25;
const FLUSH_INTERVAL: Duration = Duration::from_millis(250);
const CANCELLED: &str = "turn cancelled or incomplete";
const INCOMPLETE: &str = "runtime stream ended without completion";

enum Write {
    Event(InteractionEventRow),
    Finish(Outcome),
}

enum Outcome {
    Completed {
        text: String,
        tokens: (Option<i32>, Option<i32>),
        runtime_session_id: Option<String>,
    },
    Failed(String, chrono::DateTime<chrono::Utc>),
}

async fn flush(
    sessions: &SessionRepository,
    id: i64,
    events: &mut Vec<InteractionEventRow>,
) -> Result<(), StorageError> {
    for mut event in events.drain(..) {
        event.interaction_id = id;
        sessions.append_event(event).await?;
    }
    Ok(())
}

async fn write_events(
    sessions: &SessionRepository,
    id: i64,
    mut queue: mpsc::UnboundedReceiver<Write>,
    mut next: Option<Write>,
) -> Result<Outcome, StorageError> {
    let mut events = Vec::with_capacity(FLUSH_EVENT_COUNT);
    let mut deadline = Instant::now();
    loop {
        match next {
            Some(Write::Event(event)) => {
                if events.is_empty() {
                    deadline = Instant::now() + FLUSH_INTERVAL;
                }
                events.push(event);
                if events.len() == FLUSH_EVENT_COUNT {
                    flush(sessions, id, &mut events).await?;
                }
            }
            Some(Write::Finish(outcome)) => {
                flush(sessions, id, &mut events).await?;
                return Ok(outcome);
            }
            None => {
                flush(sessions, id, &mut events).await?;
                return Ok(Outcome::Failed(CANCELLED.into(), chrono::Utc::now()));
            }
        }

        if !events.is_empty() {
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(deadline) => {
                    flush(sessions, id, &mut events).await?;
                }
                message = queue.recv() => {
                    next = message;
                    continue;
                }
            }
        }
        next = queue.recv().await;
    }
}

pub(super) struct RecordedRoute {
    pub reference: kotoyose_runtime::TurnReference,
    pub cache_key: String,
    pub provider: Option<String>,
    pub model: String,
    pub target: Option<serde_json::Value>,
}

async fn persist(
    state: &AppState,
    record: InteractionRecord,
    cache_key: String,
    resolved: Option<Arc<OnceLock<RecordedRoute>>>,
    mut queue: mpsc::UnboundedReceiver<Write>,
) -> Result<Option<TurnMetrics>, StorageError> {
    let first = queue.recv().await;
    let id = match record.id {
        0 => state.sessions.record_received(record.clone()).await?,
        id => id,
    };
    let result = async {
        let route = resolved.as_deref().and_then(OnceLock::get);
        let (cache_key, provider, model) = match route {
            Some(route) => {
                if let Some(provider) = &route.provider
                    && (record.provider.as_ref() != Some(provider)
                        || record.model != route.model
                        || route.target.is_some())
                {
                    state
                        .sessions
                        .record_route_with_target(id, provider, &route.model, route.target.as_ref())
                        .await?;
                }
                (
                    route.cache_key.clone(),
                    route.provider.clone(),
                    route.model.clone(),
                )
            }
            None => (cache_key, record.provider, record.model),
        };
        let metrics = match write_events(&state.sessions, id, queue, first).await? {
            Outcome::Completed {
                text,
                tokens,
                runtime_session_id,
            } => {
                if let (Some(runtime), Some(provider)) = (&runtime_session_id, provider) {
                    state
                        .sessions
                        .upsert_session(SessionRecord {
                            conversation_key: cache_key.clone(),
                            claude_session_id: runtime.clone(),
                            runtime_session_id: Some(runtime.clone()),
                            provider,
                            model,
                            metadata: json!({}),
                        })
                        .await?;
                    state.runtime.sessions.insert(cache_key, runtime.clone());
                }
                state
                    .sessions
                    .record_live_completion_with_reference(
                        id,
                        &text,
                        tokens.0,
                        tokens.1,
                        kotoyose_storage::RuntimeCompletion {
                            session_id: runtime_session_id.as_deref(),
                            turn_ref: route
                                .and_then(|route| route.reference.get())
                                .map(String::as_str),
                        },
                    )
                    .await?
            }
            Outcome::Failed(message, finished_at) => {
                state
                    .sessions
                    .record_failed_at(id, &message, finished_at)
                    .await?
            }
        };
        Ok(metrics)
    }
    .await;
    if result.is_err()
        && let Err(error) = state
            .sessions
            .record_failed(id, "turn persistence failed")
            .await
    {
        tracing::error!(%error, "could not mark interaction failed");
    }
    result
}

struct ApprovalOwners {
    state: Arc<AppState>,
    ids: Vec<String>,
}

impl Drop for ApprovalOwners {
    fn drop(&mut self) {
        let mut owners = self.state.approval_owners.lock().expect("approval owners");
        for id in &self.ids {
            owners.remove(id);
        }
    }
}

pub(super) fn record_stream(
    state: Arc<AppState>,
    stream: TurnStream,
    record: InteractionRecord,
    cache_key: String,
    resolved: Option<Arc<OnceLock<RecordedRoute>>>,
    live: Option<Arc<crate::turns::LiveTurn>>,
) -> TurnStream {
    let owner = record.api_key_name.clone();
    // 委譲の進捗など、実行系の外から注入されたイベント。同じ seq で保存して流す。
    // ストリームが最初に poll される前の注入も取りこぼさないよう、ここで結び付ける。
    let (inject, mut injected) = mpsc::unbounded_channel();
    if let Some(turn) = &live {
        turn.set_recorder(inject);
    }
    let (send, queue) = mpsc::unbounded_channel();
    let writer_state = state.clone();
    let writer_live = live.clone();
    // 受信側が順序と最終状態を管理する。body の破棄時は送信側が閉じ、残りを保存する。
    let mut writer = tokio::spawn(async move {
        match persist(&writer_state, record, cache_key, resolved, queue).await {
            Ok(metrics) => {
                if let (Some(turn), Some(metrics)) = (writer_live, metrics) {
                    let _ = turn.metrics.set(metrics);
                }
                Ok(())
            }
            Err(error) => {
                tracing::error!(%error, "turn persistence failed");
                Err(error)
            }
        }
    });
    Box::pin(async_stream::stream! {
        let mut approvals = ApprovalOwners { state, ids: Vec::new() };
        let mut seq = 0..;
        let mut text = String::new();
        let mut tokens = (None, None);
        let mut stream = AssertUnwindSafe(stream).catch_unwind();
        loop {
            let event = tokio::select! {
                biased;
                Some(event) = injected.recv() => event,
                next = stream.next() => match next {
                    Some(next) => next.unwrap_or_else(|_| {
                        tracing::error!("turn execution panicked");
                        crate::turns::internal_error()
                    }),
                    None => break,
                },
            };
            if let TurnEvent::PermissionRequest { request_id, .. } = &event
                && let Some(owner) = &owner
            {
                approvals.state.approval_owners.lock().expect("approval owners")
                    .insert(request_id.clone(), owner.clone());
                approvals.ids.push(request_id.clone());
            }
            let payload = serde_json::to_value(&event).expect("turn event");
            let row = InteractionEventRow {
                id: 0,
                interaction_id: 0,
                seq: seq.next().expect("event sequence"),
                ts: chrono::Utc::now(),
                kind: payload["type"].as_str().expect("turn event type").into(),
                tool_name: payload["name"].as_str().map(str::to_owned),
                summary: None,
                payload: Some(payload),
            };
            if send.send(Write::Event(row)).is_err() {
                break;
            }
            let outcome = match &event {
                TurnEvent::TextDelta { text: delta, .. } => {
                    text.push_str(delta);
                    None
                }
                TurnEvent::Usage { prompt_tokens, completion_tokens, .. } => {
                    tokens = (i32::try_from(*prompt_tokens).ok(), i32::try_from(*completion_tokens).ok());
                    None
                }
                TurnEvent::Done { runtime_session_id, .. } => Some(Outcome::Completed {
                    text: std::mem::take(&mut text),
                    tokens,
                    runtime_session_id: runtime_session_id.clone(),
                }),
                TurnEvent::Error { code, message, .. } => {
                    let stopped_at = live.as_ref().and_then(|turn| turn.stopped_at.get().copied());
                    let finished_at = match code.as_str() {
                        crate::turns::CANCELLED_CODE => stopped_at.unwrap_or_else(chrono::Utc::now),
                        _ => chrono::Utc::now(),
                    };
                    Some(Outcome::Failed(message.clone(), finished_at))
                }

                _ => None,
            };
            if let Some(outcome) = outcome {
                if send.send(Write::Finish(outcome)).is_ok() && matches!((&mut writer).await, Ok(Ok(()))) {
                    yield event;
                    return;
                }
                break;
            }
            yield event;
        }
        // ここでキューが閉じている場合、切断ではなく保存側で失敗している。
        if !send.is_closed()
            && send.send(Write::Finish(Outcome::Failed(INCOMPLETE.into(), chrono::Utc::now()))).is_ok()
            && matches!(writer.await, Ok(Ok(())))
        {
            yield TurnEvent::Error {code:"incomplete_stream".into(),message:INCOMPLETE.into(),retryable:false};
        } else {
            yield TurnEvent::Error {code:"storage_error".into(),message:"turn persistence failed".into(),retryable:false};
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::Stream;
    use kotoyose_storage::StoragePool;

    #[tokio::test]
    async fn incomplete_stream_persists_a_failure_before_reporting_it() {
        let state = AppState::new(
            Default::default(),
            None,
            StoragePool::memory(),
            crate::AdminAuthConfig::new("admin", None),
            None,
        );
        let mut record = InteractionRecord::default();
        record.id = state
            .sessions
            .record_received(record.clone())
            .await
            .unwrap();
        let id = record.id;
        let mut stream = record_stream(
            state.clone(),
            Box::pin(futures_util::stream::empty()),
            record,
            String::new(),
            None,
            None,
        );
        assert!(
            matches!(stream.next().await, Some(TurnEvent::Error { code, .. }) if code == "incomplete_stream")
        );
        let row = state.sessions.find_by_id(id).await.unwrap().unwrap();
        assert_eq!(row.status, "failed");
        assert_eq!(row.error_message.as_deref(), Some(INCOMPLETE));
    }

    #[tokio::test]
    async fn closed_queue_flushes_events_before_cancellation() {
        let sessions = SessionRepository::new(StoragePool::memory());
        let id = sessions
            .record_received(InteractionRecord::default())
            .await
            .unwrap();
        let (send, mut queue) = mpsc::unbounded_channel();
        for seq in 0..2 {
            send.send(Write::Event(InteractionEventRow {
                id: 0,
                interaction_id: 0,
                seq,
                ts: chrono::Utc::now(),
                kind: "text_delta".into(),
                tool_name: None,
                summary: None,
                payload: None,
            }))
            .unwrap();
        }
        drop(send);
        let first = queue.recv().await;
        let outcome = write_events(&sessions, id, queue, first).await.unwrap();
        assert!(matches!(outcome, Outcome::Failed(reason, _) if reason == CANCELLED));
        let rows = sessions.list_events(id).await.unwrap();
        assert_eq!(rows.iter().map(|row| row.seq).collect::<Vec<_>>(), [0, 1]);
        assert!(rows.iter().all(|row| row.interaction_id == id));
    }

    async fn next(live: &mut (impl Stream<Item = (i64, TurnEvent)> + Unpin)) -> TurnEvent {
        tokio::time::timeout(Duration::from_secs(10), live.next())
            .await
            .expect("an event arrives")
            .expect("the turn is still open")
            .1
    }

    fn progress(id: &str, status: &str) -> TurnEvent {
        TurnEvent::SubagentProgress {
            mode: None,
            id: id.into(),
            alias: "helper".into(),
            status: status.into(),
            summary: None,
            conversation_key: Some("child-key".into()),
            compose: None,
        }
    }

    /// `owner` は承認の所有者の記録 (`api_key_name`) になる。
    async fn recorded_parent(
        state: &Arc<AppState>,
        owner: Option<&str>,
    ) -> (
        i64,
        Arc<crate::turns::LiveTurn>,
        mpsc::UnboundedSender<TurnEvent>,
    ) {
        let mut record = InteractionRecord::default();
        record.api_key_name = owner.map(str::to_owned);
        record.id = state
            .sessions
            .record_received(record.clone())
            .await
            .unwrap();
        let id = record.id;
        let (feed, source) = mpsc::unbounded_channel::<TurnEvent>();
        let lease = state.turns.reserve("admin", "parent").unwrap();
        let meta = crate::turns::TurnMeta {
            owner: "admin".into(),
            conversation_key: "parent".into(),
            interaction_id: id,
            model: "m".into(),
            request_id: "r".into(),
            context_breakdown: None,
            requested_pool: None,
            origin_child: false,
            turn_origin: None,
            wake_notices: None,
        };
        let turn = state.turns.start_reserved(meta, lease, {
            let state = state.clone();
            move |_, live| {
                let stream = Box::pin(async_stream::stream! {
                    let mut source = source;
                    while let Some(event) = source.recv().await {
                        yield event;
                    }
                });
                record_stream(state, stream, record, String::new(), None, Some(live))
            }
        });
        // build は生成した task で走るので、記録側の結び付けを待つ。
        tokio::time::timeout(Duration::from_secs(10), async {
            while !turn.is_recording() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the recorder is bound");
        (id, turn, feed)
    }

    #[tokio::test]
    async fn injected_progress_is_stored_in_order_with_the_parents_own_events() {
        let state = AppState::new(
            Default::default(),
            None,
            StoragePool::memory(),
            crate::AdminAuthConfig::new("admin", None),
            None,
        );
        let (id, turn, feed) = recorded_parent(&state, None).await;
        let mut live = Box::pin(turn.subscribe(-1));
        feed.send(TurnEvent::TextDelta {
            text: "a".into(),
            block: None,
        })
        .unwrap();
        // 記録側が流すまで待つ。注入は親の自前のイベントの後ろに並ぶ。
        assert!(matches!(next(&mut live).await, TurnEvent::TextDelta { .. }));
        assert!(turn.inject(progress("delegate:child-key", "in_progress")));
        assert!(matches!(
            next(&mut live).await,
            TurnEvent::SubagentProgress { .. }
        ));
        assert!(turn.inject(progress("delegate:child-key", "completed")));
        assert!(matches!(
            next(&mut live).await,
            TurnEvent::SubagentProgress { .. }
        ));
        feed.send(TurnEvent::Done {
            runtime_session_id: None,
            finish_reason: "stop".into(),
        })
        .unwrap();
        turn.wait_end().await;
        let rows = state.sessions.list_events(id).await.unwrap();
        let kinds: Vec<_> = rows.iter().map(|row| row.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "text_delta",
                "subagent_progress",
                "subagent_progress",
                "done"
            ]
        );
        assert_eq!(
            rows.iter().map(|row| row.seq).collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        let payload = rows[2].payload.as_ref().unwrap();
        assert_eq!(payload["status"], "completed");
        assert_eq!(payload["conversation_key"], "child-key");
    }

    #[tokio::test]
    async fn mirrored_permission_requests_are_not_stored_for_the_parent() {
        let state = AppState::new(
            Default::default(),
            None,
            StoragePool::memory(),
            crate::AdminAuthConfig::new("admin", None),
            None,
        );
        let (id, turn, feed) = recorded_parent(&state, Some("key")).await;
        let mut live = Box::pin(turn.subscribe(-1));
        assert!(turn.inject(TurnEvent::PermissionRequest {
            request_id: "child-request".into(),
            tool_call_id: "t".into(),
            title: "helper: Run".into(),
            tool_kind: "execute".into(),
        }));
        assert!(turn.inject(progress("delegate:child-key", "in_progress")));
        // 両方が流れ終わるまで待つ (承認要求は直接、進捗は記録側を通る)。
        let mut seen = [next(&mut live).await, next(&mut live).await];
        seen.sort_by_key(|event| matches!(event, TurnEvent::SubagentProgress { .. }));
        assert!(matches!(seen[0], TurnEvent::PermissionRequest { .. }));
        assert!(matches!(seen[1], TurnEvent::SubagentProgress { .. }));
        // 所有者の付いた記録でも、混ぜた承認要求は承認の所有者に登録されない (記録側を通っていない)。
        assert!(state.approval_owners.lock().unwrap().is_empty());
        feed.send(TurnEvent::Done {
            runtime_session_id: None,
            finish_reason: "stop".into(),
        })
        .unwrap();
        turn.wait_end().await;
        let rows = state.sessions.list_events(id).await.unwrap();
        assert!(rows.iter().all(|row| row.kind != "permission_request"));
        assert_eq!(
            rows.iter()
                .filter(|row| row.kind == "subagent_progress")
                .count(),
            1
        );
    }
}
