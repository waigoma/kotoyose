use super::{InteractionRecord, SessionRepository};
use crate::error::{Result, StorageError};
use chrono::{DateTime, Utc};
use kotoyose_domain::turn_metrics::{TurnMetrics, compute};
use serde::Deserialize;
use serde_json::Value;

const METRIC_EVENT_KINDS: &[&str] = &["text_delta", "thinking_delta", "tool_call", "usage"];

#[derive(Deserialize)]
struct MetricsColumns {
    ttft_ms: Option<i32>,
    gen_ms: Option<i32>,
    gen_tokens: Option<i32>,
    gen_tokens_estimated: Option<bool>,
}

pub(super) fn decode_interaction(value: Value) -> Result<InteractionRecord> {
    let columns: MetricsColumns = MetricsColumns::deserialize(&value)?;
    let mut record: InteractionRecord = serde_json::from_value(value)?;
    record.metrics = available_metrics(TurnMetrics::new(
        columns.ttft_ms,
        columns.gen_ms,
        columns.gen_tokens,
        columns.gen_tokens_estimated,
    ));
    Ok(record)
}

fn available_metrics(metrics: TurnMetrics) -> Option<TurnMetrics> {
    (metrics.ttft_ms.is_some() || metrics.gen_ms.is_some() || metrics.tokens.is_some())
        .then_some(metrics)
}

type MetricEventRow = (DateTime<Utc>, DateTime<Utc>, Option<Value>);

impl SessionRepository {
    pub(super) async fn completed_metrics(&self, id: i64) -> Option<TurnMetrics> {
        match self.read_metrics(id).await {
            Ok(metrics) => metrics,
            Err(error) => {
                tracing::warn!(interaction_id = id, %error, "could not compute turn metrics");
                None
            }
        }
    }

    async fn read_metrics(&self, id: i64) -> Result<Option<TurnMetrics>> {
        let rows: Vec<MetricEventRow> = if let Some(pool) = self.pool.postgres() {
            sqlx::query_as(
                "SELECT i.received_at, e.ts, e.payload
                 FROM kotoyose.interactions i
                 JOIN kotoyose.interaction_events e ON e.interaction_id = i.id
                 WHERE i.id = $1 AND e.kind = ANY($2)
                 ORDER BY e.seq",
            )
            .bind(id)
            .bind(METRIC_EVENT_KINDS)
            .fetch_all(pool)
            .await?
        } else {
            let memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
            let Some(record) = memory.interactions.iter().find(|row| row.id == id) else {
                return Ok(None);
            };
            let mut events: Vec<_> = memory
                .events
                .iter()
                .filter(|event| {
                    event.interaction_id == id && METRIC_EVENT_KINDS.contains(&event.kind.as_str())
                })
                .collect();
            events.sort_unstable_by_key(|event| event.seq);
            events
                .into_iter()
                .map(|event| (record.received_at, event.ts, event.payload.clone()))
                .collect()
        };
        let events = rows
            .into_iter()
            .filter_map(|(received_at, ts, payload)| {
                let offset = (ts - received_at).num_microseconds()?;
                Some(serde_json::from_value(payload?).map(|event| (offset, event)))
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(available_metrics(compute(events)))
    }
}
