use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use kotoyose_storage::{HourlyBucket, InteractionRecord, SessionRepository};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::{ApiKeyPrincipal, RequireAdmin};
use crate::error::AppError;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub(crate) struct SessionListQuery {
    limit: Option<usize>,
    offset: Option<usize>,
    q: Option<String>,
    #[serde(default)]
    include_subagents: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DetailQuery {
    runtime_session_id: Option<String>,
    provider: Option<String>,
    claude_session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ExportQuery {
    #[serde(default)]
    include_subagents: bool,
    after_completed_at: Option<String>,
    #[serde(default)]
    after_id: i64,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct TitleBody {
    conversation_key: String,
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct InteractionQuery {
    limit: Option<usize>,
    offset: Option<usize>,
    model: Option<String>,
    source: Option<String>,
    status: Option<String>,
    conversation_key: Option<String>,
    #[serde(default)]
    include_subagents: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct EventQuery {
    #[serde(default = "default_after_seq")]
    after_seq: i64,
}

fn default_after_seq() -> i64 {
    -1
}

#[derive(Debug, Deserialize)]
pub(crate) struct HoursQuery {
    hours: Option<u32>,
}

pub async fn list_client_sessions(
    principal: ApiKeyPrincipal,
    State(state): State<Arc<AppState>>,
    Query(query): Query<SessionListQuery>,
) -> Result<Json<Value>, AppError> {
    let (limit, offset) = page(query.limit, query.offset, 50, 200)?;
    let items = state
        .sessions
        .list_sessions(
            usize::MAX,
            0,
            needle(query.q.as_deref()),
            query.include_subagents,
            Some(principal.key.name.as_str()),
        )
        .await?;
    Ok(Json(page_value(items, limit, offset)))
}

pub async fn export_sessions(
    principal: ApiKeyPrincipal,
    State(state): State<Arc<AppState>>,
    Query(query): Query<ExportQuery>,
) -> Result<Json<Value>, AppError> {
    if !principal
        .policy
        .scopes
        .iter()
        .any(|scope| scope == "sessions:export")
    {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            "API key lacks 'sessions:export' scope",
        ));
    }
    let limit = query.limit.unwrap_or(100);
    if limit == 0 || limit > 100 {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "limit must be between 1 and 100",
        ));
    }
    if query.after_id < 0 {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "after_id must be >= 0",
        ));
    }
    let cursor = match (&query.after_completed_at, query.after_id) {
        (None, 0) => None,
        (None, _) => {
            return Err(AppError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "after_completed_at is required when after_id is provided",
            ));
        }
        (Some(raw), id) => Some((parse_time(raw)?, id)),
    };
    let fetch = limit.saturating_add(1).min(100);
    let mut rows = state
        .sessions
        .export_interactions(cursor, fetch, Some(principal.key.name.as_str()))
        .await?;
    if !query.include_subagents {
        rows.retain(|row| !is_subagent(row));
    }
    let has_more = rows.len() > limit;
    rows.truncate(limit);
    let items: Vec<Value> = rows.iter().map(export_item).collect();
    let next_cursor = items.last().map(|item| {
        json!({
            "completed_at": item["completed_at"],
            "id": item["id"],
        })
    });
    Ok(Json(json!({
        "schema_version": "1",
        "items": items,
        "next_cursor": next_cursor,
        "has_more": has_more,
    })))
}

pub async fn client_session_detail(
    principal: ApiKeyPrincipal,
    State(state): State<Arc<AppState>>,
    Path(conversation_key): Path<String>,
    Query(query): Query<DetailQuery>,
) -> Result<Json<Value>, AppError> {
    let runtime = query
        .runtime_session_id
        .clone()
        .or(query.claude_session_id.clone());
    let detail = state
        .sessions
        .get_session_detail(
            &conversation_key,
            runtime.as_deref(),
            query.provider.as_deref(),
            Some(principal.key.name.as_str()),
        )
        .await?;
    // ターンが無いときはタイトルを付けない。別キーの custom title を漏らさない。
    let (title, custom_title, turns) = if let Some(detail) = detail {
        (
            detail.summary.title,
            detail.summary.custom_title,
            detail.interactions,
        )
    } else {
        (None, None, Vec::new())
    };
    Ok(Json(json!({
        "title": title,
        "custom_title": custom_title,
        "conversation_key": conversation_key,
        "runtime_session_id": query.runtime_session_id,
        "provider": query.provider,
        "claude_session_id": query.claude_session_id,
        "turns": turns,
    })))
}

pub async fn list_admin_sessions(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<SessionListQuery>,
) -> Result<Json<Value>, AppError> {
    let (limit, offset) = page(query.limit, query.offset, 50, 500)?;
    let items = state
        .sessions
        .list_sessions(
            usize::MAX,
            0,
            needle(query.q.as_deref()),
            query.include_subagents,
            None,
        )
        .await?;
    Ok(Json(page_value(items, limit, offset)))
}

