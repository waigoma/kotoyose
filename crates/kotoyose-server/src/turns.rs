//! デタッチされたターンの実行と再購読を管理する。
use std::{
    collections::{HashMap, HashSet},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use futures_util::{FutureExt, Stream, StreamExt};
use kotoyose_domain::TurnEvent;
use kotoyose_runtime::{ApprovalRegistry, TurnStream};
use serde::Serialize;
use tokio::sync::{broadcast, watch};

const RETENTION: Duration = Duration::from_secs(60);
const LIVE_CAPACITY: usize = 64;
pub(crate) const FIRST_EVENT_SEQ: i64 = 2;

/// ターンを所有者と会話に結び付ける実行メタデータ。
pub struct TurnMeta {
    /// 会話ロックと承認要求を分離する principal。
    pub owner: String,
    pub conversation_key: String,
    /// 対応する永続化済み interactions 行の ID。
    pub interaction_id: i64,
    pub model: String,
    /// 再購読でも同じ値を返すためのリクエスト ID。
    pub request_id: String,
    pub context_breakdown: Option<ContextBreakdown>,
    pub requested_pool: Option<String>,
}

/// 入力テキストから見積もったトークン数と MCP サーバー名。
#[derive(Clone, Default, Serialize)]
pub struct ContextBreakdown {
    pub system_prompt_tokens: usize,
    pub skills_tokens: usize,
    pub sandbox_tokens: usize,
    pub mcp_servers: Vec<String>,
}

/// 同じ所有者の会話ですでにターンが実行されている。
#[derive(Debug)]
pub struct TurnBusy;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Running,
    AwaitingApproval,
    Completed,
    Failed,
}

#[derive(Clone, Serialize)]
struct PendingApproval {
    request_id: String,
    tool_call_id: String,
    title: String,
    tool_kind: String,
}

/// 一覧で返すターンの状態と再開位置。
#[derive(Serialize)]
pub struct TurnSummary {
    pub turn_id: String,
    pub conversation_key: String,
    pub interaction_id: i64,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    pub(crate) status: Status,
    pub started_at: chrono::DateTime<chrono::Utc>,
    pub last_seq: i64,
    /// 失敗終了したターンの終端エラーコード。失敗以外では出力しない。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    pending_approvals: Vec<PendingApproval>,
}

#[derive(Default)]
pub(crate) struct TextBlocks {
    previous: Option<String>,
}

impl TextBlocks {
    pub(crate) fn observe(&mut self, event: &TurnEvent) -> bool {
        if let TurnEvent::TextDelta {
            block: Some(block), ..
        } = event
            && self.previous.as_ref() != Some(block)
        {
            return self.previous.replace(block.clone()).is_some();
        }
        false
    }
}

#[derive(Default)]
struct Progress {
    events: Vec<TurnEvent>,
    text_blocks: TextBlocks,
    block_starts: Vec<i64>,
    approvals: Vec<PendingApproval>,
    terminal: Option<Status>,
    error_code: Option<String>,
}

/// 実行中または保持期間内の、再購読可能なターン。
pub struct LiveTurn {
    pub turn_id: String,
    pub meta: TurnMeta,
    pub started_at: chrono::DateTime<chrono::Utc>,
    progress: Mutex<Progress>,
    updates: broadcast::Sender<i64>,
    cancel: watch::Sender<bool>,
    resolved_model: OnceLock<String>,
}

impl LiveTurn {
    pub(crate) fn set_resolved_model(&self, model: String) {
        let _ = self.resolved_model.set(model);
    }

    pub(crate) fn model(&self) -> &str {
        self.resolved_model.get().unwrap_or(&self.meta.model)
    }

    pub(crate) fn starts_text_block(&self, seq: i64) -> bool {
        self.progress
            .lock()
            .unwrap()
            .block_starts
            .binary_search(&seq)
            .is_ok()
    }

