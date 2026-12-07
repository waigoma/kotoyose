//! 子 turn の進捗と承認要求を、親の `LiveTurn` へ映す。
//! 映すのは「どの道具が今どの状態か」だけで、子の本文・道具の出力・入力は渡さない。
use super::tasks::{Mode, TaskStatus};
use crate::turns::LiveTurn;
use futures_util::StreamExt;
use kotoyose_domain::{TurnEvent, delegation::ComposeRequest};
use kotoyose_runtime::{ApprovalRegistry, redact::redact};
use std::{sync::Arc, time::Duration};

/// 1 件の子について親へ送る道具の進捗の上限。
const MAX_TOOL_UPDATES: usize = 32;
/// 映した承認要求が答えられたかを見直す間隔。
const APPROVAL_POLL: Duration = Duration::from_millis(200);

const IN_PROGRESS: &str = "in_progress";
const COMPLETED: &str = "completed";
const FAILED: &str = "failed";
const CANCELLED_SUMMARY: &str = "cancelled";

/// 親へ映す先と、進捗イベントに付く識別情報。
pub(super) struct Mirror {
    /// 親 turn。API キーの呼び出しには親がないので映さない。
    pub parent: Option<Arc<LiveTurn>>,
    pub approvals: Arc<ApprovalRegistry>,
    pub owner: String,
    pub conversation_key: String,
    pub label: String,
    pub mode: Mode,
    pub compose: Option<ComposeRequest>,
}

/// 子の終了までに見えた終端エラー。取り消しの判定と最終の進捗に使う。
pub(super) struct Followed {
    pub error_code: Option<String>,
}

impl Mirror {
    fn progress(&self, status: &str, summary: Option<String>) -> TurnEvent {
        TurnEvent::SubagentProgress {
            id: format!("delegate:{}", self.conversation_key),
            alias: self.label.clone(),
            status: status.into(),
            mode: Some(self.mode.as_str().to_owned()),
            summary: summary.map(|summary| redact(&summary, &[])),
            conversation_key: Some(self.conversation_key.clone()),
            compose: self.compose.clone(),
        }
    }

    fn send(&self, event: TurnEvent) {
        if let Some(parent) = &self.parent {
            parent.inject(event);
        }
    }

    /// 子の起動を知らせる。
    pub(super) fn started(&self) {
        self.send(self.progress(IN_PROGRESS, None));
    }

    /// 子の終了までイベントを追い、親へ映す。
    pub(super) async fn follow(&self, child: &LiveTurn) -> Followed {
        let events = child.subscribe(-1);
        futures_util::pin_mut!(events);
        let mut followed = Followed { error_code: None };
        let mut mirrored: Vec<String> = Vec::new();
        let mut sent = 0;
        let mut poll = tokio::time::interval(APPROVAL_POLL);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                next = events.next() => {
                    let Some((_, event)) = next else { break };
                    self.on_event(event, &mut sent, &mut mirrored, &mut followed);
                    self.forget_answered(&mut mirrored);
                }
                _ = poll.tick(), if !mirrored.is_empty() => self.forget_answered(&mut mirrored),
            }
        }
        // 子が終わったら、答えられないまま残った承認も親の一覧から外す。
        if let Some(parent) = &self.parent {
            for request_id in mirrored.drain(..) {
                parent.forget_approval(&request_id);
            }
        }
        followed
    }

    fn on_event(
        &self,
        event: TurnEvent,
        sent: &mut usize,
        mirrored: &mut Vec<String>,
        followed: &mut Followed,
    ) {
        match event {
            TurnEvent::ToolCall { title, status, .. } if *sent < MAX_TOOL_UPDATES => {
                *sent += 1;
                self.send(self.progress(IN_PROGRESS, Some(format!("{title} — {status}"))));
            }
            // 承認は ID で答えるので、親の一覧へ映せば親のチャットから答えられる。
            // 親自身の要求と見分けられるよう、題に子の名前を付ける。
            TurnEvent::PermissionRequest {
                request_id,
                tool_call_id,
                title,
                tool_kind,
            } => {
                mirrored.push(request_id.clone());
                self.send(TurnEvent::PermissionRequest {
                    request_id,
                    tool_call_id,
                    title: format!("{}: {title}", self.label),
                    tool_kind,
                });
            }
            TurnEvent::Error { code, .. } => followed.error_code = Some(code),
            _ => {}
        }
    }

    fn forget_answered(&self, mirrored: &mut Vec<String>) {
        let Some(parent) = &self.parent else { return };
        mirrored.retain(|request_id| {
            let pending = self.approvals.is_pending(&self.owner, request_id);
            if !pending {
                parent.forget_approval(request_id);
            }
            pending
        });
    }

    /// 終了を知らせる。取り消しは `failed` と `cancelled` で表す。
    pub(super) fn finished(
        &self,
        status: TaskStatus,
        followed: &Followed,
        limit_reason: Option<String>,
    ) {
        let event = match status {
            TaskStatus::Completed => self.progress(COMPLETED, None),
            TaskStatus::Cancelled => self.progress(
                FAILED,
                Some(limit_reason.unwrap_or_else(|| CANCELLED_SUMMARY.into())),
            ),
            TaskStatus::Running | TaskStatus::Failed => {
                self.progress(FAILED, followed.error_code.clone())
            }
        };
        self.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_progress_carries_the_mode() {
        for (mode, expected) in [(Mode::Async, "async"), (Mode::Sync, "sync")] {
            let mirror = Mirror {
                parent: None,
                approvals: Arc::new(ApprovalRegistry::default()),
                owner: "admin".into(),
                conversation_key: "child".into(),
                label: "worker".into(),
                compose: None,
                mode,
            };
            let mut json = serde_json::to_value(mirror.progress(IN_PROGRESS, None)).unwrap();
            assert_eq!(json["mode"], expected);
            json.as_object_mut().unwrap().remove("mode");
            let event: TurnEvent = serde_json::from_value(json).unwrap();
            assert!(matches!(
                event,
                TurnEvent::SubagentProgress { mode: None, .. }
            ));
        }
    }
}
