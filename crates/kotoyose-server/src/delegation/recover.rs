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
    let slots = Semaphore::new(CONCURRENT_WAKES);
    let mut jobs: FuturesUnordered<_> = conversations
        .into_iter()
        .map(|(key, rows)| recover_parent(&state, &slots, key, rows))
        .collect();
    while let Some(result) = jobs.next().await {
        if let Err(error) = result {
            tracing::error!(%error, "restoring delegation notices failed");
        }
    }
}

async fn recover_parent(
    state: &Arc<AppState>,
    slots: &Semaphore,
    key: String,
    children: Vec<InteractionRecord>,
) -> kotoyose_storage::error::Result<()> {
    let delegation = &state.delegation;
    if delegation.is_forgotten(ADMIN_OWNER, &key) {
        return Ok(());
    }
    let Some(parent) = state.sessions.latest_parent_turn(ADMIN_OWNER, &key).await? else {
        return Ok(());
    };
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
        Some(child) if child_is_offline(state, child) => {
            // 待っている間も、管理者からの送信には通知を渡せるようにする。
            {
                let Ok(_lease) = state.turns.reserve(ADMIN_OWNER, &key) else {
                    return Ok(());
                };
                if !same_parent(state, &key, parent.id).await? {
                    return Ok(());
                }
                for mut notice in undelivered_notices(state, &children).await? {
                    notice.wake = false;
                    delegation.notify(ADMIN_OWNER, &key, notice);
                }
            }
            wait_for_child(state, child).await
        }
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
    for mut notice in notices {
        notice.wake &= online;
        delegation.notify(ADMIN_OWNER, &key, notice);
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
    } else if let Some(turn) = delegation
        .wake_reserved(state.clone(), ADMIN_OWNER, &key, lease)
        .await
    {
        turn.wait_end().await;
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
        label: row.model.clone(),
        conversation_id: row.conversation_key.clone().unwrap_or_default(),
        status,
        text: snapshot["text"].as_str().unwrap_or_default().into(),
        wake: row.metadata[meta::CANCEL_REASON].as_str() != Some(&CancelReason::Owner.text()),
        error,
        worktree: snapshot.get("worktree").cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