    fn publish(&self, event: TurnEvent, lease: &mut Option<ConversationLease>) {
        let mut progress = self.progress.lock().unwrap();
        match &event {
            TurnEvent::PermissionRequest {
                request_id,
                tool_call_id,
                title,
                tool_kind,
            } => {
                progress.approvals.push(PendingApproval {
                    request_id: request_id.clone(),
                    tool_call_id: tool_call_id.clone(),
                    title: title.clone(),
                    tool_kind: tool_kind.clone(),
                });
            }
            TurnEvent::Done { .. } => progress.terminal = Some(Status::Completed),
            TurnEvent::Error { code, .. } => {
                progress.terminal = Some(Status::Failed);
                progress.error_code = Some(code.clone());
            }
            _ => {}
        }
        if progress.terminal.is_some() {
            progress.approvals.clear();
            // 終了イベントを公開する時点で、次のターンを開始可能にする。
            lease.take();
        }
        let seq = FIRST_EVENT_SEQ + progress.events.len() as i64;
        if progress.text_blocks.observe(&event) {
            progress.block_starts.push(seq);
        }
        progress.events.push(event);
        let _ = self.updates.send(seq);
    }

    fn event(&self, seq: i64) -> TurnEvent {
        self.progress.lock().unwrap().events[(seq - FIRST_EVENT_SEQ) as usize].clone()
    }

