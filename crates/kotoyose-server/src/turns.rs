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
use tokio::sync::{mpsc, watch};

const RETENTION: Duration = Duration::from_secs(60);
pub const FIRST_EVENT_SEQ: i64 = 2;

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
    /// 委譲された子ターンか。委譲 MCP は子へ注入しない (深さ 1)。
    pub origin_child: bool,
    /// 自動起動 (`wake`) や委譲 (`delegated`) で始まったターンの種別。通常の送信は `None`。
    pub turn_origin: Option<&'static str>,
    /// 自動起動のターンが運んだ通知の要約。
    pub wake_notices: Option<serde_json::Value>,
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

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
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
    /// 子 turn の承認を映した項目。回答先の判定には使わない (持ち主は子の turn)。
    #[serde(skip)]
    mirrored: bool,
}

/// 一覧で返すターンの状態と再開位置。
#[derive(Serialize)]
pub struct TurnSummary {
    /// ターンの起点 (`wake` / `delegated` / なし)。
    pub turn_origin: Option<&'static str>,
    /// 自動起動のターンが運んだ通知の要約。
    pub wake_notices: Option<serde_json::Value>,
    pub turn_id: String,
    pub conversation_key: String,
    pub interaction_id: i64,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_pool: Option<String>,
    pub(crate) status: Status,
    pub started_at: chrono::DateTime<chrono::Utc>,
    pub last_seq: i64,
    /// 失敗終了したターンの終端エラーコード。失敗以外では出力しない。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    pending_approvals: Vec<PendingApproval>,
    pub metrics: Option<kotoyose_domain::turn_metrics::TurnMetrics>,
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

/// ターンの使用量。`Usage` イベントの全項目を保つ。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TurnUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cache_read_tokens: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub input_includes_cache: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cache_read_unknown: bool,
    pub cache_write_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
}

/// 終端イベントが無いまま購読が終わったときの理由。
pub const MISSING_TERMINAL: &str = "turn ended without a terminal event";

/// 終了したターンの結果。`wait_end` が返す。
#[derive(Debug)]
pub struct TurnOutcome {
    pub text: String,
    pub usage: Option<TurnUsage>,
    pub status: Status,
    pub error: Option<String>,
    /// 実行期限のイベントに含まれる上限。preflight の時間切れでは空になる。
    pub execution_limit_seconds: Option<u64>,
}

impl TurnOutcome {
    /// イベント列から結果を集める。終端イベントが無ければ、黙って既定値にせず失敗として理由を残す。
    pub fn from_events(events: impl IntoIterator<Item = TurnEvent>) -> Self {
        let mut text = String::new();
        let mut usage = None;
        let mut end = None;
        for event in events {
            match event {
                TurnEvent::TextDelta { text: delta, .. } => text.push_str(&delta),
                TurnEvent::Usage {
                    prompt_tokens,
                    completion_tokens,
                    cache_read_tokens,
                    input_includes_cache,
                    cache_read_unknown,
                    cache_write_tokens,
                    cost_usd,
                    context_tokens,
                    context_window,
                } => {
                    usage = Some(TurnUsage {
                        prompt_tokens,
                        completion_tokens,
                        cache_read_tokens,
                        input_includes_cache,
                        cache_read_unknown,
                        cache_write_tokens,
                        cost_usd,
                        context_tokens,
                        context_window,
                    });
                }
                TurnEvent::Done { .. } => end = Some((Status::Completed, None, None)),
                TurnEvent::Error { code, message, .. } => {
                    let limit =
                        kotoyose_runtime::RuntimeError::execution_limit_seconds(&code, &message);
                    end = Some((Status::Failed, Some(message), limit));
                }
                _ => {}
            }
        }
        let (status, error, execution_limit_seconds) =
            end.unwrap_or((Status::Failed, Some(MISSING_TERMINAL.into()), None));
        Self {
            text,
            usage,
            status,
            error,
            execution_limit_seconds,
        }
    }
}

