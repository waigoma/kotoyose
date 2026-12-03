//! プロジェクト (名前付きの作業場所) の一覧・保存・削除。
//! 参照先 (Place・engine・toolset・承認プリセット) は設定で検査し、作業フォルダは Place の境界で作る。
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
use kotoyose_domain::{ConfigV2, approval::PresetId, config::valid_slug};
use kotoyose_storage::Project;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
pub struct ProjectBody {
    label: String,
    place: String,
    folder: String,
    engine: Option<String>,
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
    if let Some(engine) = &body.engine
        && !config.engines.contains_key(engine)
    {
        return Err(unprocessable(format!("unknown engine: {engine}")));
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
        engine: body.engine,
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
