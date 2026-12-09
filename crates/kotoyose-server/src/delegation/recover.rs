//! 起動時に未配送の委譲結果を復元し、親の会話を起こす。
use super::{
    CancelReason, Notice, TaskStatus, snapshot_from_record,
    wake::{parent_background, parent_child_machine, settings_from_record},
};
use crate::{ADMIN_OWNER, AppState, child_hub::ChildFeature};
use chrono::Utc;
use futures_util::stream::{FuturesUnordered, StreamExt};
use kotoyose_storage::{InteractionRecord, sessions::meta};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{sync::Semaphore, time::Instant};

const LOOKBACK: chrono::Duration = chrono::Duration::days(7);
const RECONNECT_WAIT: Duration = Duration::from_secs(10 * 60);
const RECONNECT_POLL: Duration = Duration::from_secs(5);
const CONCURRENT_WAKES: usize = 4;

/// HTTP と Child の受け口の起動後に、管理者の未配送通知を復元する。
pub async fn recover(state: Arc<AppState>) {
    recover_with_slots(&state, &Semaphore::new(CONCURRENT_WAKES)).await;
}

async fn recover_with_slots(state: &Arc<AppState>, slots: &Semaphore) {
    let rows = match state
        .sessions
        .undelivered_async_children(ADMIN_OWNER, Utc::now() - LOOKBACK)
        .await
    {
        Ok(rows) => rows,
        Err(error) => {
            tracing::error!(%error, "loading undelivered delegation records failed");
            return;
        }
    };
    let mut conversations = BTreeMap::<String, Vec<_>>::new();
    for row in rows {
        if let Some(key) = row.metadata["parent_conversation_key"].as_str() {
            conversations.entry(key.into()).or_default().push(row);
        }
    }
    let mut staged = Vec::new();
    for (key, rows) in conversations {
        match stage_parent(state, &key, &rows).await {
            Ok(Some(parent)) => staged.push((key, rows, parent)),
            Ok(None) => {}
            Err(error) => tracing::error!(%error, "staging delegation notices failed"),
        }
    }
    let mut jobs: FuturesUnordered<_> = staged
        .into_iter()
        .map(|(key, rows, parent)| recover_parent(state, slots, key, rows, parent))
        .collect();
    while let Some(result) = jobs.next().await {
        if let Err(error) = result {
            tracing::error!(%error, "restoring delegation notices failed");
        }
    }
}

/// 会話予約を待たずに、次の送信で通知を渡せる状態にする。
async fn stage_parent(
    state: &AppState,
    key: &str,
    children: &[InteractionRecord],
) -> kotoyose_storage::error::Result<Option<InteractionRecord>> {
    let delegation = &state.delegation;
    let _barrier = delegation.delivery_barrier.lock().await;
    if delegation.is_forgotten(ADMIN_OWNER, key) {
        return Ok(None);
    }
    let Some(parent) = state.sessions.latest_parent_turn(ADMIN_OWNER, key).await? else {
        return Ok(None);
    };
    let notices = undelivered_notices(state, children).await?;
    if notices.is_empty() {
        return Ok(None);
    }
    for mut notice in notices {
        notice.wake = false;
        delegation.notify(ADMIN_OWNER, key, notice);
    }
    Ok(Some(parent))
}