#[derive(Default)]
struct Progress {
    events: Vec<TurnEvent>,
    text_blocks: TextBlocks,
    block_starts: Vec<i64>,
    approvals: Vec<PendingApproval>,
    terminal: Option<Status>,
    cancel_origin: Option<CancelOrigin>,
    error_code: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CancelOrigin {
    Requested,
    HostUpdate,
}

/// 実行中または保持期間内の、再購読可能なターン。
pub struct LiveTurn {
    pub turn_id: String,
    pub meta: TurnMeta,
    pub started_at: chrono::DateTime<chrono::Utc>,
    progress: Mutex<Progress>,
    updates: watch::Sender<i64>,
    cancel: watch::Sender<bool>,
    resolved_model: OnceLock<String>,
    /// 保存側の記録ストリームへ進捗を渡す口。設定されていれば進捗はそこで保存され、配信される。
    recorder: OnceLock<mpsc::UnboundedSender<TurnEvent>>,
    pub(crate) metrics: OnceLock<kotoyose_domain::turn_metrics::TurnMetrics>,
    pub(crate) stopped_at: OnceLock<chrono::DateTime<chrono::Utc>>,
}

impl LiveTurn {
    pub(crate) fn cancelled_for_update(&self) -> bool {
        self.progress.lock().unwrap().cancel_origin == Some(CancelOrigin::HostUpdate)
    }

    pub(crate) fn set_resolved_model(&self, model: String) {
        let _ = self.resolved_model.set(model);
    }

    /// 記録ストリームの注入口を結び付ける。`inject` した進捗は seq を共有してそこで保存される。
    pub(crate) fn set_recorder(&self, sender: mpsc::UnboundedSender<TurnEvent>) {
        let _ = self.recorder.set(sender);
    }

    /// 記録ストリームが注入口を結び付け終えたか (テストが待ち合わせに使う)。
    #[cfg(test)]
    pub(crate) fn is_recording(&self) -> bool {
        self.recorder.get().is_some()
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
        Self::track(&mut progress, &event, false);
        if progress.terminal.is_some() {
            progress.approvals.clear();
            // 終了イベントを公開する時点で、次のターンを開始可能にする。
            lease.take();
        }
        self.append(&mut progress, event);
    }

    /// 実行中のターンへ、ランタイム以外が作った非終端イベントを次の seq で追加する。
    /// 終端イベント、または終了済みのターンには追加せず false を返す。
    pub fn inject(&self, event: TurnEvent) -> bool {
        if is_terminal(&event) {
            return false;
        }
        let mut progress = self.progress.lock().unwrap();
        if progress.terminal.is_some() {
            return false;
        }
        // 保存対象の進捗は記録ストリーム経由にして、親自身のイベントと同じ seq で保存する。
        // 承認要求は子の turn が答えるので保存せず、ここで直接配信する。
        if matches!(event, TurnEvent::SubagentProgress { .. })
            && let Some(recorder) = self.recorder.get()
        {
            return recorder.send(event).is_ok();
        }
        Self::track(&mut progress, &event, true);
        self.append(&mut progress, event);
        true
    }

    /// 終端イベントまで購読し、本文・使用量・状態を集めて返す。
    pub async fn wait_end(&self) -> TurnOutcome {
        let events = self
            .subscribe(-1)
            .map(|(_, event)| event)
            .collect::<Vec<_>>();
        TurnOutcome::from_events(events.await)
    }

    /// 終端イベントまで待ち、状態とエラーだけを返す。イベント列は集めない。
    pub async fn wait_terminal(&self) -> (Status, Option<String>) {
        let mut updates = self.updates.subscribe();
        loop {
            {
                let progress = self.progress.lock().unwrap();
                if let Some(status) = progress.terminal {
                    let error = progress.events.iter().rev().find_map(|event| match event {
                        TurnEvent::Error { message, .. } => Some(message.clone()),
                        _ => None,
                    });
                    return (status, error);
                }
            }
            if updates.changed().await.is_err() {
                let terminal = self.progress.lock().unwrap().terminal;
                return match terminal {
                    Some(status) => (status, None),
                    None => (Status::Failed, Some(MISSING_TERMINAL.into())),
                };
            }
        }
    }

    /// 回答待ちとして一覧に残っている承認要求の ID。
    pub fn pending_approval_ids(&self) -> Vec<String> {
        self.progress
            .lock()
            .unwrap()
            .approvals
            .iter()
            .map(|pending| pending.request_id.clone())
            .collect()
    }

