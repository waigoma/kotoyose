use super::SessionRepository;
use crate::error::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HandoffRecord {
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