async fn recover_parent(
    state: &Arc<AppState>,
    slots: &Semaphore,
    key: String,
    children: Vec<InteractionRecord>,
    parent: InteractionRecord,
) -> kotoyose_storage::error::Result<()> {
    let delegation = &state.delegation;
    let settings = settings_from_record(&parent);
    let child = if let Ok((settings, _)) = &settings {
        let config = state.config.read().await;
        (parent_background(&config, settings).auto_wake != 0)
            .then(|| parent_child_machine(&config, settings))
            .flatten()
    } else {
        None
    };
    // 再接続待ちの会話は、起床の枠を使わない。
    let online = match &child {
        Some(child) => wait_for_child(state, child).await,
        _ => true,
    };
    let _slot = slots
        .acquire()
        .await
        .expect("recovery semaphore stays open");
    let Ok(lease) = state.turns.reserve(ADMIN_OWNER, &key) else {
        return Ok(());
    };
    if !same_parent(state, &key, parent.id).await? {
        return Ok(());
    }
    let notices = undelivered_notices(state, &children).await?;
    if notices.is_empty() {
        return Ok(());
    }
    match settings {
        Ok((settings, chain)) => delegation.parent_started(ADMIN_OWNER, &key, settings, chain),
        Err(error) => {
            delegation.record_wake_error(ADMIN_OWNER, &key, error);
            return Ok(());
        }
    };
    if !online {
        delegation.record_wake_error(
            ADMIN_OWNER,
            &key,
            format!(
                "Child '{}' did not reconnect within 10 minutes.",
                child.expect("offline Child")
            ),
        );
    } else {
        delegation.enable_recovered_wakes(ADMIN_OWNER, &key, &notices);
        // 枠は起動処理だけに使い、実行中のターンは会話予約で守る。
        delegation
            .wake_reserved(state.clone(), ADMIN_OWNER, &key, lease)
            .await;
    }
    Ok(())
}

/// 会話予約の保持中に、削除や別の親ターンが割り込んでいないか確かめる。
async fn same_parent(
    state: &AppState,
    key: &str,
    id: i64,
) -> kotoyose_storage::error::Result<bool> {
    if state.delegation.is_forgotten(ADMIN_OWNER, key) {
        return Ok(false);
    }
    Ok(state
        .sessions
        .latest_parent_turn(ADMIN_OWNER, key)
        .await?
        .is_some_and(|latest| latest.id == id))
}

/// 待機中に受け渡した結果を再配送しないよう、元の行と配送時刻を照合する。
async fn undelivered_notices(
    state: &AppState,
    children: &[InteractionRecord],
) -> kotoyose_storage::error::Result<Vec<Notice>> {
    let mut notices = Vec::new();
    for child in children {
        let Some(id) = child.metadata[meta::TASK_ID].as_str() else {
            continue;
        };
        let Some(current) = state.sessions.find_delegation(id).await? else {
            continue;
        };
        if current.id == child.id && current.metadata.get(meta::DELIVERED_AT).is_none() {
            notices.push(notice_from_record(&current, id));
        }
    }
    Ok(notices)
}

fn child_is_offline(state: &AppState, child: &str) -> bool {
    state
        .child_hub
        .child_feature(child, kotoyose_protocol::delegation_relay::FEATURE)
        == ChildFeature::Offline
}

async fn wait_for_child(state: &AppState, child: &str) -> bool {
    let deadline = Instant::now() + RECONNECT_WAIT;
    while child_is_offline(state, child) {
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        tokio::time::sleep_until((now + RECONNECT_POLL).min(deadline)).await;
    }
    true
}

