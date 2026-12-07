use super::{InteractionRecord, SessionRepository};
use crate::error::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForkKind {
    #[default]
    Handoff,
    Rewind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForkMode {
    #[default]
    Handoff,
    Native,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HandoffRecord {
    /// 分岐時点の履歴。旧レコードには存在しない。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Vec<KeptTurn>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept_truncated: bool,
    /// 初回の完了前に中断した場合に再分岐するための位置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_from: Option<kotoyose_domain::rewind::ForkFrom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_driver: Option<kotoyose_domain::Driver>,
    #[serde(default)]
    pub kind: ForkKind,
    #[serde(default)]
    pub mode: ForkMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_before: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_preview: Option<String>,
    pub source_session: String,
    #[serde(default)]
    pub source_owner: Option<String>,
    #[serde(default)]
    pub source_provider: Option<String>,
    #[serde(default)]
    pub source_runtime_session_id: Option<String>,
    pub from: String,
    pub to: String,
    pub turns_total: usize,
    pub turns_included: usize,
    pub tail: String,
    pub tail_bytes: usize,
    pub origins: std::collections::BTreeSet<Option<String>>,
    pub file: Option<String>,
    pub file_reason: Option<String>,
    pub cwd: Option<String>,
    pub place: String,
    pub created_at: DateTime<Utc>,
}

/// 履歴の表示、モデル入力、再分岐に必要な項目だけを保存する。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KeptTurn {
    pub id: i64,
    pub prompt: String,
    pub response: Option<String>,
    pub status: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_turn_ref: Option<String>,
    pub metadata: serde_json::Value,
}

impl From<&InteractionRecord> for KeptTurn {
    fn from(row: &InteractionRecord) -> Self {
        let metadata = ["messages", "origin_hint", "run_target", "rewind_target"]
            .into_iter()
            .filter_map(|key| {
                row.metadata
                    .get(key)
                    .map(|value| (key.into(), value.clone()))
            })
            .collect();
        Self {
            id: row.id,
            prompt: row.prompt.clone(),
            response: row.response.clone(),
            status: row.status.clone(),
            model: row.model.clone(),
            metadata: serde_json::Value::Object(metadata),
            provider: row.provider.clone(),
            runtime_session_id: row.runtime().map(str::to_owned),
            runtime_turn_ref: row.runtime_turn_ref.clone(),
        }
    }
}

impl From<&KeptTurn> for InteractionRecord {
    fn from(row: &KeptTurn) -> Self {
        Self {
            id: row.id,
            prompt: row.prompt.clone(),
            response: row.response.clone(),
            status: row.status.clone(),
            model: row.model.clone(),
            metadata: row.metadata.clone(),
            provider: row.provider.clone(),
            runtime_session_id: row.runtime_session_id.clone(),
            runtime_turn_ref: row.runtime_turn_ref.clone(),
            ..Self::default()
        }
    }
}

impl SessionRepository {
    pub async fn handoff(&self, key: &str, owner: &str) -> Result<Option<HandoffRecord>> {
        if let Some(pool) = self.pool.postgres() {
            let record: Option<Json<HandoffRecord>> = sqlx::query_scalar(
                "SELECT record FROM kotoyose.handoffs WHERE conversation_key=$1 AND owner=$2",
            )
            .bind(key)
            .bind(owner)
            .fetch_optional(pool)
            .await?;
            return Ok(record.map(|record| record.0));
        }
        Ok(self
            .memory
            .lock()
            .unwrap()
            .handoffs
            .get(&(key.into(), owner.into()))
            .cloned())
    }

    pub async fn insert_handoff(
        &self,
        key: &str,
        owner: &str,
        record: HandoffRecord,
    ) -> Result<bool> {
        if let Some(pool) = self.pool.postgres() {
            let result = sqlx::query(
                "INSERT INTO kotoyose.handoffs VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",
            )
            .bind(key)
            .bind(owner)
            .bind(Json(record))
            .execute(pool)
            .await?;
            return Ok(result.rows_affected() == 1);
        }
        use std::collections::btree_map::Entry;
        let mut memory = self.memory.lock().unwrap();
        if let Entry::Vacant(entry) = memory.handoffs.entry((key.into(), owner.into())) {
            entry.insert(record);
            return Ok(true);
        }
        Ok(false)
    }
}

impl SessionRepository {
    pub async fn update_handoff(
        &self,
        key: &str,
        owner: &str,
        expected: DateTime<Utc>,
        record: HandoffRecord,
    ) -> Result<bool> {
        if let Some(pool) = self.pool.postgres() {
            let result = sqlx::query("UPDATE kotoyose.handoffs SET record=$4 WHERE conversation_key=$1 AND owner=$2 AND record->'created_at'=$3")
                .bind(key).bind(owner).bind(Json(expected)).bind(Json(record)).execute(pool).await?;
            return Ok(result.rows_affected() == 1);
        }
        let mut memory = self.memory.lock().unwrap();
        let Some(stored) = memory.handoffs.get_mut(&(key.into(), owner.into())) else {
            return Ok(false);
        };
        if stored.created_at != expected {
            return Ok(false);
        }
        *stored = record;
        Ok(true)
    }

    pub async fn remove_handoff_generation(
        &self,
        key: &str,
        owner: &str,
        generation: DateTime<Utc>,
    ) -> Result<Option<HandoffRecord>> {
        if let Some(pool) = self.pool.postgres() {
            let record: Option<Json<HandoffRecord>> = sqlx::query_scalar(
                "DELETE FROM kotoyose.handoffs WHERE conversation_key=$1 AND owner=$2 AND record->'created_at'=$3 RETURNING record",
            ).bind(key).bind(owner).bind(Json(generation)).fetch_optional(pool).await?;
            return Ok(record.map(|record| record.0));
        }
        use std::collections::btree_map::Entry;
        let mut memory = self.memory.lock().unwrap();
        if let Entry::Occupied(entry) = memory.handoffs.entry((key.into(), owner.into()))
            && entry.get().created_at == generation
        {
            return Ok(Some(entry.remove()));
        }
        Ok(None)
    }
}
