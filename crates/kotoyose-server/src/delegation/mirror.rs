//! 子 turn の進捗と承認要求を、親の `LiveTurn` へ映す。
//! 映すのは「どの道具が今どの状態か」だけで、子の本文・道具の出力・入力は渡さない。
use super::{
    grants::Scope,
    tasks::{Mode, Task, TaskStatus},
};
use crate::turns::LiveTurn;
use futures_util::StreamExt;
use kotoyose_domain::{TurnEvent, delegation::ComposeRequest};
use kotoyose_runtime::{ApprovalRegistry, redact::redact};
use serde_json::{Value, json};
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

/// 子の承認要求と、最後に映した親ターン。
pub(super) struct MirroredApproval {
    event: TurnEvent,
    parent: Option<Arc<LiveTurn>>,
}

impl MirroredApproval {
    fn request_id(&self) -> &str {
        let TurnEvent::PermissionRequest { request_id, .. } = &self.event else {
            unreachable!()
        };
        request_id
    }

    pub(super) fn pending(&self, registry: &ApprovalRegistry, owner: &str) -> bool {
        registry.is_pending(owner, self.request_id())
    }

    pub(super) fn row(&self, registry: &ApprovalRegistry, owner: &str) -> Option<Value> {
        let TurnEvent::PermissionRequest {
            request_id,
            title,
            tool_kind,
            ..
        } = &self.event
        else {
            return None;
        };
        self.pending(registry, owner)
            .then(|| json!({"request_id": request_id, "title": title, "tool_kind": tool_kind}))
    }

    pub(super) fn project(&mut self, parent: &Arc<LiveTurn>, label: &str) {
        if self
            .parent
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, parent))
        {
            return;
        }
        let mut event = self.event.clone();
        if let TurnEvent::PermissionRequest { title, .. } = &mut event {
            *title = format!("{label}: {title}");
        }
        if parent.inject(event) {
            self.clear();
            self.parent = Some(parent.clone());
        }
    }

    fn clear(&mut self) {
        if let Some(parent) = self.parent.take() {
            parent.forget_approval(self.request_id());
        }
    }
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
    pub(super) async fn follow(&self, task: &Task, child: &LiveTurn) -> Followed {
        let events = child.subscribe(-1);
        futures_util::pin_mut!(events);
        let mut followed = Followed { error_code: None };
        let mut sent = 0;
        let mut poll = tokio::time::interval(APPROVAL_POLL);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                next = events.next() => {
                    let Some((_, event)) = next else { break };
                    self.on_event(task, event, &mut sent, &mut followed);
                    self.forget_answered(task);
                }
                _ = poll.tick(), if task.has_approvals() => self.forget_answered(task),
            }
        }
        // 子が終わったら、答えられないまま残った承認も親の一覧から外す。
        for mut approval in task.display.lock().unwrap().approvals.drain(..) {
            approval.clear();
        }
        followed
    }

    fn on_event(&self, task: &Task, event: TurnEvent, sent: &mut usize, followed: &mut Followed) {
        match event {
            TurnEvent::ToolCall { title, status, .. } => {
                task.display.lock().unwrap().tool = Some(json!({"title": title, "status": status}));
                if *sent < MAX_TOOL_UPDATES {
                    *sent += 1;
                    self.send(self.progress(IN_PROGRESS, Some(format!("{title} — {status}"))));
                }
            }
            event @ TurnEvent::PermissionRequest { .. } => {
                let mut display = task.display.lock().unwrap();
                let mut approval = MirroredApproval {
                    event,
                    parent: None,
                };
                let parent = match (&task.scope, task.mode) {
                    (Scope::Conversation { owner, key }, Mode::Async) => {
                        task.live_parent(owner, key)
                    }
                    _ => self.parent.clone(),
                };
                if approval.pending(&self.approvals, &self.owner) {
                    if let Some(parent) = parent {
                        approval.project(&parent, &self.label);
                    }
                    display.approvals.push(approval);
                }
            }
            TurnEvent::Error { code, .. } => followed.error_code = Some(code),
            _ => {}
        }
    }

    fn forget_answered(&self, task: &Task) {
        task.display
            .lock()
            .unwrap()
            .approvals
            .retain_mut(|approval| {
                let pending = approval.pending(&self.approvals, &self.owner);
                if !pending {
                    approval.clear();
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