    /// 映した承認要求を、子が答えた・終了した時点で一覧から外す。外した要求があれば true。
    pub fn forget_approval(&self, request_id: &str) -> bool {
        let mut progress = self.progress.lock().unwrap();
        let before = progress.approvals.len();
        progress
            .approvals
            .retain(|pending| pending.request_id != request_id);
        progress.approvals.len() != before
    }

    /// 承認待ちと終端状態を履歴に反映する。
    fn track(progress: &mut Progress, event: &TurnEvent, mirrored: bool) {
        match event {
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
                    mirrored,
                });
            }
            TurnEvent::Done { .. } => progress.terminal = Some(Status::Completed),
            TurnEvent::Error { code, .. } => {
                progress.terminal = Some(Status::Failed);
                progress.error_code = Some(code.clone());
            }
            _ => {}
        }
    }

    fn append(&self, progress: &mut Progress, event: TurnEvent) {
        let seq = FIRST_EVENT_SEQ + progress.events.len() as i64;
        if progress.text_blocks.observe(&event) {
            progress.block_starts.push(seq);
        }
        progress.events.push(event);
        self.updates.send_replace(seq);
    }

    fn event(&self, seq: i64) -> TurnEvent {
        self.progress.lock().unwrap().events[(seq - FIRST_EVENT_SEQ) as usize].clone()
    }

    /// 指定位置より後の履歴を再生してからライブ配信へ移る。
    pub fn subscribe(&self, after_seq: i64) -> impl Stream<Item = (i64, TurnEvent)> + '_ {
        let mut receiver = self.updates.subscribe();
        async_stream::stream! {
            let mut cursor = after_seq;
            loop {
                let latest = *receiver.borrow_and_update();
                for seq in cursor.saturating_add(1).max(FIRST_EVENT_SEQ)..=latest {
                    let event = self.event(seq);
                    cursor = seq;
                    yield (seq, event);
                }
                if self.progress.lock().unwrap().terminal.is_some()
                    && *receiver.borrow() <= cursor.max(latest)
                {
                    return;
                }
                if receiver.changed().await.is_err() {
                    return;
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
            turn_origin: self.meta.turn_origin,
            wake_notices: self.meta.wake_notices.clone(),
            turn_id: self.turn_id.clone(),
            conversation_key: self.meta.conversation_key.clone(),
            interaction_id: self.meta.interaction_id,
            model: self.model().into(),
            resolved_model: self.resolved_model.get().cloned(),
            requested_pool: self.meta.requested_pool.clone(),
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
            metrics: self.metrics.get().cloned(),
        }
    }
}

fn is_terminal(event: &TurnEvent) -> bool {
    matches!(event, TurnEvent::Done { .. } | TurnEvent::Error { .. })
}

/// 回答待ちの承認要求と、それを持つターンの会話。
pub(crate) struct AwaitedApproval {
    pub conversation_key: String,
    pub tool_kind: String,
}

type ConversationKey = (String, String);

/// ターンを購読者から独立して実行するレジストリ。
#[derive(Default)]
pub struct TurnRegistry {
    approvals: Arc<ApprovalRegistry>,
    active: Arc<Mutex<HashSet<ConversationKey>>>,
    turns: Arc<Mutex<HashMap<String, Arc<LiveTurn>>>>,
    last_wakes: Mutex<HashMap<ConversationKey, LastWake>>,
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct LastWake {
    turn_id: String,
    started_at: chrono::DateTime<chrono::Utc>,
}

impl LastWake {
    fn recent(&self) -> bool {
        self.started_at >= chrono::Utc::now() - chrono::TimeDelta::minutes(10)
    }
}

/// 会話の実行枠。破棄時に解放し、実行開始後はレジストリが保持する。
#[derive(Clone)]
pub struct ConversationLease {
    _reservation: Arc<ReservedConversation>,
}

struct ReservedConversation {
    active: Arc<Mutex<HashSet<ConversationKey>>>,
    key: ConversationKey,
}

impl Drop for ReservedConversation {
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

    /// 所有者と会話の組で実行枠を確保する。実行枠の保持中は `TurnBusy` を返す。
    pub fn reserve(&self, owner: &str, key: &str) -> Result<ConversationLease, TurnBusy> {
        let key = (owner.to_owned(), key.to_owned());
        if !self.active.lock().unwrap().insert(key.clone()) {
            return Err(TurnBusy);
        }
        Ok(ConversationLease {
            _reservation: Arc::new(ReservedConversation {
                active: self.active.clone(),
                key,
            }),
        })
    }

