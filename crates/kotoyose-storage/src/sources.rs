//! import 元 (source) の由来レコードを保存する。
//!
//! PostgreSQL があれば `kotoyose.library_sources` に、なければプロセス内メモリに保持する。
//! レコードの中身は不透明な JSON として扱い、解釈は呼び出し側が行う。
use crate::{
    StoragePool,
    error::{Result, StorageError},
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::Row;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// 1 レコードの直列化後の上限。
const MAX_RECORD_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct SourceRow {
    pub id: String,
    pub record: Value,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Default)]
/// 由来レコードのストア。`clone` 間でメモリデータを共有する。
pub struct SourceStore {
    pool: StoragePool,
    rows: Arc<Mutex<BTreeMap<String, SourceRow>>>,
}

fn pg_row(row: &sqlx::postgres::PgRow) -> Result<SourceRow> {
    Ok(SourceRow {
        id: row.try_get("id")?,
        record: row.try_get("record")?,
        updated_at: row.try_get("updated_at")?,
    })
}

impl SourceStore {
    pub fn new(pool: impl Into<StoragePool>) -> Self {
        Self {
            pool: pool.into(),
            ..Self::default()
        }
    }

    /// 保存先の種類。`postgres` または `memory` (再起動で消える)。
    pub fn backend(&self) -> &'static str {
        if self.pool.postgres().is_some() {
            "postgres"
        } else {
            "memory"
        }
    }

    /// `id` のバイト順に全件を返す。
    pub async fn list(&self) -> Result<Vec<SourceRow>> {
        if let Some(pool) = self.pool.postgres() {
            let rows = sqlx::query(
                r#"SELECT id, record, updated_at FROM kotoyose.library_sources ORDER BY id COLLATE "C""#,
            )
            .fetch_all(pool)
            .await?;
            return rows.iter().map(pg_row).collect();
        }
        let rows = self.rows.lock().map_err(|_| StorageError::Lock)?;
        Ok(rows.values().cloned().collect())
    }

    pub async fn get(&self, id: &str) -> Result<Option<SourceRow>> {
        if let Some(pool) = self.pool.postgres() {
            let row = sqlx::query(
                "SELECT id, record, updated_at FROM kotoyose.library_sources WHERE id=$1",
            )
            .bind(id)
            .fetch_optional(pool)
            .await?;
            return row.as_ref().map(pg_row).transpose();
        }
        let rows = self.rows.lock().map_err(|_| StorageError::Lock)?;
        Ok(rows.get(id).cloned())
    }

    /// 上書き保存する。直列化後 1 MiB を超えるレコードは拒否する。
    pub async fn put(&self, id: &str, record: &Value) -> Result<()> {
        if serde_json::to_vec(record)?.len() > MAX_RECORD_BYTES {
            return Err(StorageError::Invalid("source record too large"));
        }
        if let Some(pool) = self.pool.postgres() {
            sqlx::query(
                "INSERT INTO kotoyose.library_sources(id, record) VALUES($1, $2) ON CONFLICT (id) DO UPDATE SET record=EXCLUDED.record, updated_at=now()",
            )
            .bind(id)
            .bind(record)
            .execute(pool)
            .await?;
            return Ok(());
        }
        let mut rows = self.rows.lock().map_err(|_| StorageError::Lock)?;
        rows.insert(
            id.to_owned(),
            SourceRow {
                id: id.to_owned(),
                record: record.clone(),
                updated_at: Utc::now(),
            },
        );
        Ok(())
    }

    /// 削除して、存在していたかを返す。
    pub async fn delete(&self, id: &str) -> Result<bool> {
        if let Some(pool) = self.pool.postgres() {
            let result = sqlx::query("DELETE FROM kotoyose.library_sources WHERE id=$1")
                .bind(id)
                .execute(pool)
                .await?;
            return Ok(result.rows_affected() > 0);
        }
        let mut rows = self.rows.lock().map_err(|_| StorageError::Lock)?;
        Ok(rows.remove(id).is_some())
    }
}
