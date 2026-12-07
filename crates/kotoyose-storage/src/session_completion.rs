use super::SessionRepository;
use crate::error::{Result, StorageError};
use chrono::{DateTime, Utc};
use kotoyose_domain::turn_metrics::TurnMetrics;

/// 再起動時に未終了の interaction へ記録する理由。
pub const RESTART_REASON: &str = "server restarted during turn";

#[derive(Clone, Copy)]
enum FailureScope {
    ById,
    InProgress,
}

/// CLI が完了時に返した再開 ID とターン位置。
#[derive(Default)]
pub struct RuntimeCompletion<'a> {
    pub session_id: Option<&'a str>,
    pub turn_ref: Option<&'a str>,
}

impl SessionRepository {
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

    pub async fn record_completed_with_runtime(
        &self,
        id: i64,
        response: &str,
        tokens_in: Option<i32>,
        tokens_out: Option<i32>,
        runtime_session_id: Option<&str>,
    ) -> Result<bool> {
        self.save_completion(
            id,
            response,
            tokens_in,
            tokens_out,
            RuntimeCompletion {
                session_id: runtime_session_id,
                turn_ref: None,
            },
            None,
        )
        .await
    }

    /// ライブターンの終了を記録し、保存した指標を返す。
    pub async fn record_live_completion(
        &self,
        id: i64,
        response: &str,
        tokens_in: Option<i32>,
        tokens_out: Option<i32>,
        runtime_session_id: Option<&str>,
    ) -> Result<Option<TurnMetrics>> {
        self.record_live_completion_with_reference(
            id,
            response,
            tokens_in,
            tokens_out,
            RuntimeCompletion {
                session_id: runtime_session_id,
                turn_ref: None,
            },
        )
        .await
    }

    /// CLI のセッション ID とターン参照を完了行にまとめて保存する。
    pub async fn record_live_completion_with_reference(
        &self,
        id: i64,
        response: &str,
        tokens_in: Option<i32>,
        tokens_out: Option<i32>,
        runtime: RuntimeCompletion<'_>,
    ) -> Result<Option<TurnMetrics>> {
        let metrics = self.completed_metrics(id).await;
        let saved = self
            .save_completion(
                id,
                response,
                tokens_in,
                tokens_out,
                runtime,
                metrics.as_ref(),
            )
            .await?;
        Ok(metrics.filter(|_| saved))
    }