    /// 指定位置より後の履歴を再生してからライブ配信へ移る。
    /// ライブ配信に遅れた購読は、最後に配信した位置で lagged を返して終了する。
    pub fn subscribe(&self, after_seq: i64) -> impl Stream<Item = (i64, TurnEvent)> + '_ {
        let (mut receiver, last, finished) = {
            let progress = self.progress.lock().unwrap();
            (
                self.updates.subscribe(),
                FIRST_EVENT_SEQ + progress.events.len() as i64 - 1,
                progress.terminal.is_some(),
            )
        };
        async_stream::stream! {
            let mut cursor = after_seq;
            for seq in after_seq.saturating_add(1).max(FIRST_EVENT_SEQ)..=last {
                cursor = seq;
                yield (seq, self.event(seq));
            }
            if finished {
                return;
            }
            loop {
                match receiver.recv().await {
                    Ok(seq) => {
                        let event = self.event(seq);
                        let terminal = is_terminal(&event);
                        if seq > cursor {
                            cursor = seq;
                            yield (seq, event);
                        }
                        if terminal {
                            return;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        yield (cursor.max(FIRST_EVENT_SEQ - 1), TurnEvent::Error {
                            code: "lagged".into(),
                            message: "Subscriber fell behind. Re-attach with the last event ID.".into(),
                            retryable: true,
                        });
                        return;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        }
    }

    fn summary(&self, approvals: &ApprovalRegistry) -> TurnSummary {
        let mut progress = self.progress.lock().unwrap();
        progress
            .approvals
            .retain(|request| approvals.is_pending(&self.meta.owner, &request.request_id));
        TurnSummary {
            turn_id: self.turn_id.clone(),
            conversation_key: self.meta.conversation_key.clone(),
            interaction_id: self.meta.interaction_id,
            model: self.model().into(),
            resolved_model: self.resolved_model.get().cloned(),
            status: progress
                .terminal
                .unwrap_or(if progress.approvals.is_empty() {
                    Status::Running
                } else {
                    Status::AwaitingApproval
                }),
            started_at: self.started_at,
            last_seq: FIRST_EVENT_SEQ + progress.events.len() as i64 - 1,
            error_code: progress.error_code.clone(),
            pending_approvals: progress.approvals.clone(),
        }
    }
}

fn is_terminal(event: &TurnEvent) -> bool {
    matches!(event, TurnEvent::Done { .. } | TurnEvent::Error { .. })
}

type ConversationKey = (String, String);

/// ターンを購読者から独立して実行するレジストリ。
#[derive(Default)]
pub struct TurnRegistry {
    approvals: Arc<ApprovalRegistry>,
    active: Arc<Mutex<HashSet<ConversationKey>>>,
    turns: Arc<Mutex<HashMap<String, Arc<LiveTurn>>>>,
}

pub(crate) struct ConversationLease {
    active: Arc<Mutex<HashSet<ConversationKey>>>,
    key: ConversationKey,
}

impl Drop for ConversationLease {
    fn drop(&mut self) {
        self.active.lock().unwrap().remove(&self.key);
    }
}

impl TurnRegistry {
    pub(crate) fn with_approvals(approvals: Arc<ApprovalRegistry>) -> Self {
        Self {
            approvals,
            ..Self::default()
        }
    }

    pub(crate) fn reserve(&self, owner: &str, key: &str) -> Result<ConversationLease, TurnBusy> {
        let key = (owner.to_owned(), key.to_owned());
        if !self.active.lock().unwrap().insert(key.clone()) {
            return Err(TurnBusy);
        }
        Ok(ConversationLease {
            active: self.active.clone(),
            key,
        })
    }

    /// 会話を確保し、購読の有無に関わらずストリームを実行する。
    pub fn start(&self, meta: TurnMeta, stream: TurnStream) -> Result<Arc<LiveTurn>, TurnBusy> {
        let lease = self.reserve(&meta.owner, &meta.conversation_key)?;
        Ok(self.start_reserved(meta, lease, move |cancel, _| cancellable(stream, cancel)))
    }

    pub(crate) fn start_reserved(
        &self,
        meta: TurnMeta,
        lease: ConversationLease,
        build: impl FnOnce(watch::Receiver<bool>, Arc<LiveTurn>) -> TurnStream + Send + 'static,
    ) -> Arc<LiveTurn> {
        let (cancel, cancelled) = watch::channel(false);
        let turn = Arc::new(LiveTurn {
            turn_id: uuid::Uuid::new_v4().to_string(),
            meta,
            started_at: chrono::Utc::now(),
            progress: Mutex::new(Progress::default()),
            updates: broadcast::channel(LIVE_CAPACITY).0,
            cancel,
            resolved_model: OnceLock::new(),
        });
        self.turns
            .lock()
            .unwrap()
            .insert(turn.turn_id.clone(), turn.clone());
        let live = turn.clone();
        let registry = Arc::downgrade(&self.turns);
        tokio::spawn(async move {
            let mut lease = Some(lease);
            // パニックでストリームが破棄されても、レジストリの終端通知と期限切れ処理を続ける。
            let terminal = AssertUnwindSafe(async {
                let mut stream = build(cancelled, live.clone());
                loop {
                    match stream.next().await {
                        Some(event) if is_terminal(&event) => break event,
                        Some(event) => live.publish(event, &mut lease),
                        None => {
                            break TurnEvent::Error {
                                code: "incomplete_stream".into(),
                                message: "runtime stream ended without completion".into(),
                                retryable: false,
                            };
                        }
                    }
                }
            })
            .catch_unwind()
            .await
            .unwrap_or_else(|_| {
                tracing::error!(turn_id = %live.turn_id, "detached turn stream panicked");
                internal_error()
            });
            live.publish(terminal, &mut lease);
            let id = live.turn_id.clone();
            drop(live);
            tokio::time::sleep(RETENTION).await;
            if let Some(registry) = registry.upgrade() {
                registry.lock().unwrap().remove(&id);
            }
        });
        turn
    }

    /// ターンへキャンセルを通知する。実行が終了していれば false を返す。
    pub fn cancel(&self, turn_id: &str) -> bool {
        self.turns.lock().unwrap().get(turn_id).is_some_and(|turn| {
            let progress = turn.progress.lock().unwrap();
            progress.terminal.is_none() && turn.cancel.send(true).is_ok()
        })
    }

    /// 所有者に属する、実行中または保持期間内のターンを返す。
    pub fn list(&self, owner: &str) -> Vec<TurnSummary> {
        let mut turns: Vec<_> = self
            .turns
            .lock()
            .unwrap()
            .values()
            .filter(|turn| turn.meta.owner == owner)
            .map(|turn| turn.summary(&self.approvals))
            .collect();
        turns.sort_unstable_by_key(|turn| (turn.started_at, turn.turn_id.clone()));
        turns
    }

    /// 会話の終了済みターンを保持期間を待たずに破棄する。実行中のターンは残す。
    pub(crate) fn forget_finished(&self, owner: &str, conversation_key: &str) {
        self.turns.lock().unwrap().retain(|_, turn| {
            turn.meta.owner != owner
                || turn.meta.conversation_key != conversation_key
                || turn.progress.lock().unwrap().terminal.is_none()
        });
    }

    pub(crate) fn get(&self, owner: &str, id: &str) -> Option<Arc<LiveTurn>> {
        self.turns
            .lock()
            .unwrap()
            .get(id)
            .filter(|turn| turn.meta.owner == owner)
            .cloned()
    }
}

pub(crate) fn internal_error() -> TurnEvent {
    TurnEvent::Error {
        code: "internal".into(),
        message: "turn execution failed".into(),
        retryable: false,
    }
}

pub(crate) fn cancelled_event() -> TurnEvent {
    TurnEvent::Error {
        code: "cancelled".into(),
        message: "turn cancelled".into(),
        retryable: false,
    }
}

pub(crate) fn cancellable(mut stream: TurnStream, mut cancel: watch::Receiver<bool>) -> TurnStream {
    Box::pin(async_stream::stream! {
        loop {
            tokio::select! {
                biased;
                _ = cancel.changed() => {
                    drop(stream);
                    yield cancelled_event();
                    return;
                }
                event = stream.next() => match event {
                    Some(event) => yield event,
                    None => return,
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(owner: &str) -> TurnMeta {
        TurnMeta {
            owner: owner.into(),
            conversation_key: "conversation".into(),
            interaction_id: 1,
            model: "model".into(),
            request_id: "request".into(),
            context_breakdown: None,
            requested_pool: None,
        }
    }

    #[test]
    fn text_block_tracker_ignores_unknown_blocks_and_non_text_events() {
        let mut tracker = TextBlocks::default();
        let text = |block: Option<&str>| TurnEvent::TextDelta {
            text: "content".into(),
            block: block.map(str::to_owned),
        };
        assert!(!tracker.observe(&text(None)));
        assert!(!tracker.observe(&text(Some("first"))));
        assert!(!tracker.observe(&TurnEvent::ThinkingDelta {
            text: "thinking".into()
        }));
        assert!(!tracker.observe(&text(None)));
        assert!(!tracker.observe(&text(Some("first"))));
        assert!(tracker.observe(&text(Some("second"))));
        assert!(!tracker.observe(&text(Some("second"))));
    }

    #[tokio::test]
    async fn failed_turn_lists_its_terminal_error_code_and_completed_turn_has_none() {
        let registry = TurnRegistry::default();
        let mut failed = meta("admin");
        failed.conversation_key = "failed".into();
        let failed = registry
            .start(failed, Box::pin(futures_util::stream::pending()))
            .unwrap();
        let mut done = meta("admin");
        done.conversation_key = "done".into();
        let done = registry
            .start(
                done,
                Box::pin(futures_util::stream::iter([TurnEvent::Done {
                    runtime_session_id: None,
                    finish_reason: "stop".into(),
                }])),
            )
            .unwrap();
        assert!(registry.cancel(&failed.turn_id));
        for turn in [&failed, &done] {
            turn.subscribe(-1).collect::<Vec<_>>().await;
        }
        let listed = serde_json::to_value(registry.list("admin")).unwrap();
        for item in listed.as_array().unwrap() {
            if item["turn_id"] == failed.turn_id.as_str() {
                assert_eq!(item["status"], "failed");
                assert_eq!(item["error_code"], "cancelled");
            } else {
                assert_eq!(item["status"], "completed");
                assert!(item.get("error_code").is_none());
            }
        }
    }

    #[tokio::test]
    async fn forget_finished_drops_only_finished_turns_of_that_conversation() {
        let registry = TurnRegistry::default();
        let finished = |key: &str, owner: &str| {
            let mut m = meta(owner);
            m.conversation_key = key.into();
            m
        };
        let done_stream = || {
            Box::pin(futures_util::stream::iter([TurnEvent::Done {
                runtime_session_id: None,
                finish_reason: "stop".into(),
            }])) as TurnStream
        };
        let target = registry
            .start(finished("a", "admin"), done_stream())
            .unwrap();
        let other = registry
            .start(finished("b", "admin"), done_stream())
            .unwrap();
        let other_owner = registry
            .start(finished("a", "other"), done_stream())
            .unwrap();
        let running = registry
            .start(
                finished("c", "admin"),
                Box::pin(futures_util::stream::pending()),
            )
            .unwrap();
        for turn in [&target, &other, &other_owner] {
            turn.subscribe(-1).collect::<Vec<_>>().await;
        }
        registry.forget_finished("admin", "a");
        assert!(registry.get("admin", &target.turn_id).is_none());
        assert!(registry.get("admin", &other.turn_id).is_some());
        assert!(registry.get("other", &other_owner.turn_id).is_some());
        registry.forget_finished("admin", "c");
        assert!(registry.get("admin", &running.turn_id).is_some());
        assert!(registry.cancel(&running.turn_id));
    }

    #[tokio::test]
    async fn model_uses_requested_name_until_selection() {
        let registry = TurnRegistry::default();
        let meta = meta("admin");
        let requested = meta.model.clone();
        let turn = registry
            .start(meta, Box::pin(futures_util::stream::pending()))
            .unwrap();
        assert_eq!(turn.model(), requested);
        assert_eq!(registry.list("admin")[0].resolved_model, None);
        turn.set_resolved_model("member".into());
        assert_eq!(turn.model(), "member");
        assert_eq!(
            registry.list("admin")[0].resolved_model.as_deref(),
            Some("member")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn panic_building_stream_publishes_terminal_event_and_expires() {
        let registry = TurnRegistry::default();
        let lease = registry.reserve("admin", "conversation").unwrap();
        let turn =
            registry.start_reserved(meta("admin"), lease, |_, _| panic!("fake builder panic"));
        let frames = tokio::time::timeout(
            Duration::from_secs(2),
            turn.subscribe(-1).collect::<Vec<_>>(),
        )
        .await
        .unwrap();
        assert!(
            matches!(&frames[..], [(FIRST_EVENT_SEQ, TurnEvent::Error { code, .. })] if code == "internal")
        );
        assert!(matches!(registry.list("admin")[0].status, Status::Failed));
        assert!(registry.reserve("admin", "conversation").is_ok());
        tokio::time::sleep(RETENTION - Duration::from_secs(1)).await;
        assert_eq!(registry.list("admin").len(), 1);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(registry.list("admin").is_empty());
    }

    #[tokio::test]
    async fn dropped_approval_no_longer_marks_an_active_turn_as_waiting() {
        let registry = TurnRegistry::default();
        let approvals = kotoyose_runtime::TurnApprovals::new(registry.approvals.clone(), "admin");
        let (request, pending) = approvals.request("tool", "Permission", "read").unwrap();
        let stream =
            Box::pin(futures_util::stream::iter([request]).chain(futures_util::stream::pending()));
        let turn = registry.start(meta("admin"), stream).unwrap();
        let frames = turn.subscribe(-1);
        futures_util::pin_mut!(frames);
        assert!(matches!(
            frames.next().await,
            Some((_, TurnEvent::PermissionRequest { .. }))
        ));
        assert!(matches!(
            registry.list("admin")[0].status,
            Status::AwaitingApproval
        ));
        drop(pending);
        assert!(matches!(registry.list("admin")[0].status, Status::Running));
        assert!(registry.cancel(&turn.turn_id));
    }

    #[tokio::test]
    async fn lag_does_not_block_driver_and_history_remains_replayable() {
        let registry = TurnRegistry::default();
        let (release, ready) = tokio::sync::oneshot::channel();
        let stream = Box::pin(async_stream::stream! {
            ready.await.unwrap();
            for index in 0..=LIVE_CAPACITY {
                yield TurnEvent::TextDelta { text: index.to_string(), block: None };
            }
            yield TurnEvent::Done { runtime_session_id: None, finish_reason: "stop".into() };
        });
        let turn = registry.start(meta("admin"), stream).unwrap();
        assert!(matches!(
            registry.start(meta("admin"), Box::pin(futures_util::stream::pending())),
            Err(TurnBusy)
        ));
        assert!(registry.list("another-owner").is_empty());
        let slow = turn.subscribe(-1);
        release.send(()).unwrap();
        tokio::task::yield_now().await;
        let frames = slow.collect::<Vec<_>>().await;
        assert!(matches!(&frames[..], [(1, TurnEvent::Error { code, .. })] if code == "lagged"));
        let replay = turn.subscribe(-1).collect::<Vec<_>>().await;
        assert_eq!(replay.len(), LIVE_CAPACITY + 2);
        assert_eq!(replay[0].0, FIRST_EVENT_SEQ);
        assert!(matches!(replay.last(), Some((_, TurnEvent::Done { .. }))));
    }
}
