//! interaction のメタデータに残した委譲の記録を読み書きする。

use super::{InteractionRecord, SessionRepository, decode_interaction};
use crate::error::{Result, StorageError};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::cmp::Reverse;

/// interaction に保存する委譲と起床のメタデータキー。
pub mod meta {
    pub const TASK_ID: &str = "delegation_task_id";
    pub const MODE: &str = "delegation_mode";
    pub const SCOPE: &str = "delegation_scope";
    pub const DELIVERED_AT: &str = "delivered_at";
    pub const WORKTREE: &str = "worktree";
    pub const TURN_ORIGIN: &str = "turn_origin";
    pub const WAKE_CHAIN: &str = "wake_chain";
    pub const TURN_SETTINGS: &str = "turn_settings";
    pub const NOTICES: &str = "wake_notices";
    pub const CANCEL_REASON: &str = "cancel_reason";
}

impl SessionRepository {
    /// JSON オブジェクトのトップレベルのキーだけを上書きする。
    pub async fn merge_interaction_metadata(&self, id: i64, patch: &Value) -> Result<()> {
        let fields = patch
            .as_object()
            .ok_or(StorageError::Invalid("metadata patch must be an object"))?;
        if let Some(pool) = self.storage().postgres() {
            sqlx::query(
                "UPDATE kotoyose.interactions
                 SET metadata = (CASE WHEN jsonb_typeof(metadata) = 'object'
                                      THEN metadata ELSE '{}'::jsonb END) || $2
                 WHERE id = $1",
            )
            .bind(id)
            .bind(patch)
            .execute(pool)
            .await?;
        } else {
            let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
            if let Some(row) = memory.interactions.iter_mut().find(|row| row.id == id) {
                let mut metadata = row
                    .metadata
                    .as_object_mut()
                    .map(std::mem::take)
                    .unwrap_or_default();
                metadata.extend(fields.clone());
                row.metadata = Value::Object(metadata);
            }
        }
        Ok(())
    }

    /// task ID で未削除の記録を引く。呼び出し元で主体を確認する。
    pub async fn find_delegation(&self, task_id: &str) -> Result<Option<InteractionRecord>> {
        if let Some(pool) = self.storage().postgres() {
            let row: Option<(Value,)> = sqlx::query_as(
                "SELECT to_jsonb(i) FROM kotoyose.interactions i
                 WHERE deleted_at IS NULL AND metadata->'delegation_task_id' = to_jsonb($1::text)
                 ORDER BY received_at DESC, id DESC LIMIT 1",
            )
            .bind(task_id)
            .fetch_optional(pool)
            .await?;
            row.map(|(value,)| decode_interaction(value)).transpose()
        } else {
            Ok(self
                .memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .interactions
                .iter()
                .filter(|row| {
                    row.deleted_at.is_none()
                        && row.metadata[meta::TASK_ID].as_str() == Some(task_id)
                })
                .max_by_key(|row| (row.received_at, row.id))
                .cloned())
        }
    }

    /// 指定主体の会話の起点を返す。後続ターンの metadata は所有権の判定に使わない。
    pub async fn first_conversation_interaction(
        &self,
        owner: &str,
        key: &str,
    ) -> Result<Option<InteractionRecord>> {
        if let Some(pool) = self.storage().postgres() {
            let row: Option<(Value,)> = sqlx::query_as(
                "SELECT to_jsonb(i) FROM kotoyose.interactions i
                 WHERE api_key_name = $1 AND conversation_key = $2 AND deleted_at IS NULL
                 ORDER BY received_at, id LIMIT 1",
            )
            .bind(owner)
            .bind(key)
            .fetch_optional(pool)
            .await?;
            row.map(|(value,)| decode_interaction(value)).transpose()
        } else {
            Ok(self
                .memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .interactions
                .iter()
                .filter(|row| {
                    row.api_key_name.as_deref() == Some(owner)
                        && row.conversation_key.as_deref() == Some(key)
                        && row.deleted_at.is_none()
                })
                .min_by_key(|row| (row.received_at, row.id))
                .cloned())
        }
    }

