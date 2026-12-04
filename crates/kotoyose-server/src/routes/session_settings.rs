//! セッション設定の部分更新 (PUT /admin/sessions/settings)。保存前に参照先を検証する。
//! 設定の保存型 `SessionSettingsPatch` をそのまま wire 型に使う。項目ごとの「省略 / null / 値」の
//! 区別をここで再実装せずに済み、同じ形を二重管理しない。
use super::folders::known_place;
use crate::{auth::RequireAdmin, error::AppError, state::AppState};
use axum::{Json, extract::State, http::StatusCode};
use kotoyose_domain::approval::PresetId;
use kotoyose_storage::SessionSettingsPatch;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
pub(crate) struct SettingsBody {
    conversation_key: String,
    #[serde(flatten)]
    patch: SessionSettingsPatch,
}

fn unprocessable(message: String) -> AppError {
    AppError::new(StatusCode::UNPROCESSABLE_ENTITY, message)
}

/// 指定された (null 以外の) 承認・Place・project が実在することを確かめる。
/// 実行を左右する値なので、保存してから実行時に失敗させず、ここで一文の理由を返す。
async fn validate_references(
    state: &AppState,
    patch: &SessionSettingsPatch,
) -> Result<(), AppError> {
    if let Some(Some(approval)) = &patch.approval
        && serde_json::from_value::<PresetId>(Value::String(approval.clone())).is_err()
    {
        return Err(unprocessable(format!(
            "Approval preset '{approval}' is not known"
        )));
    }
    if let Some(Some(place)) = &patch.place {
        known_place(&*state.config.read().await, place)?;
    }
    if let Some(Some(project)) = &patch.project
        && !state
            .projects
            .list()
            .await?
            .iter()
            .any(|existing| &existing.name == project)
    {
        return Err(unprocessable(format!("Project '{project}' does not exist")));
    }
    Ok(())
}

/// 送られた項目だけを更新し、更新後の設定全体を返す。
pub(crate) async fn put_session_settings(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Json(body): Json<SettingsBody>,
) -> Result<Json<Value>, AppError> {
    if body.conversation_key.trim().is_empty() {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "conversation_key must not be empty",
        ));
    }
    let effort = body
        .patch
        .reasoning_effort
        .as_ref()
        .and_then(|effort| effort.as_deref());
    if super::chat_settings::invalid_effort(effort) {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "invalid reasoning_effort",
        ));
    }
    validate_references(&state, &body.patch).await?;
    let settings = state
        .sessions
        .patch_session_settings(&body.conversation_key, &body.patch)
        .await?;
    Ok(Json(json!({ "settings": settings })))
}
