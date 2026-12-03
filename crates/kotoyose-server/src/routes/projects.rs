//! プロジェクト (名前付きの作業場所) の一覧・保存・削除。
//! 参照先 (Place・モデル・toolset・承認プリセット) は設定で検査し、作業フォルダは Place の境界で作る。
use super::{
    chat::require_admin_csrf,
    folders::{FolderPurpose, create_folder_in, folder_site},
};
use crate::{auth::RequireAdmin, error::AppError, state::AppState};
use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, request::Parts},
};
use kotoyose_domain::{
    ConfigV2, ModelRef,
    approval::PresetId,
    config::valid_slug,
    resolve::{is_combo_name, model_offers_effort},
};
use kotoyose_storage::Project;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
pub struct ProjectBody {
    label: String,
    place: String,
    folder: String,
    model: Option<String>,
    effort: Option<String>,
    toolset: Option<String>,
    approval: Option<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    position: i32,
}

/// 項目が参照する値が設定にあるかを検査する。理由は設定の名前をそのまま文面にする。
fn check_references(config: &ConfigV2, body: &ProjectBody) -> Result<(), AppError> {
    let unprocessable = |detail: String| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, detail);
    if body.label.trim().is_empty() {
        return Err(unprocessable("label is required".into()));
    }
    if let Some(model) = &body.model
        && !model_known(config, model)
    {
        return Err(unprocessable(format!("unknown model: {model}")));
    }
    if let Some(effort) = &body.effort {
        let Some(model) = body.model.as_deref().filter(|model| !is_combo_name(model)) else {
            return Err(unprocessable("effort needs a model reference".into()));
        };
        if !model_offers_effort(config, model, effort) {
            return Err(unprocessable(format!(
                "effort {effort} is not offered by {model}"
            )));
        }
    }
    if let Some(toolset) = &body.toolset
        && !config.toolsets.contains_key(toolset)
    {
        return Err(unprocessable(format!("unknown toolset: {toolset}")));
    }
    if let Some(approval) = &body.approval
        && serde_json::from_value::<PresetId>(Value::String(approval.clone())).is_err()
    {
        return Err(unprocessable(format!(
            "unknown approval preset: {approval}"
        )));
    }
    Ok(())
}

/// モデル参照か combo 名か。モデル参照は形式が正しければよく、一覧にあるかは問わない
/// (API の一覧が取れていない間も保存できる)。
fn model_known(config: &ConfigV2, model: &str) -> bool {
    if is_combo_name(model) {
        config.pools.contains_key(model)
    } else {
        ModelRef::parse(model).is_ok()
    }
}

pub async fn list(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, AppError> {
    Ok(Json(json!({"projects": state.projects.list().await?})))
}

pub async fn put(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
    Json(body): Json<ProjectBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    // 項目名は設定の項目名と同じ slug 規則で検める。
    if !valid_slug(&name) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "project name must be a non-empty slug without traversal",
        ));
    }
    let site = {
        let config = state.config.read().await;
        check_references(&config, &body)?;
        folder_site(&config, &body.place)?
    };
    // 保存前に作業フォルダを確定させる。範囲外や失敗なら項目は保存しない。
    let created = create_folder_in(&state, site, body.folder, FolderPurpose::SaveProject).await?;
    let project = Project {
        name,
        label: body.label,
        place: body.place,
        folder: created.path,
        model: body.model,
        effort: body.effort,
        toolset: body.toolset,
        approval: body.approval,
        pinned: body.pinned,
        position: body.position,
    };
    state.projects.upsert(&project).await?;
    Ok(Json(
        json!({"project": project, "created": created.created}),
    ))
}

pub async fn delete(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
) -> Result<StatusCode, AppError> {
    require_admin_csrf(&parts)?;
    state.projects.delete(&name).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
#[path = "projects_tests.rs"]
mod tests;