    async fn save_completion(
        &self,
        id: i64,
        response: &str,
        tokens_in: Option<i32>,
        tokens_out: Option<i32>,
        RuntimeCompletion {
            session_id: runtime_session_id,
            turn_ref: runtime_turn_ref,
        }: RuntimeCompletion<'_>,
        metrics: Option<&TurnMetrics>,
    ) -> Result<bool> {
        let chars: i32 = response
            .chars()
            .count()
            .try_into()
            .map_err(|_| StorageError::Invalid("response too long"))?;
        let finished_at = Utc::now();
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query("UPDATE kotoyose.interactions SET status='completed',response=$2,response_chars=$3,tokens_in=$4,tokens_out=$5,runtime_session_id=COALESCE($6,runtime_session_id),completed_at=$7,duration_ms=LEAST(2147483647,EXTRACT(EPOCH FROM ($7-received_at))*1000)::integer,ttft_ms=$8,gen_ms=$9,gen_tokens=$10,gen_tokens_estimated=$11,runtime_turn_ref=COALESCE($12,runtime_turn_ref) WHERE id=$1").bind(id).bind(response).bind(chars).bind(tokens_in).bind(tokens_out).bind(runtime_session_id).bind(finished_at).bind(metrics.and_then(|m| m.ttft_ms)).bind(metrics.and_then(|m| m.gen_ms)).bind(metrics.and_then(|m| m.tokens)).bind(metrics.and_then(|m| m.estimated)).bind(runtime_turn_ref).execute(pool).await?.rows_affected()>0)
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
                    if let Some(reference) = runtime_turn_ref {
                        r.runtime_turn_ref = Some(reference.into());
                    }
                    r.metrics = metrics.cloned();
                    r.completed_at = Some(finished_at);
                    r.duration_ms = Some(
                        (finished_at - r.received_at)
                            .num_milliseconds()
                            .clamp(0, i32::MAX as i64) as i32,
                    );
                })
                .is_some())
        }
    }

    pub async fn record_failed(&self, id: i64, message: &str) -> Result<bool> {
        let metrics = self.completed_metrics(id).await;
        self.save_failure(
            id,
            message,
            Utc::now(),
            metrics.as_ref(),
            FailureScope::ById,
        )
        .await
    }

    /// ライブターンの失敗を呼び出し側が取得した終端時刻で記録する。
    pub async fn record_failed_at(
        &self,
        id: i64,
        message: &str,
        finished_at: DateTime<Utc>,
    ) -> Result<Option<TurnMetrics>> {
        let metrics = self.completed_metrics(id).await;
        let saved = self
            .save_failure(
                id,
                message,
                finished_at,
                metrics.as_ref(),
                FailureScope::ById,
            )
            .await?;
        Ok(metrics.filter(|_| saved))
    }

    async fn save_failure(
        &self,
        id: i64,
        message: &str,
        finished_at: DateTime<Utc>,
        metrics: Option<&TurnMetrics>,
        scope: FailureScope,
    ) -> Result<bool> {
        if let Some(pool) = self.pool.postgres() {
            let predicate = match scope {
                FailureScope::ById => "id=$1",
                FailureScope::InProgress => "id=$1 AND status='in_progress'",
            };
            let query = format!(
                "UPDATE kotoyose.interactions SET status='failed',error_message=$2,completed_at=$3,
                 ttft_ms=$4,gen_ms=$5,gen_tokens=$6,gen_tokens_estimated=$7 WHERE {predicate}"
            );
            return Ok(sqlx::query(&query)
                .bind(id)
                .bind(message)
                .bind(finished_at)
                .bind(metrics.and_then(|m| m.ttft_ms))
                .bind(metrics.and_then(|m| m.gen_ms))
                .bind(metrics.and_then(|m| m.tokens))
                .bind(metrics.and_then(|m| m.estimated))
                .execute(pool)
                .await?
                .rows_affected()
                > 0);
        }
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let Some(row) = memory.interactions.iter_mut().find(|row| {
            row.id == id
                && match scope {
                    FailureScope::ById => true,
                    FailureScope::InProgress => row.status == "in_progress",
                }
        }) else {
            return Ok(false);
        };
        row.status = "failed".into();
        row.error_message = Some(message.into());
        row.metrics = metrics.cloned();
        row.completed_at = Some(finished_at);
        Ok(true)
    }

    /// `started_before` より前に受け付けた処理中の履歴を失敗にし、更新件数を返す。
    pub async fn fail_stale_in_progress(
        &self,
        started_before: DateTime<Utc>,
        reason: &str,
    ) -> Result<u64> {
        let ids: Vec<i64> = if let Some(pool) = self.pool.postgres() {
            sqlx::query_scalar(
                "SELECT id FROM kotoyose.interactions WHERE status='in_progress' AND received_at < $1"
            )
            .bind(started_before)
            .fetch_all(pool)
            .await?
        } else {
            self.memory
                .lock()
                .map_err(|_| StorageError::Lock)?
                .interactions
                .iter()
                .filter(|row| row.status == "in_progress" && row.received_at < started_before)
                .map(|row| row.id)
                .collect()
        };
        let now = Utc::now();
        let mut count = 0;
        for id in ids {
            let metrics = self.completed_metrics(id).await;
            count += u64::from(
                self.save_failure(id, reason, now, metrics.as_ref(), FailureScope::InProgress)
                    .await?,
            );
        }
        Ok(count)
    }
}