    /// 同じ所有者・会話の予約を引き継ぎ、購読の有無にかかわらず実行する。
    /// ビルダーはキャンセル受信側と、メタデータを更新するためのターンを受け取る。
    pub fn start_reserved(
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
            updates: watch::channel(FIRST_EVENT_SEQ - 1).0,
            cancel,
            resolved_model: OnceLock::new(),
            recorder: OnceLock::new(),
            stopped_at: OnceLock::new(),
            metrics: OnceLock::new(),
        });
        self.turns
            .lock()
            .unwrap()
            .insert(turn.turn_id.clone(), turn.clone());
        if turn.meta.turn_origin == Some("wake") {
            let mut wakes = self.last_wakes.lock().unwrap();
            wakes.retain(|_, wake| wake.recent());
            wakes.insert(
                (turn.meta.owner.clone(), turn.meta.conversation_key.clone()),
                LastWake {
                    turn_id: turn.turn_id.clone(),
                    started_at: turn.started_at,
                },
            );
        }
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
            if progress.terminal.is_some() || turn.cancel.receiver_count() == 0 {
                return false;
            }
            turn.stopped_at.get_or_init(chrono::Utc::now);
            turn.cancel.send(true).is_ok()
        })
    }

    /// 全所有者の未終了ターン数を返す。
    pub fn running_count(&self) -> usize {
        self.turns
            .lock()
            .unwrap()
            .values()
            .filter(|turn| turn.progress.lock().unwrap().terminal.is_none())
            .count()
    }

    /// 未終了ターンへキャンセルを送り、新たに要求したターン数を返す。
    pub fn cancel_all(&self) -> usize {
        self.cancel_all_from(CancelOrigin::Requested)
    }

    pub(crate) fn cancel_all_for_update(&self) -> usize {
        self.cancel_all_from(CancelOrigin::HostUpdate)
    }

    fn cancel_all_from(&self, origin: CancelOrigin) -> usize {
        let mut count = 0;
        for turn in self.turns.lock().unwrap().values() {
            let mut progress = turn.progress.lock().unwrap();
            if progress.terminal.is_none()
                && !*turn.cancel.borrow()
                && turn.cancel.receiver_count() > 0
            {
                turn.stopped_at.get_or_init(chrono::Utc::now);
                if turn.cancel.send(true).is_ok() {
                    progress.cancel_origin = Some(origin);
                    count += 1;
                }
            }
        }
        count
    }

    /// 所有者に属する、実行中または保持期間内のターンを返す。
    pub fn list(&self, owner: &str) -> Vec<TurnSummary> {
        let mut turns: Vec<_> = self
            .turns
            .lock()
            .unwrap()
            .values()
            .filter(|turn| turn.meta.owner == owner && !turn.meta.origin_child)
            .map(|turn| turn.summary(&self.approvals))
            .collect();
        turns.sort_unstable_by_key(|turn| (turn.started_at, turn.turn_id.clone()));
        turns
    }

    /// 指定の会話で実行中の親ターンを返す。
    pub(crate) fn live_parent(&self, owner: &str, key: &str) -> Option<Arc<LiveTurn>> {
        self.turns
            .lock()
            .unwrap()
            .values()
            .find(|turn| {
                turn.meta.owner == owner
                    && turn.meta.conversation_key == key
                    && !turn.meta.origin_child
                    && turn.progress.lock().unwrap().terminal.is_none()
            })
            .cloned()
    }

    /// ターンの再購読期限とは独立に、直近の自動起動を返す。
    pub(crate) fn recent_wakes(&self, owner: &str) -> HashMap<String, LastWake> {
        let mut wakes = self.last_wakes.lock().unwrap();
        wakes.retain(|_, wake| wake.recent());
        wakes
            .iter()
            .filter(|((name, _), _)| name == owner)
            .map(|((_, key), wake)| (key.clone(), wake.clone()))
            .collect()
    }

    /// 会話の終了済みターンを保持期間を待たずに破棄する。実行中のターンは残す。
    pub(crate) fn forget_finished(&self, owner: &str, conversation_key: &str) {
        self.last_wakes
            .lock()
            .unwrap()
            .remove(&(owner.into(), conversation_key.into()));
        self.turns.lock().unwrap().retain(|_, turn| {
            turn.meta.owner != owner
                || turn.meta.conversation_key != conversation_key
                || turn.progress.lock().unwrap().terminal.is_none()
        });
    }

    /// 承認要求 `request_id` を回答待ちで持つ実行中ターンの会話キーと要求の種別を返す。
    /// セッション許可の保存先は、この結果だけで決める (クライアントの指定は使わない)。
    pub(crate) fn awaiting_approval(
        &self,
        owner: &str,
        request_id: &str,
    ) -> Option<AwaitedApproval> {
        self.turns.lock().unwrap().values().find_map(|turn| {
            if turn.meta.owner != owner {
                return None;
            }
            let progress = turn.progress.lock().unwrap();
            if progress.terminal.is_some() {
                return None;
            }
            progress
                .approvals
                .iter()
                .find(|pending| pending.request_id == request_id && !pending.mirrored)
                .map(|pending| AwaitedApproval {
                    conversation_key: turn.meta.conversation_key.clone(),
                    tool_kind: pending.tool_kind.clone(),
                })
        })
    }

    /// 会話キーで実行中のターンを探す。子の会話は `list` に出ないため、停止の検証に使う。テストからの観測用。
    #[doc(hidden)]
    pub fn find_by_conversation(&self, owner: &str, key: &str) -> Option<Arc<LiveTurn>> {
        self.turns
            .lock()
            .unwrap()
            .values()
            .find(|turn| turn.meta.owner == owner && turn.meta.conversation_key == key)
            .cloned()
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

/// 取り消しのエラーコード。保存側 (`transcript`) も同じ値で取り消しを見分ける。
pub(crate) const CANCELLED_CODE: &str = "cancelled";

pub(crate) fn cancelled_event() -> TurnEvent {
    TurnEvent::Error {
        code: CANCELLED_CODE.into(),
        message: "turn cancelled".into(),
        retryable: false,
    }
}

const ASCII_BYTES_PER_TOKEN: usize = 4;

pub(crate) fn context_breakdown<'a>(
    system: &[String],
    skills: &[String],
    sandbox: Option<&str>,
    mcp_servers: impl Iterator<Item = &'a String>,
) -> ContextBreakdown {
    ContextBreakdown {
        system_prompt_tokens: estimate_tokens(&system.join("\n\n")),
        skills_tokens: estimate_tokens(&skills.join("\n\n")),
        sandbox_tokens: sandbox.map_or(0, estimate_tokens),
        mcp_servers: mcp_servers.cloned().collect(),
    }
}