pub async fn put_session_title(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Json(body): Json<TitleBody>,
) -> Result<Json<Value>, AppError> {
    if body.conversation_key.trim().is_empty() {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "conversation_key must not be empty",
        ));
    }
    let title = state
        .sessions
        .set_session_title(&body.conversation_key, body.title.as_deref())
        .await?;
    Ok(Json(json!({
        "conversation_key": body.conversation_key,
        "title": title,
    })))
}

pub async fn admin_session_detail(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(conversation_key): Path<String>,
    Query(query): Query<DetailQuery>,
) -> Result<Json<Value>, AppError> {
    let runtime = query
        .runtime_session_id
        .clone()
        .or(query.claude_session_id.clone());
    let turns = admin_turns(
        &state,
        &conversation_key,
        runtime.as_deref(),
        query.provider.as_deref(),
    )
    .await?;
    let custom_title = state.sessions.get_session_title(&conversation_key).await?;
    let title = custom_title
        .clone()
        .or_else(|| native_title(&turns))
        .or_else(|| prompt_title(&turns));
    Ok(Json(json!({
        "title": title,
        "custom_title": custom_title,
        "conversation_key": conversation_key,
        "runtime_session_id": query.runtime_session_id,
        "provider": query.provider,
        "claude_session_id": query.claude_session_id,
        "turns": turns,
    })))
}

pub async fn list_interactions(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<InteractionQuery>,
) -> Result<Json<Value>, AppError> {
    let (limit, offset) = page(query.limit, query.offset, 50, 500)?;
    let mut rows = completed_interactions(&state).await?;
    if !query.include_subagents {
        rows.retain(|row| !is_subagent(row));
    }
    if let Some(model) = query.model.as_deref() {
        rows.retain(|row| row.model == model);
    }
    if let Some(source) = query.source.as_deref() {
        rows.retain(|row| row.source.as_deref() == Some(source));
    }
    if let Some(status) = query.status.as_deref() {
        rows.retain(|row| row.status == status);
    }
    if let Some(key) = query.conversation_key.as_deref() {
        rows.retain(|row| row.conversation_key.as_deref() == Some(key));
    }
    Ok(Json(page_value(rows, limit, offset)))
}

pub async fn interaction_detail(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, AppError> {
    let rows = completed_interactions(&state).await?;
    let row = rows.into_iter().find(|row| row.id == id).ok_or_else(|| {
        AppError::new(StatusCode::NOT_FOUND, format!("interaction {id} not found"))
    })?;
    Ok(Json(serde_json::to_value(row).map_err(encode_error)?))
}

pub async fn interaction_events(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Query(query): Query<EventQuery>,
) -> Result<Json<Value>, AppError> {
    let events = state.sessions.list_events(id).await?;
    let known = !events.is_empty()
        || completed_interactions(&state)
            .await?
            .iter()
            .any(|row| row.id == id);
    if !known {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            format!("interaction {id} not found"),
        ));
    }
    let items: Vec<_> = events
        .into_iter()
        .filter(|event| i64::from(event.seq) > query.after_seq)
        .collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn stats(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, AppError> {
    let day = state.sessions.compute_hourly_stats(24).await?;
    let week = state.sessions.compute_hourly_stats(168).await?;
    Ok(Json(json!({
        "past_24h": stats_bucket(&day),
        "past_7d": stats_bucket(&week),
    })))
}

pub async fn hourly_stats(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<HoursQuery>,
) -> Result<Json<Value>, AppError> {
    let hours = query.hours.unwrap_or(24);
    if !(1..=168).contains(&hours) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "hours must be between 1 and 168",
        ));
    }
    let buckets = state.sessions.compute_hourly_stats(hours).await?;
    let items: Vec<Value> = buckets
        .iter()
        .map(|bucket| {
            json!({
                "hour": bucket.hour.to_rfc3339(),
                "requests": bucket.stats.interactions,
                "successful": bucket.stats.completed,
                "failed": bucket.stats.failed,
                "tokens_in": bucket.stats.tokens_in,
                "tokens_out": bucket.stats.tokens_out,
            })
        })
        .collect();
    Ok(Json(json!({ "hours": hours, "items": items })))
}

fn page(
    limit: Option<usize>,
    offset: Option<usize>,
    default_limit: usize,
    max_limit: usize,
) -> Result<(usize, usize), AppError> {
    let limit = limit.unwrap_or(default_limit);
    let offset = offset.unwrap_or(0);
    if limit == 0 || limit > max_limit {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("limit must be between 1 and {max_limit}"),
        ));
    }
    Ok((limit, offset))
}

fn page_value<T: serde::Serialize>(items: Vec<T>, limit: usize, offset: usize) -> Value {
    let total = items.len();
    let items: Vec<T> = items.into_iter().skip(offset).take(limit).collect();
    json!({
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset,
    })
}

