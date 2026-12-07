//! 終了した子から親の会話へ渡す通知と、会話単位の待ち行列。
use super::{Delegation, TaskStatus};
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
    pending: HashMap<Conversation, Vec<Notice>>,
    suppressed: HashSet<String>,
    held: HashSet<Conversation>,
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
            None,
        );
    }
}

impl Delegation {
    /// 抑止されていない終了通知を親の会話に積む。
    pub fn notify(&self, owner: &str, parent_key: &str, notice: Notice) {
        let mut queue = self.notices.lock().unwrap();
        if !queue.suppressed.contains(&notice.task_id) {
            let pending = queue
                .pending
                .entry((owner.into(), parent_key.into()))
                .or_default();
            if !pending.iter().any(|item| item.task_id == notice.task_id) {
                pending.push(notice);
            }
        }
    }

    /// すでに結果が知られた子を配送対象から外す。
    pub async fn suppress(&self, task_id: &str) {
        {
            let mut queue = self.notices.lock().unwrap();
            queue.suppressed.insert(task_id.into());
            queue.pending.retain(|_, pending| {
                pending.retain(|notice| notice.task_id != task_id);
                !pending.is_empty()
            });
        }
        self.mark_delivered(&[task_id.into()]).await;
    }

    /// 会話予約の保持中に通知を取り出す。
    pub fn take_notices(&self, owner: &str, key: &str) -> TakenNotices<'_> {
        let conversation = (owner.into(), key.into());
        let notices = self
            .notices
            .lock()
            .unwrap()
            .pending
            .remove(&conversation)
            .unwrap_or_default();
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
        hold: Option<()>,
    ) {
        if notices.is_empty() {
            return;
        }
        let mut queue = self.notices.lock().unwrap();
        notices.retain(|notice| !queue.suppressed.contains(&notice.task_id));
        if hold.is_some() {
            queue.held.insert(conversation.clone());
        }
        if !notices.is_empty() {
            let pending = queue.pending.entry(conversation.clone()).or_default();
            notices.append(pending);
            *pending = notices;
        }
    }

    /// 自動起床が保留中かを返す。
    pub fn is_held(&self, owner: &str, key: &str) -> bool {
        self.notices
            .lock()
            .unwrap()
            .held
            .contains(&(owner.into(), key.into()))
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
        }
    }

    /// 親の終了まで待ち、配送を確定するか次回送信用に戻す。
    pub(crate) async fn settle(
        &self,
        state: &AppState,
        owner: &str,
        key: &str,
        turn: Arc<LiveTurn>,
        taken: Vec<Notice>,
        lease: Option<ConversationLease>,
    ) {
        let outcome = turn.wait_end().await;
        if !taken.is_empty() {
            if matches!(outcome.status, Status::Completed) {
                self.mark_delivered(
                    &taken
                        .into_iter()
                        .map(|notice| notice.task_id)
                        .collect::<Vec<_>>(),
                )
                .await;
            } else {
                self.restore_notices(&(owner.into(), key.into()), taken, Some(()));
                let reason = outcome.error.as_deref().unwrap_or("Parent turn failed.");
                super::merge_child_metadata(
                    &self.sessions,
                    turn.meta.interaction_id,
                    &json!({"wake_error": reason}),
                )
                .await;
            }
        }
        drop(lease);
        if !self.is_held(owner, key) {
            self.try_wake(state, owner, key);
        }
    }

    /// Task 7 で自動起床を接続する。
    pub(super) fn try_wake(&self, _state: &AppState, _owner: &str, _key: &str) {}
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
        };
        assert!(render_notices(&[notice]).contains(&format!(
            "<result>{}\n[truncated — read the rest with agent_status]</result>",
            "あ".repeat(8000)
        )));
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
