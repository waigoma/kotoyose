//! Console 用に会話の子・承認・配送状況を集約する。
use super::{
    CANCEL_WAIT, CancelReason, Delegation, grants::Scope, record_matches, snapshot_from_record,
    tasks::Mode, wake::parent_background,
};
use crate::{
    ADMIN_OWNER,
    state::AppState,
    turns::{LastWake, LiveTurn},
};
use kotoyose_domain::BackgroundSettings;
use kotoyose_runtime::ApprovalRegistry;
use kotoyose_storage::{InteractionRecord, StorageError, meta};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

#[derive(Default, Serialize)]
pub(crate) struct ConversationSummary {
    running: usize,
    approvals: usize,
    pending_notices: usize,
    parent_turn_id: Option<String>,
    last_wake: Option<LastWake>,
}

impl Delegation {
    /// 台帳と永続化した子の行を task ID で重ねる。
    pub(crate) async fn conversation_agents(
        &self,
        state: &AppState,
        key: &str,
    ) -> Result<Value, StorageError> {
        let owner = ADMIN_OWNER;
        let scope = Scope::Conversation {
            owner: owner.into(),
            key: key.into(),
        };
        let tasks = self.book.lock().unwrap().tasks_in(&scope);
        let mut rows: HashMap<_, _> = self
            .sessions
            .children_of(owner, key, 50)
            .await?
            .into_iter()
            .filter_map(|record| {
                Some((
                    record.metadata[meta::TASK_ID].as_str()?.to_owned(),
                    recorded_row(&record),
                ))
            })
            .collect();
        for task in tasks {
            let mut row = task.agent_row(&state.approvals, owner);
            if rows
                .get(&task.id)
                .is_some_and(|recorded| recorded["delivered"] == true)
            {
                row["delivered"] = json!(true);
            }
            rows.insert(task.id.clone(), row);
        }
        let mut agents: Vec<_> = rows.into_values().collect();
        // 台帳と DB の時刻表記が違うため、文字列ではなく時刻として比べる。
        let started = |row: &Value| {
            row["started_at"]
                .as_str()
                .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        };
        agents.sort_unstable_by(|left, right| {
            started(right)
                .cmp(&started(left))
                .then_with(|| left["task_id"].as_str().cmp(&right["task_id"].as_str()))
        });
        let (settings, count) = self
            .last_parent(owner, key)
            .await
            .map(|(settings, count)| (Some(settings), count))
            .unwrap_or_default();
        let limit = {
            let config = state.config.read().await;
            // 親の設定が分からないときは既定の連続回数 (30) を返す。
            settings
                .as_ref()
                .map_or(BackgroundSettings::default(), |settings| {
                    parent_background(&config, settings)
                })
                .auto_wake
        };
        let (stopped, wake_error) = self.wake_status(owner, key);
        let pending = self
            .notices
            .lock()
            .unwrap()
            .pending
            .get(&(owner.into(), key.into()))
            .map_or(0, Vec::len);
        Ok(json!({
            "agents": agents, "pending_notices": pending,
            "chain": {"count": count, "limit": limit, "stopped": stopped},
            "wake_error": wake_error, "parent_turn_id": state.turns.live_parent(owner, key).map(|turn| turn.turn_id.clone()),
        }))
    }

    /// 実行中の子と未配送の通知を数え、直近の自動起動も添える。
    pub(crate) fn agents_summary(&self, state: &AppState) -> BTreeMap<String, ConversationSummary> {
        let owner = ADMIN_OWNER;
        let mut conversations = BTreeMap::<String, ConversationSummary>::new();
        let tasks = self.book.lock().unwrap().owned_tasks(owner);
        for task in tasks {
            let Scope::Conversation { key, .. } = &task.scope else {
                continue;
            };
            if !task.is_running() {
                continue;
            }
            let conversation = conversations.entry(key.clone()).or_default();
            conversation.running += 1;
            conversation.approvals += task
                .display
                .lock()
                .unwrap()
                .approvals
                .iter()
                .filter(|approval| approval.pending(&state.approvals, owner))
                .count();
        }
        for ((name, key), notices) in &self.notices.lock().unwrap().pending {
            if name == owner && !notices.is_empty() {
                conversations
                    .entry(key.clone())
                    .or_default()
                    .pending_notices = notices.len();
            }
        }
        for (key, wake) in state.turns.recent_wakes(owner) {
            conversations.entry(key).or_default().last_wake = Some(wake);
        }
        for (key, conversation) in &mut conversations {
            conversation.parent_turn_id = state
                .turns
                .live_parent(owner, key)
                .map(|turn| turn.turn_id.clone());
        }
        conversations
    }

    /// オーナーの停止理由で取り消し、通知は次の送信に残す。
    pub(crate) async fn owner_cancel(&self, task_id: &str) -> Result<Option<Value>, StorageError> {
        let task = self
            .book
            .lock()
            .unwrap()
            .owned_tasks(ADMIN_OWNER)
            .into_iter()
            .find(|task| task.id == task_id);
        if let Some(task) = task {
            if task.is_running() {
                task.cancel_for(CancelReason::Owner);
                let _ = tokio::time::timeout(CANCEL_WAIT, task.wait()).await;
            }
            return Ok(Some(task.snapshot()));
        }
        Ok(self
            .sessions
            .find_delegation(task_id)
            .await?
            .filter(|record| {
                record.status != "in_progress"
                    && record.metadata["parent_conversation_key"]
                        .as_str()
                        .is_some_and(|key| {
                            record_matches(
                                &Scope::Conversation {
                                    owner: ADMIN_OWNER.into(),
                                    key: key.into(),
                                },
                                record,
                            )
                        })
            })
            .map(|record| snapshot_from_record(&record)))
    }

    /// 新しい親ターンへ、非同期の子が保持している未回答の承認を映す。
    pub(crate) fn project_approvals(
        &self,
        owner: &str,
        key: &str,
        turn: &Arc<LiveTurn>,
        registry: &ApprovalRegistry,
    ) {
        let scope = Scope::Conversation {
            owner: owner.into(),
            key: key.into(),
        };
        let tasks = self.book.lock().unwrap().tasks_in(&scope);
        for task in tasks.into_iter().filter(|task| task.mode == Mode::Async) {
            if let Some((label, _)) = task.presentation.get() {
                for approval in &mut task.display.lock().unwrap().approvals {
                    if approval.pending(registry, owner) {
                        approval.project(turn, label);
                    }
                }
            }
        }
    }
}

/// 子の表示名。記録した名前がなければモデル名で補う。
pub(super) fn recorded_label(record: &InteractionRecord) -> &str {
    record.metadata["delegation_label"]
        .as_str()
        .unwrap_or(&record.model)
}

/// 台帳の保持期間が過ぎた子の表示を interaction から復元する。
fn recorded_row(record: &InteractionRecord) -> Value {
    let snapshot = snapshot_from_record(record);
    json!({
        "task_id": snapshot["task_id"], "conversation_id": snapshot["conversation_id"],
        "label": recorded_label(record),
        "compose": record.metadata["delegation_compose"],
        "status": if record.status == "in_progress" { json!("running") } else { snapshot["status"].clone() },
        "started_at": record.received_at, "ended_at": record.completed_at, "tool": null,
        "approvals": [], "delivered": record.metadata[meta::DELIVERED_AT].is_string(), "error": snapshot["error"],
    })
}