    /// 指定した task の未配送行だけに時刻を書き、更新件数を返す。
    pub async fn mark_delegations_delivered(
        &self,
        task_ids: &[String],
        at: DateTime<Utc>,
    ) -> Result<u64> {
        if let Some(pool) = self.storage().postgres() {
            Ok(sqlx::query(
                "UPDATE kotoyose.interactions SET metadata = metadata || $2
                 WHERE jsonb_typeof(metadata->'delegation_task_id') = 'string'
                   AND metadata->>'delegation_task_id' = ANY($1)
                   AND NOT (metadata ? 'delivered_at')",
            )
            .bind(task_ids)
            .bind(json!({meta::DELIVERED_AT: at}))
            .execute(pool)
            .await?
            .rows_affected())
        } else {
            self.mark_matching_delivered(at, |row| {
                row.metadata[meta::TASK_ID]
                    .as_str()
                    .is_some_and(|id| task_ids.iter().any(|task_id| task_id == id))
            })
        }
    }

    /// 指定時刻以降に受け付けた、終了済みで未配送の非同期 grant 委譲を返す。
    pub async fn undelivered_async_children(
        &self,
        owner: &str,
        since: DateTime<Utc>,
    ) -> Result<Vec<InteractionRecord>> {
        if let Some(pool) = self.storage().postgres() {
            let rows: Vec<(Value,)> = sqlx::query_as(
                "SELECT to_jsonb(i) FROM kotoyose.interactions i
                 WHERE api_key_name = $1 AND received_at >= $2 AND deleted_at IS NULL
                   AND metadata->>'delegation_scope' = 'grant' AND metadata->>'delegation_mode' = 'async'
                   AND jsonb_typeof(metadata->'delegation_task_id') = 'string'
                   AND NOT (metadata ? 'delivered_at') AND status <> 'in_progress'
                 ORDER BY received_at, id",
            )
            .bind(owner)
            .bind(since)
            .fetch_all(pool)
            .await?;
            rows.into_iter()
                .map(|(value,)| decode_interaction(value))
                .collect()
        } else {
            let mut rows: Vec<_> = self
                .memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .interactions
                .iter()
                .filter(|row| {
                    row.api_key_name.as_deref() == Some(owner)
                        && row.received_at >= since
                        && row.deleted_at.is_none()
                        && row.metadata[meta::SCOPE].as_str() == Some("grant")
                        && row.metadata[meta::MODE].as_str() == Some("async")
                        && row.metadata[meta::TASK_ID].is_string()
                        && row.metadata.get(meta::DELIVERED_AT).is_none()
                        && row.status != "in_progress"
                })
                .cloned()
                .collect();
            rows.sort_by_key(|row| (row.received_at, row.id));
            Ok(rows)
        }
    }

    /// 同じ主体と会話の未削除の親ターンを受信時刻の降順で 1 件返す。
    pub async fn latest_parent_turn(
        &self,
        owner: &str,
        conversation_key: &str,
    ) -> Result<Option<InteractionRecord>> {
        if let Some(pool) = self.storage().postgres() {
            let row: Option<(Value,)> = sqlx::query_as(
                "SELECT to_jsonb(i) FROM kotoyose.interactions i
                 WHERE api_key_name = $1 AND conversation_key = $2 AND deleted_at IS NULL
                   AND metadata->>'agent_origin' IS DISTINCT FROM 'subagent'
                 ORDER BY received_at DESC, id DESC LIMIT 1",
            )
            .bind(owner)
            .bind(conversation_key)
            .fetch_optional(pool)
            .await?;
            row.map(|(value,)| decode_interaction(value)).transpose()
        } else {
            Ok(self
                .memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .interactions
                .iter()
                .filter(|row| {
                    row.api_key_name.as_deref() == Some(owner)
                        && row.conversation_key.as_deref() == Some(conversation_key)
                        && row.deleted_at.is_none()
                        && row.metadata["agent_origin"].as_str() != Some("subagent")
                })
                .max_by_key(|row| (row.received_at, row.id))
                .cloned())
        }
    }