fn notice_from_record(row: &InteractionRecord, id: &str) -> Notice {
    let snapshot = snapshot_from_record(row);
    let status = match snapshot["status"].as_str() {
        Some("cancelled") => TaskStatus::Cancelled,
        Some("completed") => TaskStatus::Completed,
        _ => TaskStatus::Failed,
    };
    let error = snapshot["error"].as_str().map(str::to_owned);
    Notice {
        task_id: id.into(),
        label: super::console::recorded_label(row).to_owned(),
        conversation_id: row.conversation_key.clone().unwrap_or_default(),
        status,
        text: snapshot["text"].as_str().unwrap_or_default().into(),
        wake: ![CancelReason::Owner, CancelReason::HostUpdate]
            .iter()
            .any(|reason| row.metadata[meta::CANCEL_REASON].as_str() == Some(&reason.text())),
        error,
        worktree: snapshot.get("worktree").cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn owner_send_gets_the_fifth_hosts_notice_while_all_slots_are_taken() {
        use crate::{
            AdminAuthConfig,
            turn_start::{TurnOrigin, TurnStart, start_turn},
        };
        use kotoyose_domain::{ConfigV2, TurnEvent};
        use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
        use kotoyose_storage::StoragePool;
        use serde_json::json;

        struct Driver;

        #[async_trait::async_trait]
        impl AgentDriver for Driver {
            async fn run_turn(&self, _: TurnRequest) -> Result<TurnStream, RuntimeError> {
                Ok(Box::pin(futures_util::stream::iter([TurnEvent::Done {
                    runtime_session_id: None,
                    finish_reason: "stop".into(),
                }])))
            }
        }

        let config = ConfigV2::from_yaml_str(
            "
version: 2
connections:
  local: {driver: openai, auth: {kind: local_llm, base_url: 'http://localhost:9'}}
aliases:
  fast: {connection: local, model: test}
",
        )
        .unwrap();
        let state = AppState::with_drivers(
            config,
            None,
            StoragePool::memory(),
            AdminAuthConfig::new("admin", None),
            None,
            [("local".into(), Arc::new(Driver) as Arc<dyn AgentDriver>)].into(),
        );
        let start = |key: &str| TurnStart {
            policy: None,
            owner: ADMIN_OWNER.into(),
            conversation_key: key.into(),
            body: serde_json::from_value(json!({
                "model":"fast", "stream":true,
                "messages":[{"role":"user","content":"hello"}],
            }))
            .unwrap(),
            approvals: false,
            origin: TurnOrigin::Direct,
            default_timeout_seconds: None,
        };
        let keys = ["host-a", "host-b", "host-c", "host-d", "host-e"];
        for key in keys {
            let parent = state
                .sessions
                .record_received(InteractionRecord {
                    api_key_name: Some(ADMIN_OWNER.into()),
                    conversation_key: Some(key.into()),
                    metadata: json!({"turn_settings":{"model":"fast","approvals":false}}),
                    ..Default::default()
                })
                .await
                .unwrap();
            state
                .sessions
                .record_completed(parent, "", None, None)
                .await
                .unwrap();
            let child = state
                .sessions
                .record_received(InteractionRecord {
                    api_key_name: Some(ADMIN_OWNER.into()),
                    conversation_key: Some(format!("{key}-child")),
                    metadata: json!({
                        "agent_origin": "subagent",
                        "parent_conversation_key": key,
                        "delegation_scope": "grant",
                        "delegation_mode": "async",
                        "delegation_task_id": key,
                    }),
                    ..Default::default()
                })
                .await
                .unwrap();
            state
                .sessions
                .record_completed(child, "child result", None, None)
                .await
                .unwrap();
        }

        let slots = Semaphore::new(CONCURRENT_WAKES);
        let permits = slots.try_acquire_many(CONCURRENT_WAKES as u32).unwrap();
        let mut recovery = std::pin::pin!(recover_with_slots(&state, &slots));
        assert!(futures_util::poll!(&mut recovery).is_pending());

        let turn = start_turn(state.clone(), start("host-e")).await.unwrap();
        turn.wait_end().await;
        let row = state
            .sessions
            .latest_parent_turn(ADMIN_OWNER, "host-e")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.metadata[meta::NOTICES][0]["task_id"], "host-e");
        assert!(row.metadata[meta::TURN_ORIGIN].is_null());

        drop(permits);
        recovery.await;
        let latest = state
            .sessions
            .latest_parent_turn(ADMIN_OWNER, "host-e")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(latest.id, row.id);
    }

    #[test]
    fn a_recovered_notice_keeps_the_recorded_agent_label() {
        let row = InteractionRecord {
            model: "adhoc:test".into(),
            metadata: serde_json::json!({"delegation_label": "reader"}),
            ..Default::default()
        };
        assert_eq!(notice_from_record(&row, "task").label, "reader");
        let unlabeled = InteractionRecord {
            model: "adhoc:test".into(),
            ..Default::default()
        };
        assert_eq!(notice_from_record(&unlabeled, "task").label, "adhoc:test");
    }

    #[test]
    fn startup_reports_a_restart_as_cancelled() {
        let row = InteractionRecord {
            status: "failed".into(),
            error_message: Some(kotoyose_storage::RESTART_REASON.into()),
            ..Default::default()
        };
        let notice = notice_from_record(&row, "restart-task");
        assert_eq!(notice.status, TaskStatus::Cancelled);
        assert_eq!(notice.error, Some(CancelReason::HostRestart.text()));
        assert!(notice.wake);
    }
}
