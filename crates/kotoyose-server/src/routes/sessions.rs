use std::{collections::HashMap, sync::Arc};

use super::turns::busy;
use crate::ADMIN_OWNER;
use crate::turns::Status;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use kotoyose_storage::{
    HourlyBucket, InteractionRecord, SessionScope, SessionSelection, SessionSubagents,
};
use serde::{Deserialize, Serialize};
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
    include_subagents: Option<bool>,
}

impl DetailQuery {
    fn selection<'a>(&'a self, scope: SessionScope<'a>) -> SessionSelection<'a> {
        let runtime = self
            .runtime_session_id
            .as_deref()
            .or(self.claude_session_id.as_deref());
        let provider = self.provider.as_deref();
        let subagents = match self.include_subagents {
            Some(true) => SessionSubagents::Include,
            Some(false) => SessionSubagents::Exclude,
            None if runtime.is_none() && provider.is_none() => SessionSubagents::Include,
            None => SessionSubagents::Exclude,
        };
        SessionSelection {
            runtime,
            provider,
            scope,
            subagents,
        }
    }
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
    let detail = state
        .sessions
        .session_detail(
            &conversation_key,
            query.selection(SessionScope::Owner(Some(principal.key.name.as_str()))),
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
        "turns": turns.iter().map(client_session_turn).collect::<Vec<_>>(),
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
    let mut live: HashMap<_, _> = state
        .turns
        .list(ADMIN_OWNER)
        .into_iter()
        .filter_map(|turn| live_status(turn.status).map(|status| (turn.conversation_key, status)))
        .collect();
    let items = items
        .into_iter()
        .map(|summary| {
            // 一覧は新しい順なので、会話の最初の行だけに実行状態を付ける。
            let live_status = live.remove(&summary.conversation_key);
            AdminSessionItem {
                summary,
                is_active: live_status.is_some(),
                live_status,
            }
        })
        .collect();
    Ok(Json(page_value(items, limit, offset)))
}

#[derive(Serialize)]
struct AdminSessionItem {
    #[serde(flatten)]
    summary: kotoyose_storage::SessionSummary,
    is_active: bool,
    live_status: Option<Status>,
}

fn live_status(status: Status) -> Option<Status> {
    match status {
        Status::Running | Status::AwaitingApproval => Some(status),
        Status::Completed | Status::Failed => None,
    }
}

fn admin_conversation_key(key: Option<Path<String>>, uri: Uri) -> String {
    // 静的ルートと同名の会話も GET / DELETE で扱う。
    key.map_or_else(
        || uri.path().rsplit('/').next().unwrap().to_owned(),
        |Path(key)| key,
    )
}

pub(crate) async fn delete_admin_session(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    key: Option<Path<String>>,
    uri: Uri,
    Query(query): Query<DetailQuery>,
) -> Result<Response, AppError> {
    let conversation_key = admin_conversation_key(key, uri);
    let Ok(lease) = state.turns.reserve(ADMIN_OWNER, &conversation_key) else {
        return Ok(busy());
    };
    let result = delete_reserved_session(&state, &conversation_key, &query).await;
    drop(lease);
    // 予約の保持中に終わった子の起床は見送られているので、解放後に確かめ直す。
    state
        .delegation
        .try_wake(&state, ADMIN_OWNER, &conversation_key);
    result
}

async fn delete_reserved_session(
    state: &Arc<AppState>,
    conversation_key: &str,
    query: &DetailQuery,
) -> Result<Response, AppError> {
    let selection = query.selection(SessionScope::All);
    let handoffs = if selection.runtime.is_some()
        || selection.provider.is_some()
        || query.include_subagents.is_some()
    {
        state
            .sessions
            .delete_session_selection_with_handoffs(conversation_key, selection)
            .await?
            .1
    } else {
        state
            .delegation
            .forget_conversation(state, ADMIN_OWNER, conversation_key)
            .await?;
        let (keys, handoffs) = state
            .sessions
            .delete_session_with_handoffs(conversation_key)
            .await?;
        for key in keys {
            state.runtime.sessions.remove(&key);
        }
        // 削除した会話の保持中ターンを残すと、Console が存在しない interaction を取得しに行く。
        state.turns.forget_finished(ADMIN_OWNER, conversation_key);
        handoffs
    };
    for record in handoffs {
        super::handoff::remove_file(state, conversation_key, &record).await;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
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
    key: Option<Path<String>>,
    uri: Uri,
    Query(query): Query<DetailQuery>,
) -> Result<Json<Value>, AppError> {
    let conversation_key = admin_conversation_key(key, uri);
    let turns = state
        .sessions
        .session_detail(&conversation_key, query.selection(SessionScope::All))
        .await?
        .map(|detail| detail.interactions)
        .unwrap_or_default();
    let record = state
        .sessions
        .handoff(&conversation_key, ADMIN_OWNER)
        .await?;
    let rewind_context = record
        .as_ref()
        .and_then(|record| record.kept.as_deref())
        .unwrap_or_default();
    let handoff = record.as_ref().map(|record| {
            json!({"from":record.from,"to":record.to,"source_session":record.source_session,
            "turns_total":record.turns_total,"turns_included":record.turns_included,
            "file":record.file,"created_at":record.created_at,
            "kept_truncated":record.kept_truncated,"kind":record.kind,"mode":record.mode,"cut_before":record.cut_before,"cut_preview":record.cut_preview})
        });
    let settings = state
        .sessions
        .get_session_settings(&conversation_key)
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
        "settings": settings,
        "handoff": handoff,
        "rewind_context": rewind_context,
    })))
}

