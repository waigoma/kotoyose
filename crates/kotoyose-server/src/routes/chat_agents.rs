//! 管理者の Console に子エージェントの一覧・要約・停止を公開する。
use crate::{auth::RequireAdmin, error::AppError, state::AppState};
use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, request::Parts},
};
use serde_json::{Value, json};
use std::sync::Arc;

/// 会話の子と通知の状態を返す。
pub(crate) async fn conversation(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<Value>, AppError> {
    Ok(Json(
        state.delegation.conversation_agents(&state, &key).await?,
    ))
}

/// 会話一覧で使う子の要約を返す。
pub(crate) async fn summary(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
) -> Json<Value> {
    Json(json!({"conversations": state.delegation.agents_summary(&state)}))
}

/// オーナーとして子を停止する。
pub(crate) async fn cancel(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    super::chat::require_admin_csrf(&parts)?;
    let snapshot = state
        .delegation
        .owner_cancel(&id)
        .await?
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "Unknown task"))?;
    Ok(Json(snapshot))
}