    /// 指定の親会話に属する未配送の grant の子を配送済みにする。
    pub async fn suppress_children_of(
        &self,
        owner: &str,
        parent_conversation_key: &str,
        at: DateTime<Utc>,
    ) -> Result<u64> {
        if let Some(pool) = self.storage().postgres() {
            Ok(sqlx::query(
                "UPDATE kotoyose.interactions SET metadata = metadata || $3
                 WHERE api_key_name = $1 AND metadata->'parent_conversation_key' = to_jsonb($2::text)
                   AND metadata->>'delegation_scope' = 'grant' AND metadata->>'agent_origin' = 'subagent'
                   AND NOT (metadata ? 'delivered_at')",
            )
            .bind(owner)
            .bind(parent_conversation_key)
            .bind(json!({meta::DELIVERED_AT: at}))
            .execute(pool)
            .await?
            .rows_affected())
        } else {
            self.mark_matching_delivered(at, |row| {
                belongs_to_grant_parent(row, owner, parent_conversation_key)
                    && row.metadata["agent_origin"].as_str() == Some("subagent")
            })
        }
    }

    /// 指定の親会話に属する未削除の grant の委譲記録を新しい順に返す。
    pub async fn children_of(
        &self,
        owner: &str,
        parent_conversation_key: &str,
        limit: i64,
    ) -> Result<Vec<InteractionRecord>> {
        if limit < 0 {
            return Err(StorageError::Invalid("limit must be nonnegative"));
        }
        if let Some(pool) = self.storage().postgres() {
            let rows: Vec<(Value,)> = sqlx::query_as(
                "SELECT to_jsonb(i) FROM kotoyose.interactions i
                 WHERE api_key_name = $1 AND metadata->'parent_conversation_key' = to_jsonb($2::text)
                   AND metadata->>'delegation_scope' = 'grant' AND deleted_at IS NULL
                   AND jsonb_typeof(metadata->'delegation_task_id') = 'string'
                 ORDER BY received_at DESC, id DESC LIMIT $3",
            )
            .bind(owner)
            .bind(parent_conversation_key)
            .bind(limit)
            .fetch_all(pool)
            .await?;
            rows.into_iter()
                .map(|(value,)| decode_interaction(value))
                .collect()
        } else {
            let memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
            let mut rows: Vec<_> = memory
                .interactions
                .iter()
                .filter(|row| {
                    belongs_to_grant_parent(row, owner, parent_conversation_key)
                        && row.deleted_at.is_none()
                        && row.metadata[meta::TASK_ID].is_string()
                })
                .collect();
            rows.sort_by_key(|row| Reverse((row.received_at, row.id)));
            rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
            Ok(rows.into_iter().cloned().collect())
        }
    }

    // 判定と更新を同じロック内で行い、初回の配送時刻を保持する。
    fn mark_matching_delivered(
        &self,
        at: DateTime<Utc>,
        matches: impl Fn(&InteractionRecord) -> bool,
    ) -> Result<u64> {
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let mut updated = 0;
        for row in &mut memory.interactions {
            if matches(row)
                && let Some(metadata) = row.metadata.as_object_mut()
                && !metadata.contains_key(meta::DELIVERED_AT)
            {
                metadata.insert(meta::DELIVERED_AT.into(), json!(at));
                updated += 1;
            }
        }
        Ok(updated)
    }
}

fn belongs_to_grant_parent(row: &InteractionRecord, owner: &str, parent: &str) -> bool {
    row.api_key_name.as_deref() == Some(owner)
        && row.metadata["parent_conversation_key"].as_str() == Some(parent)
        && row.metadata[meta::SCOPE].as_str() == Some("grant")
}