#[derive(Deserialize)]
pub struct HandoffTailQuery {
    conversation_key: String,
}

pub async fn admin_handoff_tail(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<HandoffTailQuery>,
) -> Result<Json<Value>, AppError> {
    let record = state
        .sessions
        .handoff(&query.conversation_key, ADMIN_OWNER)
        .await?
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "handoff not found"))?;
    Ok(Json(json!({"tail":record.tail})))
}

pub async fn list_interactions(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<InteractionQuery>,
) -> Result<Json<Value>, AppError> {
    let (limit, offset) = page(query.limit, query.offset, 50, 500)?;
    let mut owners: Vec<_> = state
        .api_keys
        .list()
        .await?
        .into_iter()
        .map(|key| key.name)
        .collect();
    if !owners.iter().any(|name| name == ADMIN_OWNER) {
        owners.push(ADMIN_OWNER.into());
    }
    let filter = kotoyose_storage::InteractionListFilter {
        owners,
        model: query.model,
        source: query.source,
        status: query.status,
        conversation_key: query.conversation_key,
        include_subagents: query.include_subagents,
    };
    let (items, total) = state
        .sessions
        .list_paginated(&filter, limit, offset)
        .await?;
    Ok(Json(
        json!({"items":items,"total":total,"limit":limit,"offset":offset}),
    ))
}

pub async fn interaction_detail(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, AppError> {
    let row = state.sessions.find_by_id(id).await?.ok_or_else(|| {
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
    let known = state.sessions.find_by_id(id).await?.is_some();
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
    Ok(Json(json!({ "events": items, "items": items })))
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

fn client_session_turn(row: &InteractionRecord) -> Value {
    let mut turn = json!(row);
    if let Some(fields) = turn.as_object_mut() {
        fields.remove("metrics");
    }
    turn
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

fn stats_bucket(rows: &[HourlyBucket]) -> Value {
    let duration_sum = rows
        .iter()
        .map(|row| row.stats.duration_sum_ms)
        .sum::<i64>();
    let duration_count = rows.iter().map(|row| row.stats.duration_count).sum::<i64>();
    json!({
        "total_requests": rows.iter().map(|row| row.stats.interactions).sum::<usize>(),
        "successful": rows.iter().map(|row| row.stats.completed).sum::<usize>(),
        "failed": rows.iter().map(|row| row.stats.failed).sum::<usize>(),
        "total_tokens_in": rows.iter().map(|row| row.stats.tokens_in).sum::<i64>(),
        "total_tokens_out": rows.iter().map(|row| row.stats.tokens_out).sum::<i64>(),
        "avg_duration_ms": duration_sum.checked_div(duration_count).unwrap_or(0),
        "by_model": {},
        "by_source": {},
    })
}

fn encode_error(err: serde_json::Error) -> AppError {
    tracing::error!(error = %err, "json encode failed");
    AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "encode error")
}