fn needle(q: Option<&str>) -> Option<&str> {
    q.map(str::trim).filter(|value| !value.is_empty())
}

fn parse_time(value: &str) -> Result<DateTime<Utc>, AppError> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .map_err(|_| AppError::new(StatusCode::BAD_REQUEST, "invalid after_completed_at"))
}

fn export_item(row: &InteractionRecord) -> Value {
    let metadata = if row.metadata.is_object() {
        row.metadata.clone()
    } else {
        json!({})
    };
    json!({
        "id": row.id,
        "request_id": row.request_id,
        "conversation_key": row.conversation_key,
        "provider": row.provider,
        "runtime_session_id": row.runtime_session_id,
        "model": row.model,
        "source": row.source,
        "received_at": row.received_at.to_rfc3339(),
        "completed_at": row.completed_at.map(|time| time.to_rfc3339()),
        "prompt": row.prompt,
        "response": row.response,
        "deleted": row.deleted_at.is_some(),
        "metadata": metadata,
    })
}

fn is_subagent(row: &InteractionRecord) -> bool {
    row.metadata.get("is_subagent") == Some(&Value::Bool(true))
        || row.metadata.get("agent_origin").and_then(Value::as_str) == Some("subagent")
}

fn native_title(turns: &[InteractionRecord]) -> Option<String> {
    turns.iter().rev().find_map(|turn| {
        turn.metadata
            .get("session_title")
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .map(str::to_owned)
    })
}

fn prompt_title(turns: &[InteractionRecord]) -> Option<String> {
    turns.iter().find_map(|turn| {
        turn.prompt
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(|line| line.trim().chars().take(120).collect())
    })
}

/// `SessionRepository` は完了行の `export_interactions` しか横断読み取りを公開していない。
/// 進行中ターンの本文はここからは返せない。
async fn completed_interactions(state: &AppState) -> Result<Vec<InteractionRecord>, AppError> {
    let mut rows = export_scope(&state.sessions, None).await?;
    rows.extend(export_scope(&state.sessions, Some("admin")).await?);
    for key in state.api_keys.list().await? {
        if key.name == "admin" {
            continue;
        }
        rows.extend(export_scope(&state.sessions, Some(key.name.as_str())).await?);
    }
    rows.sort_by(|left, right| {
        right
            .received_at
            .cmp(&left.received_at)
            .then(right.id.cmp(&left.id))
    });
    Ok(rows)
}

async fn export_scope(
    sessions: &SessionRepository,
    scope: Option<&str>,
) -> Result<Vec<InteractionRecord>, AppError> {
    let mut all = Vec::new();
    let mut cursor = None;
    for _ in 0..1_000 {
        let batch = sessions.export_interactions(cursor, 100, scope).await?;
        if batch.is_empty() {
            break;
        }
        let last = batch.last().cloned();
        let full = batch.len() == 100;
        all.extend(batch);
        if !full {
            break;
        }
        let Some(last) = last else { break };
        let Some(completed) = last.completed_at else {
            break;
        };
        cursor = Some((completed, last.id));
    }
    Ok(all)
}

async fn admin_turns(
    state: &AppState,
    key: &str,
    runtime: Option<&str>,
    provider: Option<&str>,
) -> Result<Vec<InteractionRecord>, AppError> {
    let mut turns = Vec::new();
    if let Some(detail) = state
        .sessions
        .get_session_detail(key, runtime, provider, None)
        .await?
    {
        turns.extend(detail.interactions);
    }
    if let Some(detail) = state
        .sessions
        .get_session_detail(key, runtime, provider, Some("admin"))
        .await?
    {
        turns.extend(detail.interactions);
    }
    for api_key in state.api_keys.list().await? {
        if api_key.name == "admin" {
            continue;
        }
        if let Some(detail) = state
            .sessions
            .get_session_detail(key, runtime, provider, Some(api_key.name.as_str()))
            .await?
        {
            turns.extend(detail.interactions);
        }
    }
    turns.sort_by_key(|row| (row.received_at, row.id));
    Ok(turns)
}

fn stats_bucket(rows: &[HourlyBucket]) -> Value {
    json!({
        "total_requests": rows.iter().map(|row| row.stats.interactions).sum::<usize>(),
        "successful": rows.iter().map(|row| row.stats.completed).sum::<usize>(),
        "failed": rows.iter().map(|row| row.stats.failed).sum::<usize>(),
        "total_tokens_in": rows.iter().map(|row| row.stats.tokens_in).sum::<i64>(),
        "total_tokens_out": rows.iter().map(|row| row.stats.tokens_out).sum::<i64>(),
        "avg_duration_ms": 0,
        "by_model": {},
        "by_source": {},
    })
}

fn encode_error(err: serde_json::Error) -> AppError {
    tracing::error!(error = %err, "json encode failed");
    AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "encode error")
}
