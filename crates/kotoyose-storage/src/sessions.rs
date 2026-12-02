use crate::{
    StoragePool,
    error::{Result, StorageError},
};
use chrono::{DateTime, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
#[path = "session_settings.rs"]
mod session_settings;
pub use session_settings::SessionSettings;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
/// v1 の interactions 列に対応するレコード。既存の NULL と追加メタデータを保持する。
pub struct InteractionRecord {
    pub id: i64,
    pub request_id: String,
    pub conversation_key: Option<String>,
    pub claude_session_id: Option<String>,
    pub runtime_session_id: Option<String>,
    pub provider: Option<String>,
    pub model: String,
    pub source: Option<String>,
    pub api_key_name: Option<String>,
    pub received_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub duration_ms: Option<i32>,
    pub prompt: String,
    pub response: Option<String>,
    pub prompt_chars: i32,
    pub response_chars: Option<i32>,
    pub tokens_in: Option<i32>,
    pub tokens_out: Option<i32>,
    pub tokens_source: Option<String>,
    pub streamed: bool,
    pub session_event: Option<String>,
    pub status: String,
    pub error_message: Option<String>,
    pub metadata: Value,
}
impl Default for InteractionRecord {
    fn default() -> Self {
        Self {
            id: 0,
            request_id: uuid::Uuid::new_v4().to_string(),
            conversation_key: None,
            claude_session_id: None,
            runtime_session_id: None,
            provider: Some("claude".into()),
            model: String::new(),
            source: None,
            api_key_name: None,
            received_at: Utc::now(),
            completed_at: None,
            deleted_at: None,
            duration_ms: None,
            prompt: String::new(),
            response: None,
            prompt_chars: 0,
            response_chars: None,
            tokens_in: None,
            tokens_out: None,
            tokens_source: None,
            streamed: false,
            session_event: None,
            status: "in_progress".into(),
            error_message: None,
            metadata: json!({}),
        }
    }
}
impl InteractionRecord {
    fn runtime(&self) -> Option<&str> {
        self.runtime_session_id
            .as_deref()
            .or(self.claude_session_id.as_deref())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionSummary {
    pub conversation_key: String,
    pub runtime_session_id: Option<String>,
    pub provider: Option<String>,
    pub model: String,
    pub title: Option<String>,
    pub custom_title: Option<String>,
    pub turn_count: usize,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub total_tokens_in: i64,
    pub total_tokens_out: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionDetail {
    pub summary: SessionSummary,
    pub interactions: Vec<InteractionRecord>,
}
#[derive(Clone, Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct InteractionEventRow {
    pub id: i64,
    pub interaction_id: i64,
    pub seq: i32,
    pub ts: DateTime<Utc>,
    pub kind: String,
    pub tool_name: Option<String>,
    pub summary: Option<String>,
    pub payload: Option<Value>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StatsSummary {
    pub interactions: usize,
    pub completed: usize,
    pub failed: usize,
    pub tokens_in: i64,
    pub tokens_out: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HourlyBucket {
    pub hour: DateTime<Utc>,
    pub stats: StatsSummary,
}
#[derive(Clone, Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct SessionRecord {
    pub conversation_key: String,
    pub claude_session_id: String,
    pub runtime_session_id: Option<String>,
    pub provider: String,
    pub model: String,
    pub metadata: Value,
}
#[derive(Default)]
struct Memory {
    settings: BTreeMap<String, SessionSettings>,
    interactions: Vec<InteractionRecord>,
    titles: BTreeMap<String, String>,
    sessions: BTreeMap<String, SessionRecord>,
    events: Vec<InteractionEventRow>,
    next_id: i64,
    next_event: i64,
}
/// 管理用一覧の絞り込み。owners は参照可能な API キー名で、匿名行も含む。
#[derive(Default)]
pub struct InteractionListFilter {
    pub owners: Vec<String>,
    pub model: Option<String>,
    pub source: Option<String>,
    pub status: Option<String>,
    pub conversation_key: Option<String>,
    pub include_subagents: bool,
}

#[derive(Clone, Default)]
/// clone 間でメモリ状態を共有する。Postgres のエラー時にメモリへ暗黙退避しない。
pub struct SessionRepository {
    pool: StoragePool,
    memory: Arc<Mutex<Memory>>,
}
impl SessionRepository {
    pub fn new(pool: impl Into<StoragePool>) -> Self {
        Self {
            pool: pool.into(),
            ..Self::default()
        }
    }
    async fn records(&self) -> Result<Vec<InteractionRecord>> {
        if let Some(pool) = self.pool.postgres() {
            let rows: Vec<(Value,)> = sqlx::query_as(
                "SELECT to_jsonb(i) FROM kotoyose.interactions i ORDER BY received_at,id",
            )
            .fetch_all(pool)
            .await?;
            rows.into_iter()
                .map(|(v,)| Ok(serde_json::from_value(v)?))
                .collect()
        } else {
            Ok(self
                .memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .interactions
                .clone())
        }
    }
    /// 削除されていない interaction を ID で取得する。未存在・削除済みなら None。
    pub async fn find_by_id(&self, id: i64) -> Result<Option<InteractionRecord>> {
        if let Some(pool) = self.pool.postgres() {
            let row: Option<(Value,)> = sqlx::query_as("SELECT to_jsonb(i) FROM kotoyose.interactions i WHERE id=$1 AND deleted_at IS NULL")
                .bind(id).fetch_optional(pool).await?;
            row.map(|(v,)| serde_json::from_value(v).map_err(StorageError::from))
                .transpose()
        } else {
            Ok(self
                .memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .interactions
                .iter()
                .find(|r| r.id == id && r.deleted_at.is_none())
                .cloned())
        }
    }
    /// 削除されていない完了行を受信日時の降順でページ取得し、絞り込み後の総件数も返す。
    /// limit は最大 500 行。進行中の行は含めない。
    pub async fn list_paginated(
        &self,
        filter: &InteractionListFilter,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<InteractionRecord>, usize)> {
        let limit = limit.min(500);
        if let Some(pool) = self.pool.postgres() {
            const CONDITION: &str = " FROM kotoyose.interactions i WHERE deleted_at IS NULL AND completed_at IS NOT NULL AND (api_key_name IS NULL OR api_key_name=ANY($1)) AND ($2::text IS NULL OR model=$2) AND ($3::text IS NULL OR source=$3) AND ($4::text IS NULL OR status=$4) AND ($5::text IS NULL OR conversation_key=$5) AND ($6 OR (COALESCE(metadata->>'is_subagent','false')!='true' AND COALESCE(metadata->>'agent_origin','')!='subagent'))";
            let count_sql = format!("SELECT COUNT(*){CONDITION}");
            let total: i64 = sqlx::query_scalar(&count_sql)
                .bind(&filter.owners)
                .bind(&filter.model)
                .bind(&filter.source)
                .bind(&filter.status)
                .bind(&filter.conversation_key)
                .bind(filter.include_subagents)
                .fetch_one(pool)
                .await?;
            let sql = format!(
                "SELECT to_jsonb(i){CONDITION} ORDER BY received_at DESC,id DESC LIMIT $7 OFFSET $8"
            );
            let rows: Vec<(Value,)> = sqlx::query_as(&sql)
                .bind(&filter.owners)
                .bind(&filter.model)
                .bind(&filter.source)
                .bind(&filter.status)
                .bind(&filter.conversation_key)
                .bind(filter.include_subagents)
                .bind(limit as i64)
                .bind(i64::try_from(offset).unwrap_or(i64::MAX))
                .fetch_all(pool)
                .await?;
            let rows = rows
                .into_iter()
                .map(|(v,)| serde_json::from_value(v).map_err(StorageError::from))
                .collect::<Result<Vec<InteractionRecord>>>()?;
            return Ok((rows, total as usize));
        }
        let memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let mut rows: Vec<_> = memory
            .interactions
            .iter()
            .filter(|r| {
                r.deleted_at.is_none()
                    && r.completed_at.is_some()
                    && r.api_key_name
                        .as_ref()
                        .is_none_or(|name| filter.owners.contains(name))
                    && filter.model.as_ref().is_none_or(|v| &r.model == v)
                    && filter
                        .source
                        .as_deref()
                        .is_none_or(|v| r.source.as_deref() == Some(v))
                    && filter.status.as_ref().is_none_or(|v| &r.status == v)
                    && filter
                        .conversation_key
                        .as_deref()
                        .is_none_or(|v| r.conversation_key.as_deref() == Some(v))
                    && (filter.include_subagents
                        || (r.metadata["is_subagent"] != true
                            && r.metadata["agent_origin"] != "subagent"))
            })
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse((r.received_at, r.id)));
        let total = rows.len();
        Ok((
            rows.into_iter().skip(offset).take(limit).cloned().collect(),
            total,
        ))
    }
    /// collect の同一会話・時刻・prompt の再送だけを重複と判定する。
    pub async fn exists_duplicate(
        &self,
        key: &str,
        received_at: DateTime<Utc>,
        prompt: &str,
    ) -> Result<bool> {
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM kotoyose.interactions WHERE conversation_key=$1 AND received_at=$2 AND prompt=$3 AND api_key_name IS NULL AND deleted_at IS NULL)")
                .bind(key).bind(received_at).bind(prompt).fetch_one(pool).await?)
        } else {
            Ok(self
                .memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .interactions
                .iter()
                .any(|r| {
                    r.conversation_key.as_deref() == Some(key)
                        && r.received_at == received_at
                        && r.prompt == prompt
                        && r.api_key_name.is_none()
                        && r.deleted_at.is_none()
                }))
        }
    }
    /// 新規リクエストを in_progress として記録する。request_id の重複はエラー。
    pub async fn record_received(&self, mut record: InteractionRecord) -> Result<i64> {
        record.status = "in_progress".into();
        record.prompt_chars = record
            .prompt
            .chars()
            .count()
            .try_into()
            .map_err(|_| StorageError::Invalid("prompt too long"))?;
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query_scalar("INSERT INTO kotoyose.interactions(request_id,conversation_key,claude_session_id,runtime_session_id,provider,model,source,api_key_name,received_at,prompt,prompt_chars,streamed,status,metadata) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,'in_progress',$13) RETURNING id")
            .bind(&record.request_id).bind(&record.conversation_key).bind(&record.claude_session_id).bind(&record.runtime_session_id).bind(&record.provider).bind(&record.model).bind(&record.source).bind(&record.api_key_name).bind(record.received_at).bind(&record.prompt).bind(record.prompt_chars).bind(record.streamed).bind(&record.metadata).fetch_one(pool).await?)
        } else {
            let mut m = self.memory.lock().map_err(|_| StorageError::Lock)?;
            if m.interactions
                .iter()
                .any(|r| r.request_id == record.request_id)
            {
                return Err(StorageError::Invalid("duplicate request"));
            }
            m.next_id += 1;
            record.id = m.next_id;
            let id = record.id;
            m.interactions.push(record);
            Ok(id)
        }
    }
    /// 実行候補が確定した時点で interaction の経路を更新し、変更した場合だけ true を返す。
    pub async fn record_route(&self, id: i64, provider: &str, model: &str) -> Result<bool> {
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query("UPDATE kotoyose.interactions SET provider=$2,model=$3 WHERE id=$1 AND (provider, model) IS DISTINCT FROM ($2, $3)")
                .bind(id)
                .bind(provider)
                .bind(model)
                .execute(pool)
                .await?.rows_affected() > 0)
        } else {
            let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
            let Some(record) = memory.interactions.iter_mut().find(|row| row.id == id) else {
                return Ok(false);
            };
            if record.provider.as_deref() == Some(provider) && record.model == model {
                return Ok(false);
            }
            record.provider = Some(provider.into());
            record.model = model.into();
            Ok(true)
        }
    }

    pub async fn record_completed(
        &self,
        id: i64,
        response: &str,
        tokens_in: Option<i32>,
        tokens_out: Option<i32>,
    ) -> Result<bool> {
        self.record_completed_with_runtime(id, response, tokens_in, tokens_out, None)
            .await
    }

    /// 完了と同時に、実行時に判明したセッション ID を保存する。None なら既存の ID を保持する。
    pub async fn record_completed_with_runtime(
        &self,
        id: i64,
        response: &str,
        tokens_in: Option<i32>,
        tokens_out: Option<i32>,
        runtime_session_id: Option<&str>,
    ) -> Result<bool> {
        let chars: i32 = response
            .chars()
            .count()
            .try_into()
            .map_err(|_| StorageError::Invalid("response too long"))?;
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query("UPDATE kotoyose.interactions SET status='completed',response=$2,response_chars=$3,tokens_in=$4,tokens_out=$5,runtime_session_id=COALESCE($6,runtime_session_id),completed_at=now(),duration_ms=LEAST(2147483647,EXTRACT(EPOCH FROM (now()-received_at))*1000)::integer WHERE id=$1").bind(id).bind(response).bind(chars).bind(tokens_in).bind(tokens_out).bind(runtime_session_id).execute(pool).await?.rows_affected()>0)
        } else {
            let mut m = self.memory.lock().map_err(|_| StorageError::Lock)?;
            Ok(m.interactions
                .iter_mut()
                .find(|r| r.id == id)
                .map(|r| {
                    r.status = "completed".into();
                    r.response = Some(response.into());
                    r.response_chars = Some(chars);
                    r.tokens_in = tokens_in;
                    r.tokens_out = tokens_out;
                    if let Some(runtime_session_id) = runtime_session_id {
                        r.runtime_session_id = Some(runtime_session_id.into());
                    }
                    r.completed_at = Some(Utc::now());
                    r.duration_ms = Some(
                        (Utc::now() - r.received_at)
                            .num_milliseconds()
                            .clamp(0, i32::MAX as i64) as i32,
                    );
                })
                .is_some())
        }
    }
    pub async fn record_failed(&self, id: i64, message: &str) -> Result<bool> {
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query("UPDATE kotoyose.interactions SET status='failed',error_message=$2,completed_at=now() WHERE id=$1").bind(id).bind(message).execute(pool).await?.rows_affected()>0)
        } else {
            let mut m = self.memory.lock().map_err(|_| StorageError::Lock)?;
            Ok(m.interactions
                .iter_mut()
                .find(|r| r.id == id)
                .map(|r| {
                    r.status = "failed".into();
                    r.error_message = Some(message.into());
                    r.completed_at = Some(Utc::now());
                })
                .is_some())
        }
    }
    /// `started_before` より前に受け付けた処理中の履歴を失敗にし、更新件数を返す。
    pub async fn fail_stale_in_progress(
        &self,
        started_before: DateTime<Utc>,
        reason: &str,
    ) -> Result<u64> {
        if let Some(pool) = self.pool.postgres() {
            return Ok(sqlx::query(
                "UPDATE kotoyose.interactions SET status='failed',error_message=$1,completed_at=now() WHERE status='in_progress' AND received_at < $2",
            )
            .bind(reason)
            .bind(started_before)
            .execute(pool)
            .await?
            .rows_affected());
        }
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let now = Utc::now();
        let mut count = 0;
        for row in &mut memory.interactions {
            if row.status == "in_progress" && row.received_at < started_before {
                row.status = "failed".into();
                row.error_message = Some(reason.into());
                row.completed_at = Some(now);
                count += 1;
            }
        }
        Ok(count)
    }

    pub async fn append_event(&self, event: InteractionEventRow) -> Result<i64> {
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query_scalar("INSERT INTO kotoyose.interaction_events(interaction_id,seq,ts,kind,tool_name,summary,payload) VALUES($1,$2,$3,$4,$5,$6,$7) RETURNING id").bind(event.interaction_id).bind(event.seq).bind(event.ts).bind(event.kind).bind(event.tool_name).bind(event.summary).bind(event.payload).fetch_one(pool).await?)
        } else {
            let mut m = self.memory.lock().map_err(|_| StorageError::Lock)?;
            if !m.interactions.iter().any(|r| r.id == event.interaction_id)
                || m.events
                    .iter()
                    .any(|e| e.interaction_id == event.interaction_id && e.seq == event.seq)
            {
                return Err(StorageError::Invalid(
                    "invalid event reference or duplicate sequence",
                ));
            }
            m.next_event += 1;
            let id = m.next_event;
            m.events.push(InteractionEventRow { id, ..event });
            Ok(id)
        }
    }
    pub async fn list_events(&self, id: i64) -> Result<Vec<InteractionEventRow>> {
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query_as(
                "SELECT * FROM kotoyose.interaction_events WHERE interaction_id=$1 ORDER BY seq",
            )
            .bind(id)
            .fetch_all(pool)
            .await?)
        } else {
            let mut rows: Vec<_> = self
                .memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .events
                .iter()
                .filter(|e| e.interaction_id == id)
                .cloned()
                .collect();
            rows.sort_by_key(|e| e.seq);
            Ok(rows)
        }
    }
    pub async fn set_session_title(
        &self,
        key: &str,
        title: Option<&str>,
    ) -> Result<Option<String>> {
        let title = title
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(160).collect::<String>());
        if let Some(pool) = self.pool.postgres() {
            if let Some(t) = &title {
                sqlx::query("INSERT INTO kotoyose.session_titles(conversation_key,title) VALUES($1,$2) ON CONFLICT(conversation_key) DO UPDATE SET title=EXCLUDED.title,updated_at=now()").bind(key).bind(t).execute(pool).await?;
            } else {
                sqlx::query("DELETE FROM kotoyose.session_titles WHERE conversation_key=$1")
                    .bind(key)
                    .execute(pool)
                    .await?;
            }
        } else {
            let mut m = self.memory.lock().map_err(|_| StorageError::Lock)?;
            if let Some(t) = &title {
                m.titles.insert(key.into(), t.clone());
            } else {
                m.titles.remove(key);
            }
        }
        Ok(title)
    }
    pub async fn get_session_title(&self, key: &str) -> Result<Option<String>> {
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query_scalar(
                "SELECT title FROM kotoyose.session_titles WHERE conversation_key=$1",
            )
            .bind(key)
            .fetch_optional(pool)
            .await?)
        } else {
            Ok(self
                .memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .titles
                .get(key)
                .cloned())
        }
    }
    async fn summarize(&self, rows: &[InteractionRecord]) -> Result<SessionSummary> {
        let first = &rows[0];
        let last = &rows[rows.len() - 1];
        let key = first.conversation_key.clone().unwrap_or_default();
        let custom = self.get_session_title(&key).await?;
        let native = rows.iter().rev().find_map(|r| {
            r.metadata
                .get("session_title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        });
        let prompt = rows.iter().find_map(|r| {
            r.prompt
                .lines()
                .find(|s| !s.trim().is_empty())
                .map(|s| s.trim().chars().take(120).collect())
        });
        Ok(SessionSummary {
            conversation_key: key,
            runtime_session_id: first.runtime().map(str::to_owned),
            provider: first.provider.clone(),
            model: last.model.clone(),
            title: custom.clone().or(native).or(prompt),
            custom_title: custom,
            turn_count: rows.len(),
            first_seen_at: first.received_at,
            last_seen_at: last.received_at,
            total_tokens_in: rows
                .iter()
                .map(|r| i64::from(r.tokens_in.unwrap_or(0)))
                .sum(),
            total_tokens_out: rows
                .iter()
                .map(|r| i64::from(r.tokens_out.unwrap_or(0)))
                .sum(),
        })
    }
    /// キー指定時は集計・検索の両方をそのキーだけに限定する。None は管理用の全件一覧。
    pub async fn list_sessions(
        &self,
        limit: usize,
        offset: usize,
        q: Option<&str>,
        include_subagents: bool,
        api_key_name: Option<&str>,
    ) -> Result<Vec<SessionSummary>> {
        let mut conversations: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for r in self.records().await? {
            if r.deleted_at.is_some()
                || api_key_name.is_some_and(|k| r.api_key_name.as_deref() != Some(k))
                || (!include_subagents
                    && (r.metadata["is_subagent"] == true
                        || r.metadata["agent_origin"] == "subagent"))
            {
                continue;
            }
            if let Some(key) = &r.conversation_key {
                conversations
                    .entry((key.clone(), r.provider.clone()))
                    .or_default()
                    .push(r);
            }
        }
        let needle = q.unwrap_or("").trim().to_lowercase();
        let mut summaries = vec![];
        for mut conversation in conversations.into_values() {
            conversation.sort_by_key(|row| (row.received_at, row.id));
            let latest_runtime = conversation
                .iter()
                .rev()
                .find_map(InteractionRecord::runtime)
                .map(str::to_owned);
            // 実行 ID を持たない行だけを最新の fork に寄せ、既知の fork は個別に残す。
            let mut forks: BTreeMap<_, Vec<_>> = BTreeMap::new();
            for row in conversation {
                let runtime = row
                    .runtime()
                    .map(str::to_owned)
                    .or_else(|| latest_runtime.clone());
                forks.entry(runtime).or_default().push(row);
            }
            for (runtime, rows) in forks {
                let mut summary = self.summarize(&rows).await?;
                summary.runtime_session_id = runtime;
                if needle.is_empty()
                    || serde_json::to_string(&summary)?
                        .to_lowercase()
                        .contains(&needle)
                    || rows
                        .iter()
                        .any(|r| r.prompt.to_lowercase().contains(&needle))
                {
                    summaries.push(summary);
                }
            }
        }
        summaries.sort_by(|a, b| {
            b.last_seen_at
                .cmp(&a.last_seen_at)
                .then(a.conversation_key.cmp(&b.conversation_key))
        });
        Ok(summaries.into_iter().skip(offset).take(limit).collect())
    }
    /// scope=None は匿名キーの行だけを返す。タイトルは custom > native > 最初の prompt (120 文字)。
    pub async fn get_session_detail(
        &self,
        key: &str,
        runtime: Option<&str>,
        provider: Option<&str>,
        scope: Option<&str>,
    ) -> Result<Option<SessionDetail>> {
        let records = if let Some(pool) = self.pool.postgres() {
            let rows: Vec<(Value,)> = sqlx::query_as("SELECT to_jsonb(i) FROM kotoyose.interactions i WHERE conversation_key=$1 AND api_key_name IS NOT DISTINCT FROM $2 AND deleted_at IS NULL AND ($3::text IS NULL OR COALESCE(runtime_session_id,claude_session_id)=$3) AND ($4::text IS NULL OR provider=$4) ORDER BY received_at,id")
                .bind(key).bind(scope).bind(runtime).bind(provider).fetch_all(pool).await?;
            rows.into_iter()
                .map(|(v,)| serde_json::from_value(v).map_err(StorageError::from))
                .collect::<Result<Vec<InteractionRecord>>>()?
        } else {
            self.records().await?
        };
        let mut rows: Vec<_> = records
            .into_iter()
            .filter(|r| {
                r.deleted_at.is_none()
                    && r.conversation_key.as_deref() == Some(key)
                    && r.api_key_name.as_deref() == scope
                    && runtime.is_none_or(|id| r.runtime() == Some(id))
                    && provider.is_none_or(|p| r.provider.as_deref() == Some(p))
            })
            .collect();
        rows.sort_by_key(|r| (r.received_at, r.id));
        if rows.is_empty() {
            return Ok(None);
        }
        Ok(Some(SessionDetail {
            summary: self.summarize(&rows).await?,
            interactions: rows,
        }))
    }
    pub async fn upsert_session(&self, session: SessionRecord) -> Result<()> {
        if let Some(pool) = self.pool.postgres() {
            sqlx::query("INSERT INTO kotoyose.sessions(conversation_key,claude_session_id,runtime_session_id,provider,model,metadata) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(conversation_key) DO UPDATE SET claude_session_id=EXCLUDED.claude_session_id,runtime_session_id=EXCLUDED.runtime_session_id,provider=EXCLUDED.provider,model=EXCLUDED.model,metadata=COALESCE(kotoyose.sessions.metadata,'{}'::jsonb)||EXCLUDED.metadata,last_used_at=now()").bind(&session.conversation_key).bind(&session.claude_session_id).bind(&session.runtime_session_id).bind(&session.provider).bind(&session.model).bind(&session.metadata).execute(pool).await?;
        } else {
            let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
            let mut session = session;
            if let Some(previous) = memory.sessions.get(&session.conversation_key) {
                let mut metadata = previous.metadata.clone();
                if let (Some(old), Some(new)) =
                    (metadata.as_object_mut(), session.metadata.as_object())
                {
                    old.extend(new.clone());
                    session.metadata = metadata;
                }
            }
            memory
                .sessions
                .insert(session.conversation_key.clone(), session);
        }
        Ok(())
    }
    pub async fn lookup_session(
        &self,
        key: &str,
        provider: Option<&str>,
        model: Option<&str>,
        identity: Option<&str>,
    ) -> Result<Option<String>> {
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query_scalar("UPDATE kotoyose.sessions SET last_used_at=now() WHERE conversation_key=$1 AND ($2::text IS NULL OR provider=$2) AND ($3::text IS NULL OR model=$3) AND ($4::text IS NULL OR metadata->>'session_identity'=$4) RETURNING COALESCE(runtime_session_id,claude_session_id)").bind(key).bind(provider).bind(model).bind(identity).fetch_optional(pool).await?)
        } else {
            Ok(self
                .memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .sessions
                .get(key)
                .filter(|s| {
                    provider.is_none_or(|p| s.provider == p)
                        && model.is_none_or(|m| s.model == m)
                        && identity.is_none_or(|i| s.metadata["session_identity"] == i)
                })
                .map(|s| {
                    s.runtime_session_id
                        .clone()
                        .unwrap_or_else(|| s.claude_session_id.clone())
                }))
        }
    }
    /// scope=None は匿名行だけを削除する。別キーの行には影響しない。
    pub async fn soft_delete_session(
        &self,
        key: &str,
        runtime: Option<&str>,
        provider: Option<&str>,
        scope: Option<&str>,
    ) -> Result<u64> {
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query("UPDATE kotoyose.interactions SET deleted_at=now() WHERE conversation_key=$1 AND ($2::text IS NULL OR COALESCE(runtime_session_id,claude_session_id)=$2) AND ($3::text IS NULL OR provider=$3) AND api_key_name IS NOT DISTINCT FROM $4 AND deleted_at IS NULL").bind(key).bind(runtime).bind(provider).bind(scope).execute(pool).await?.rows_affected())
        } else {
            let mut m = self.memory.lock().map_err(|_| StorageError::Lock)?;
            let mut count = 0;
            for r in &mut m.interactions {
                if r.conversation_key.as_deref() == Some(key)
                    && runtime.is_none_or(|id| r.runtime() == Some(id))
                    && provider.is_none_or(|p| r.provider.as_deref() == Some(p))
                    && r.api_key_name.as_deref() == scope
                    && r.deleted_at.is_none()
                {
                    r.deleted_at = Some(Utc::now());
                    count += 1;
                }
            }
            Ok(count)
        }
    }
    /// 完了時刻と id の昇順で cursor を排他的に適用する。最大 100 行、scope=None は匿名行。
    pub async fn export_interactions(
        &self,
        cursor: Option<(DateTime<Utc>, i64)>,
        limit: usize,
        scope: Option<&str>,
    ) -> Result<Vec<InteractionRecord>> {
        if let Some(pool) = self.pool.postgres() {
            let (time, id) = cursor.map(|(t, i)| (Some(t), i)).unwrap_or((None, 0));
            let rows: Vec<(Value,)> = sqlx::query_as("SELECT to_jsonb(i) FROM kotoyose.interactions i WHERE deleted_at IS NULL AND api_key_name IS NOT DISTINCT FROM $1 AND completed_at IS NOT NULL AND ($2::timestamptz IS NULL OR (completed_at,id)>($2,$3)) ORDER BY completed_at,id LIMIT $4")
                .bind(scope).bind(time).bind(id).bind(limit.min(100) as i64).fetch_all(pool).await?;
            return rows
                .into_iter()
                .map(|(v,)| serde_json::from_value(v).map_err(StorageError::from))
                .collect();
        }
        let mut rows: Vec<_> = self
            .records()
            .await?
            .into_iter()
            .filter(|r| {
                r.deleted_at.is_none()
                    && r.api_key_name.as_deref() == scope
                    && r.completed_at
                        .is_some_and(|t| cursor.is_none_or(|c| (t, r.id) > c))
            })
            .collect();
        rows.sort_by_key(|r| (r.completed_at, r.id));
        rows.truncate(limit.min(100));
        Ok(rows)
    }
    /// soft-delete 済みの行を除外した全キーの管理用集計。
    pub async fn compute_stats(&self) -> Result<StatsSummary> {
        Ok(stats(
            self.records()
                .await?
                .iter()
                .filter(|r| r.deleted_at.is_none()),
        ))
    }
    pub async fn compute_hourly_stats(&self, hours: u32) -> Result<Vec<HourlyBucket>> {
        let now = Utc::now()
            .with_minute(0)
            .unwrap()
            .with_second(0)
            .unwrap()
            .with_nanosecond(0)
            .unwrap();
        let rows = self.records().await?;
        Ok((0..hours)
            .rev()
            .map(|i| {
                let hour = now - chrono::Duration::hours(i.into());
                HourlyBucket {
                    hour,
                    stats: stats(rows.iter().filter(|r| {
                        r.deleted_at.is_none()
                            && r.received_at >= hour
                            && r.received_at < hour + chrono::Duration::hours(1)
                    })),
                }
            })
            .collect())
    }
}
fn stats<'a>(rows: impl Iterator<Item = &'a InteractionRecord>) -> StatsSummary {
    let mut s = StatsSummary::default();
    for r in rows {
        s.interactions += 1;
        s.completed += usize::from(r.status == "completed");
        s.failed += usize::from(r.status == "failed");
        s.tokens_in += i64::from(r.tokens_in.unwrap_or(0));
        s.tokens_out += i64::from(r.tokens_out.unwrap_or(0));
    }
    s
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[tokio::test]
    async fn record_route_updates_unresolved_interaction_once() {
        let repo = SessionRepository::new(StoragePool::memory());
        let id = repo
            .record_received(InteractionRecord {
                conversation_key: Some("pool-turn".into()),
                model: "pool".into(),
                provider: None,
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(repo.record_route(id, "codex", "member").await.unwrap());
        assert!(!repo.record_route(id, "codex", "member").await.unwrap());
        let detail = repo
            .get_session_detail("pool-turn", None, None, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.interactions[0].provider.as_deref(), Some("codex"));
        assert_eq!(detail.interactions[0].model, "member");
    }
}
