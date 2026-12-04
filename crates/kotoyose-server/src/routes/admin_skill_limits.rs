//! Skill のサイズ上限 (`settings.skill_limits`) の管理 API。
//!
//! 値は通常の設定の書き込み経路 (`commit_config`) で保存するため、ロックとバックアップは
//! 他の設定変更と同じ。Sources・Library・実行時は使用時点の設定から読む。
use super::chat::require_admin_csrf;
use crate::{auth::RequireAdmin, error::AppError, state::AppState};
use axum::{Json, extract::State, http::request::Parts};
use kotoyose_domain::SkillLimits;
use serde_json::{Value, json};
use std::sync::Arc;

fn view(limits: SkillLimits) -> Value {
    json!({
        "file_bytes": limits.file_bytes,
        "skill_bytes": limits.skill_bytes,
        "defaults": SkillLimits::DEFAULT,
        "bounds": {
            "file_bytes": {"min": SkillLimits::MIN_FILE_BYTES, "max": SkillLimits::MAX_FILE_BYTES},
            // skill_bytes の下限は設定中の file_bytes。
            "skill_bytes": {"min": SkillLimits::MIN_FILE_BYTES, "max": SkillLimits::MAX_SKILL_BYTES},
        },
    })
}

/// `GET /admin/settings/skill-limits`
pub async fn get(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(view(state.config.read().await.skill_limits()))
}

/// `PUT /admin/settings/skill-limits` — `{file_bytes, skill_bytes}` (整数のバイト数)。範囲外は 422。
pub async fn put(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<Value>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let invalid = || {
        AppError::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "file_bytes and skill_bytes must be integers",
        )
    };
    let integer = |key: &str| -> Result<usize, AppError> {
        body.get(key)
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(invalid)
    };
    let limits = SkillLimits {
        file_bytes: integer("file_bytes")?,
        skill_bytes: integer("skill_bytes")?,
    };
    let mut guard = state.config.write().await;
    let mut next = guard.clone();
    next.set_skill_limits(limits)?;
    *guard = state.commit_config(next).await?;
    let mut result = view(guard.skill_limits());
    result["status"] = json!("ok");
    Ok(Json(result))
}