pub(crate) fn estimate_tokens(text: &str) -> usize {
    let (ascii, non_ascii) = text.chars().fold((0usize, 0), |(ascii, non_ascii), ch| {
        if ch.is_ascii() {
            (ascii + 1, non_ascii)
        } else {
            (ascii, non_ascii + 1)
        }
    });
    ascii.div_ceil(ASCII_BYTES_PER_TOKEN) + non_ascii
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(registry: &TurnRegistry, meta: TurnMeta, mut stream: TurnStream) -> Arc<LiveTurn> {
        let lease = registry
            .reserve(&meta.owner, &meta.conversation_key)
            .unwrap();
        registry.start_reserved(meta, lease, |mut cancel, _| {
            Box::pin(async_stream::stream! {
                loop {
                    tokio::select! {
                        biased;
                        _ = cancel.changed() => {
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
        })
    }

    fn meta(owner: &str) -> TurnMeta {
        TurnMeta {
            owner: owner.into(),
            conversation_key: "conversation".into(),
            interaction_id: 1,
            model: "model".into(),
            request_id: "request".into(),
            context_breakdown: None,
            requested_pool: None,
            origin_child: false,
            turn_origin: None,
            wake_notices: None,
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
        let failed = start(&registry, failed, Box::pin(futures_util::stream::pending()));
        let mut done = meta("admin");
        done.conversation_key = "done".into();
        let done = start(
            &registry,
            done,
            Box::pin(futures_util::stream::iter([TurnEvent::Done {
                runtime_session_id: None,
                finish_reason: "stop".into(),
            }])),
        );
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
        let target = start(&registry, finished("a", "admin"), done_stream());
        let other = start(&registry, finished("b", "admin"), done_stream());
        let other_owner = start(&registry, finished("a", "other"), done_stream());
        let running = start(
            &registry,
            finished("c", "admin"),
            Box::pin(futures_util::stream::pending()),
        );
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
        let turn = start(&registry, meta, Box::pin(futures_util::stream::pending()));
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

    #[tokio::test(start_paused = true)]
    async fn completed_turn_replays_for_the_retention_window_then_expires() {
        let registry = TurnRegistry::default();
        let turn = start(
            &registry,
            meta("admin"),
            Box::pin(futures_util::stream::iter([
                TurnEvent::TextDelta {
                    text: "hi".into(),
                    block: None,
                },
                TurnEvent::Done {
                    runtime_session_id: None,
                    finish_reason: "stop".into(),
                },
            ])),
        );
        turn.wait_end().await;
        tokio::time::sleep(RETENTION - Duration::from_secs(1)).await;
        // 期限の内側では、続きの購読が全イベントを再生できる。
        assert!(registry.get("admin", &turn.turn_id).is_some());
        assert_eq!(turn.subscribe(-1).collect::<Vec<_>>().await.len(), 2);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(registry.get("admin", &turn.turn_id).is_none());
        assert!(registry.list("admin").is_empty());
    }

    #[tokio::test]
    async fn mirrored_approval_is_listed_but_never_an_answer_target() {
        let registry = TurnRegistry::default();
        let turn = start(
            &registry,
            meta("admin"),
            Box::pin(futures_util::stream::pending()),
        );
        let request = |id: &str| TurnEvent::PermissionRequest {
            request_id: id.into(),
            tool_call_id: "tool".into(),
            title: "Run".into(),
            tool_kind: "execute".into(),
        };
        assert!(turn.inject(request("child-request")));
        assert_eq!(turn.pending_approval_ids(), ["child-request"]);
        // 子の承認の持ち主は子の turn なので、親の会話へセッション許可を保存しない。
        assert!(
            registry
                .awaiting_approval("admin", "child-request")
                .is_none()
        );
        assert!(turn.forget_approval("child-request"));
        assert!(!turn.forget_approval("child-request"));
        assert!(turn.pending_approval_ids().is_empty());
        assert!(registry.cancel(&turn.turn_id));
    }

    #[tokio::test]
    async fn dropped_approval_no_longer_marks_an_active_turn_as_waiting() {
        let registry = TurnRegistry::default();
        let approvals = kotoyose_runtime::TurnApprovals::new(registry.approvals.clone(), "admin");
        let (request, pending) = approvals.request("tool", "Permission", "read").unwrap();
        let stream =
            Box::pin(futures_util::stream::iter([request]).chain(futures_util::stream::pending()));
        let turn = start(&registry, meta("admin"), stream);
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
    async fn slow_subscriber_and_late_replay_receive_every_event() {
        const EVENT_COUNT: usize = 130;
        let registry = TurnRegistry::default();
        let (release, ready) = tokio::sync::oneshot::channel();
        let stream = Box::pin(async_stream::stream! {
            ready.await.unwrap();
            for index in 0..=EVENT_COUNT - 2 {
                yield TurnEvent::TextDelta { text: index.to_string(), block: None };
            }
            yield TurnEvent::Done { runtime_session_id: None, finish_reason: "stop".into() };
        });
        let lease = registry.reserve("admin", "conversation").unwrap();
        let turn = registry.start_reserved(meta("admin"), lease, |_, _| stream);
        assert!(matches!(
            registry.reserve("admin", "conversation"),
            Err(TurnBusy)
        ));
        assert!(registry.list("another-owner").is_empty());
        let slow = turn.subscribe(-1);
        release.send(()).unwrap();
        tokio::task::yield_now().await;
        let frames = slow.collect::<Vec<_>>().await;
        assert_eq!(frames.len(), EVENT_COUNT);
        assert!(
            frames
                .iter()
                .enumerate()
                .all(|(index, (seq, _))| *seq == FIRST_EVENT_SEQ + index as i64)
        );
        let replay = turn.subscribe(-1).collect::<Vec<_>>().await;
        assert_eq!(replay.len(), EVENT_COUNT);
        assert_eq!(replay[0].0, FIRST_EVENT_SEQ);
        assert!(matches!(replay.last(), Some((_, TurnEvent::Done { .. }))));
    }
}
