//! 終了した子から親の会話へ渡す通知と、会話単位の待ち行列。
use super::{Delegation, TaskStatus, grants::Scope};
use crate::{
    state::AppState,
    turns::{ConversationLease, LiveTurn, Status},
};
use kotoyose_protocol::{ChatMessage, ContentPart, MessageContent};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    sync::Arc,
    time::Instant,
};

const RESULT_LIMIT: usize = 8_000;
type Conversation = (String, String);

/// 親の次のターンに渡す子の終了結果。
#[derive(Debug)]
pub struct Notice {
    pub task_id: String,
    pub label: String,
    pub conversation_id: String,
    pub status: TaskStatus,
    pub text: String,
    pub error: Option<String>,
    pub worktree: Option<Value>,
    /// 自動起床の対象にできる通知。オーナーが停止した子の通知は送信まで待つ。
    pub wake: bool,
}

/// 子の終了結果をモデル向けの通知に整形する。
pub fn render_notices(notices: &[Notice]) -> String {
    notices.iter().map(|notice| {
        let status = notice.status.as_str();
        let mut output = format!(
            "<agent-notification>\n<task-id>{}</task-id>\n<agent>{}</agent>\n<conversation-id>{}</conversation-id>\n<status>{status}</status>\n",
            notice.task_id, notice.label, notice.conversation_id
        );
        match notice.status {
            TaskStatus::Completed => {
                let result = match notice.text.char_indices().nth(RESULT_LIMIT) {
                    Some((end, _)) => format!("{}\n[truncated — read the rest with agent_status]", &notice.text[..end]),
                    None => notice.text.clone(),
                };
                let _ = writeln!(output, "<result>{result}</result>");
            }
            TaskStatus::Failed | TaskStatus::Cancelled => {
                let error = notice.error.as_deref().unwrap_or(status);
                let _ = writeln!(output, "<error>{error}</error>");
            }
            TaskStatus::Running => {}
        }
        if let Some(worktree) = &notice.worktree {
            let _ = writeln!(output, "<worktree>{worktree}</worktree>");
        }
        output.push_str("</agent-notification>");
        output
    }).collect::<Vec<_>>().join("\n\n")
}

/// 最後の user メッセージに通知を前置し、存在しなければ補う。
pub fn prepend_notices(messages: &mut Vec<ChatMessage>, text: &str) {
    if text.is_empty() {
        return;
    }
    match messages.iter_mut().rfind(|message| message.role == "user") {
        Some(message) => match &mut message.content {
            MessageContent::Text(content) if content.is_empty() => *content = text.into(),
            MessageContent::Text(content) => *content = format!("{text}\n\n{content}"),
            MessageContent::Parts(parts) => {
                parts.insert(0, ContentPart::Text { text: text.into() })
            }
        },
        None => messages.push(ChatMessage {
            role: "user".into(),
            content: MessageContent::Text(text.into()),
        }),
    }
}

#[derive(Default)]
pub(super) struct NoticeQueue {
    pub(super) pending: HashMap<Conversation, Vec<Notice>>,
    suppressed: HashMap<String, (Instant, Option<Scope>)>,
    forgotten: HashSet<Conversation>,
    held: HashSet<Conversation>,
}

impl NoticeQueue {
    fn prune_suppressed(&mut self) {
        self.suppressed
            .retain(|_, (at, _)| at.elapsed() < super::tasks::RETENTION);
    }

    pub(super) fn forget(&mut self, conversation: Conversation) {
        self.forgotten.insert(conversation.clone());
        self.pending.remove(&conversation);
        self.held.remove(&conversation);
        self.suppressed.retain(|_, (_, scope)| {
            !matches!(scope, Some(Scope::Conversation { owner, key })
                if owner == &conversation.0 && key == &conversation.1)
        });
    }

    pub(super) fn clear_forgotten(&mut self, owner: &str, key: &str) {
        self.forgotten.remove(&(owner.into(), key.into()));
    }
}

/// 起動前に中断した場合に、取り出した通知を元に戻す。
pub struct TakenNotices<'a> {
    delegation: &'a Delegation,
    conversation: Conversation,
    notices: Vec<Notice>,
}

impl TakenNotices<'_> {
    /// 起動するターンに通知を移す。
    pub fn commit(mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    /// 起動前の本文と metadata の組み立てに使う。
    pub(crate) fn notices(&self) -> &[Notice] {
        &self.notices
    }
}

impl Drop for TakenNotices<'_> {
    fn drop(&mut self) {
        self.delegation.restore_notices(
            &self.conversation,
            std::mem::take(&mut self.notices),
            false,
        );
    }
}

