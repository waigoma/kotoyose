use super::{InteractionRecord, SessionDetail, SessionRepository};
use crate::error::{Result, StorageError};
use chrono::Utc;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// 一覧と同じデータ可視性で会話を絞り込む。
#[derive(Clone, Copy)]
pub enum SessionScope<'a> {
    All,
    Owner(Option<&'a str>),
}

/// サブエージェントの行を会話の選択に含めるかを指定する。
#[derive(Clone, Copy)]
pub enum SessionSubagents {
    Include,
    Exclude,
}

impl SessionSubagents {
    pub(super) fn includes(self, row: &InteractionRecord) -> bool {
        match self {
            Self::Include => true,
            Self::Exclude => {
                row.metadata["is_subagent"] != true && row.metadata["agent_origin"] != "subagent"
            }
        }
    }
}

/// runtime と provider が未指定の場合、その条件で絞り込まない。
pub struct SessionSelection<'a> {
    pub runtime: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub scope: SessionScope<'a>,
    pub subagents: SessionSubagents,
}

type RouteGroups = BTreeMap<(String, Option<String>, Option<String>), Vec<InteractionRecord>>;

pub(super) fn group_sessions(rows: impl IntoIterator<Item = InteractionRecord>) -> RouteGroups {
    let mut conversations: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for row in rows {
        if let Some(key) = &row.conversation_key {
            conversations
                .entry((key.clone(), row.provider.clone()))
                .or_default()
                .push(row);
        }
    }
    let mut groups = BTreeMap::new();
    for ((key, provider), mut rows) in conversations {
        rows.sort_by_key(|row| (row.received_at, row.id));
        let latest_runtime = rows
            .iter()
            .rev()
            .find_map(InteractionRecord::runtime)
            .map(str::to_owned);
        // ID を持たない行だけを最新の fork に寄せる。
        for row in rows {
            let runtime = row
                .runtime()
                .map(str::to_owned)
                .or_else(|| latest_runtime.clone());
            groups
                .entry((key.clone(), provider.clone(), runtime))
                .or_insert_with(Vec::new)
                .push(row);
        }
    }
    groups
}

fn select_rows(
    rows: impl IntoIterator<Item = InteractionRecord>,
    key: &str,
    selection: &SessionSelection<'_>,
) -> Vec<InteractionRecord> {
    let mut rows: Vec<_> = group_sessions(rows.into_iter().filter(|row| {
        row.conversation_key.as_deref() == Some(key)
            && row.deleted_at.is_none()
            && selection.subagents.includes(row)
            && selection
                .provider
                .is_none_or(|provider| row.provider.as_deref() == Some(provider))
            && match selection.scope {
                SessionScope::All => true,
                SessionScope::Owner(owner) => row.api_key_name.as_deref() == owner,
            }
    }))
    .into_iter()
    .filter(|((_, _, runtime), _)| {
        selection
            .runtime
            .is_none_or(|id| runtime.as_deref() == Some(id))
    })
    .flat_map(|(_, rows)| rows)
    .collect();
    rows.sort_by_key(|row| (row.received_at, row.id));
    rows
}

const READ_ROWS: &str = "SELECT to_jsonb(i) FROM kotoyose.interactions i WHERE conversation_key=$1 AND deleted_at IS NULL";
const LOCK_ROWS: &str = "SELECT to_jsonb(i) FROM kotoyose.interactions i WHERE conversation_key=$1 AND deleted_at IS NULL ORDER BY id FOR UPDATE";

async fn read_rows(
    executor: impl sqlx::PgExecutor<'_>,
    query: &str,
    key: &str,
) -> Result<Vec<InteractionRecord>> {
    sqlx::query_as::<_, (Value,)>(query)
        .bind(key)
        .fetch_all(executor)
        .await?
        .into_iter()
        .map(|(value,)| Ok(serde_json::from_value(value)?))
        .collect()
}

impl SessionRepository {
    /// 一覧と同じグループ選択で、受信時刻順に interaction を取得する。
    pub async fn session_detail(
        &self,
        key: &str,
        selection: SessionSelection<'_>,
    ) -> Result<Option<SessionDetail>> {
        let records = if let Some(pool) = self.pool.postgres() {
            read_rows(pool, READ_ROWS, key).await?
        } else {
            self.records().await?
        };
        let rows = select_rows(records, key, &selection);
        if rows.is_empty() {
            return Ok(None);
        }
        let mut summary = self.summarize(&rows).await?;
        if let Some(runtime) = selection.runtime {
            summary.runtime_session_id = Some(runtime.into());
        }
        Ok(Some(SessionDetail {
            summary,
            interactions: rows,
        }))
    }

    /// 選択グループの interaction を論理削除し、削除した行数を返す。
    pub async fn delete_session_selection(
        &self,
        key: &str,
        selection: SessionSelection<'_>,
    ) -> Result<u64> {
        if let Some(pool) = self.pool.postgres() {
            let mut tx = pool.begin().await?;
            let rows = read_rows(&mut *tx, LOCK_ROWS, key).await?;
            let ids: Vec<_> = select_rows(rows, key, &selection)
                .into_iter()
                .map(|row| row.id)
                .collect();
            let deleted =
                sqlx::query("UPDATE kotoyose.interactions SET deleted_at=now() WHERE id=ANY($1)")
                    .bind(&ids)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
            tx.commit().await?;
            return Ok(deleted);
        }
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let ids: BTreeSet<_> = select_rows(
            memory
                .interactions
                .iter()
                .filter(|row| row.conversation_key.as_deref() == Some(key))
                .cloned(),
            key,
            &selection,
        )
        .into_iter()
        .map(|row| row.id)
        .collect();
        let now = Utc::now();
        for row in memory
            .interactions
            .iter_mut()
            .filter(|row| ids.contains(&row.id))
        {
            row.deleted_at = Some(now);
        }
        Ok(ids.len() as u64)
    }
}