impl Delegation {
    pub(super) fn is_forgotten(&self, owner: &str, key: &str) -> bool {
        self.notices
            .lock()
            .unwrap()
            .forgotten
            .contains(&(owner.into(), key.into()))
    }

    /// 抑止されていない終了通知を親の会話に積む。
    pub fn notify(&self, owner: &str, parent_key: &str, notice: Notice) {
        let mut queue = self.notices.lock().unwrap();
        let conversation = (owner.into(), parent_key.into());
        queue.prune_suppressed();
        if !queue.forgotten.contains(&conversation)
            && !queue.suppressed.contains_key(&notice.task_id)
        {
            let pending = queue.pending.entry(conversation).or_default();
            if !pending.iter().any(|item| item.task_id == notice.task_id) {
                pending.push(notice);
            }
        }
    }

    /// まだキューにある復元通知だけを起床対象にする。
    pub(super) fn enable_recovered_wakes(&self, owner: &str, key: &str, notices: &[Notice]) {
        let eligible: HashSet<_> = notices
            .iter()
            .filter(|notice| notice.wake)
            .map(|notice| notice.task_id.as_str())
            .collect();
        let mut queue = self.notices.lock().unwrap();
        if let Some(pending) = queue.pending.get_mut(&(owner.into(), key.into())) {
            for notice in pending {
                notice.wake |= eligible.contains(notice.task_id.as_str());
            }
        }
    }

    /// すでに結果が知られた子を配送対象から外す。テストからの観測用。
    #[doc(hidden)]
    pub async fn suppress(&self, task_id: &str) {
        self.suppress_in(None, task_id).await;
    }

    pub(super) async fn suppress_in(&self, scope: Option<Scope>, task_id: &str) {
        {
            let mut queue = self.notices.lock().unwrap();
            queue.prune_suppressed();
            if !matches!(&scope, Some(Scope::Conversation { owner, key })
                if queue.forgotten.contains(&(owner.clone(), key.clone())))
            {
                queue
                    .suppressed
                    .insert(task_id.into(), (Instant::now(), scope));
            }
            queue.pending.retain(|_, pending| {
                pending.retain(|notice| notice.task_id != task_id);
                !pending.is_empty()
            });
        }
        self.mark_delivered(&[task_id.into()]).await;
    }

    /// 会話予約の保持中に通知を取り出す。
    pub fn take_notices(&self, owner: &str, key: &str) -> TakenNotices<'_> {
        self.take_matching_notices(owner, key, |_| true)
    }

    /// 起床可能な通知だけを取り出し、オーナー停止の通知は次の送信まで残す。
    pub(crate) fn take_wake_notices(&self, owner: &str, key: &str) -> TakenNotices<'_> {
        self.take_matching_notices(owner, key, |notice| notice.wake)
    }

    fn take_matching_notices(
        &self,
        owner: &str,
        key: &str,
        matches: impl FnMut(&Notice) -> bool,
    ) -> TakenNotices<'_> {
        let conversation = (owner.into(), key.into());
        let mut queue = self.notices.lock().unwrap();
        let pending = queue.pending.remove(&conversation).unwrap_or_default();
        let (notices, remaining): (Vec<_>, Vec<_>) = pending.into_iter().partition(matches);
        if !remaining.is_empty() {
            queue.pending.insert(conversation.clone(), remaining);
        }
        TakenNotices {
            delegation: self,
            conversation,
            notices,
        }
    }

    fn restore_notices(
        &self,
        conversation: &Conversation,
        mut notices: Vec<Notice>,
        hold: bool,
    ) -> bool {
        if notices.is_empty() {
            return false;
        }
        let mut queue = self.notices.lock().unwrap();
        if queue.forgotten.contains(conversation) {
            return false;
        }
        notices.retain(|notice| !queue.suppressed.contains_key(&notice.task_id));
        if notices.is_empty() {
            return false;
        }
        if hold {
            queue.held.insert(conversation.clone());
        }
        let pending = queue.pending.entry(conversation.clone()).or_default();
        notices.append(pending);
        *pending = notices;
        true
    }

    /// 自動起床が保留中かを返す。テストからの観測用。
    #[doc(hidden)]
    pub fn is_held(&self, owner: &str, key: &str) -> bool {
        self.notices
            .lock()
            .unwrap()
            .held
            .contains(&(owner.into(), key.into()))
    }

    /// 保留されていない会話に自動起床の対象があるかを返す。
    pub(super) fn should_wake(&self, owner: &str, key: &str) -> bool {
        let conversation = (owner.into(), key.into());
        let queue = self.notices.lock().unwrap();
        !queue.forgotten.contains(&conversation)
            && !queue.held.contains(&conversation)
            && queue
                .pending
                .get(&conversation)
                .is_some_and(|pending| pending.iter().any(|notice| notice.wake))
    }

    /// 管理者の送信が始まったので、自動起床の保留を解除する。
    pub(crate) fn clear_hold(&self, owner: &str, key: &str) {
        self.notices
            .lock()
            .unwrap()
            .held
            .remove(&(owner.into(), key.into()));
    }

    pub(super) async fn mark_delivered(&self, ids: &[String]) {
        if let Err(error) = self
            .sessions
            .mark_delegations_delivered(ids, chrono::Utc::now())
            .await
        {
            tracing::error!(%error, "recording delegation delivery failed");
        } else {
            self.book.lock().unwrap().mark_delivered(ids);
        }
    }

    /// 親の終了まで待ち、配送を確定するか次回送信用に戻す。
    pub(crate) async fn settle(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        owner: &str,
        key: &str,
        turn: Arc<LiveTurn>,
        taken: Vec<Notice>,
        lease: Option<ConversationLease>,
    ) {
        let (status, error) = turn.wait_terminal().await;
        if matches!(status, Status::Completed) {
            if !taken.is_empty() {
                self.mark_delivered(
                    &taken
                        .into_iter()
                        .map(|notice| notice.task_id)
                        .collect::<Vec<_>>(),
                )
                .await;
            }
            drop(lease);
        } else {
            // オーナーが止めたターンは失敗ではない。通知は次の送信まで保留に戻す。
            let owner_stopped = turn.stopped_at.get().is_some();
            let restored = self.restore_notices(&(owner.into(), key.into()), taken, true);
            if restored && !owner_stopped {
                let reason = error.as_deref().unwrap_or("Parent turn failed.");
                self.record_wake_error(owner, key, reason.into());
                drop(lease);
                super::merge_child_metadata(
                    &self.sessions,
                    turn.meta.interaction_id,
                    &json!({"wake_error": reason}),
                )
                .await;
            } else {
                drop(lease);
            }
        }
        if self.should_wake(owner, key) {
            self.try_wake(state, owner, key);
        } else if state.turns.live_parent(owner, key).is_none() {
            self.prune_wake(owner, key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn render_truncates_results_over_8000_chars() {
        let notice = Notice {
            task_id: "task".into(),
            label: "worker".into(),
            conversation_id: "child".into(),
            status: TaskStatus::Completed,
            text: "あ".repeat(9000),
            error: None,
            worktree: None,
            wake: true,
        };
        assert!(render_notices(&[notice]).contains(&format!(
            "<result>{}\n[truncated — read the rest with agent_status]</result>",
            "あ".repeat(8000)
        )));
    }

    #[test]
    fn render_includes_errors_and_worktree() {
        for status in [TaskStatus::Failed, TaskStatus::Cancelled] {
            let notice = Notice {
                task_id: "task".into(),
                label: "worker".into(),
                conversation_id: "child".into(),
                status,
                text: String::new(),
                error: Some("Stopped early.".into()),
                worktree: Some(json!({"branch":"child-branch"})),
                wake: true,
            };
            let rendered = render_notices(&[notice]);
            assert!(rendered.contains("<error>Stopped early.</error>"));
            assert!(rendered.contains(r#"<worktree>{"branch":"child-branch"}</worktree>"#));
            assert!(rendered.contains(&format!("<status>{}</status>", status.as_str())));
        }
    }

    #[test]
    fn wake_takes_only_eligible_notices() {
        let delegation = Delegation::default();
        for (id, wake) in [("stopped", false), ("finished", true)] {
            delegation.notify(
                "admin",
                "parent",
                Notice {
                    task_id: id.into(),
                    label: "worker".into(),
                    conversation_id: "child".into(),
                    status: TaskStatus::Completed,
                    text: String::new(),
                    error: None,
                    worktree: None,
                    wake,
                },
            );
        }
        assert!(delegation.should_wake("admin", "parent"));
        let wake = delegation.take_wake_notices("admin", "parent").commit();
        assert_eq!(wake.len(), 1);
        assert_eq!(wake[0].task_id, "finished");
        assert!(!delegation.should_wake("admin", "parent"));
        let direct = delegation.take_notices("admin", "parent").commit();
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].task_id, "stopped");
    }

    #[test]
    fn prepend_keeps_the_owners_text_after_the_notices() {
        for (content, expected) in [
            (json!("hi"), json!("notice\n\nhi")),
            (
                json!([{"type":"text","text":"hi"}]),
                json!([{"type":"text","text":"notice"},{"type":"text","text":"hi"}]),
            ),
        ] {
            let mut messages =
                serde_json::from_value(json!([{"role":"user","content":content}])).unwrap();
            prepend_notices(&mut messages, "notice");
            assert_eq!(
                serde_json::to_value(messages).unwrap()[0]["content"],
                expected
            );
        }
    }
}
