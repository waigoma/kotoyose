//! 取り込み元の管理 API。ハンドラは解析と呼び出しだけを行う。
use super::chat::require_admin_csrf;
use crate::{
    auth::RequireAdmin,
    error::AppError,
    sources::{
        self, PolicyLocalReader,
        apply::{self, LocalChanges, Selection},
        catalog_credential,
        mutate::{self, UpdateRequest},
        source_error,
        view::{self, CatalogView, CheckView, DetachedView, ListView, PreviewView, SourceView},
    },
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, request::Parts},
};
use kotoyose_sources::model::{CatalogLocation, Resolved, SourceSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

/// `GET /admin/sources`
pub async fn list(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
) -> Result<Json<ListView>, AppError> {
    Ok(Json(sources::listing::overview(&state).await?))
}

#[derive(Deserialize)]
pub struct CatalogBody {
    location: CatalogLocation,
}

/// `POST /admin/sources/catalog`
pub async fn catalog(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<CatalogBody>,
) -> Result<Json<CatalogView>, AppError> {
    require_admin_csrf(&parts)?;
    let (token, secrets) = catalog_credential(&state, &body.location).await?;
    let client = state.source_client.clone();
    let (catalog, pin) = client
        .catalog(&body.location, token.as_ref(), &PolicyLocalReader)
        .await
        .map_err(|err| source_error(err, &secrets))?;
    Ok(Json(view::catalog_view(&catalog, &pin)))
}

#[derive(Deserialize)]
pub struct PreviewBody {
    origin: SourceSpec,
    source_id: Option<String>,
}

/// `POST /admin/sources/preview`
pub async fn preview(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<PreviewBody>,
) -> Result<Json<PreviewView>, AppError> {
    require_admin_csrf(&parts)?;
    Ok(Json(
        sources::preview::preview(&state, body.origin, body.source_id.as_deref()).await?,
    ))
}

#[derive(Serialize)]
pub struct SourceEnvelope {
    source: SourceView,
}

#[derive(Deserialize)]
pub struct InstallBody {
    origin: SourceSpec,
    resolved: Resolved,
    #[serde(flatten)]
    selection: Selection,
}

/// `POST /admin/sources`
pub async fn install(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<InstallBody>,
) -> Result<(StatusCode, Json<SourceEnvelope>), AppError> {
    require_admin_csrf(&parts)?;
    let source = mutate::install(&state, body.origin, body.resolved, body.selection).await?;
    Ok((StatusCode::CREATED, Json(SourceEnvelope { source })))
}

#[derive(Deserialize)]
pub struct UpdateBody {
    /// 送られたときだけ、記録の取得元と一致するか確かめる。
    origin: Option<SourceSpec>,
    resolved: Resolved,
    #[serde(flatten)]
    selection: Selection,
    local_changes: Option<LocalChanges>,
}

#[derive(Serialize)]
pub struct UpdateResponse {
    source: SourceView,
    detached: Vec<DetachedView>,
}

/// `POST /admin/sources/{id}/update`
pub async fn update(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    parts: Parts,
    Json(body): Json<UpdateBody>,
) -> Result<Json<UpdateResponse>, AppError> {
    require_admin_csrf(&parts)?;
    let request = UpdateRequest {
        origin: body.origin,
        resolved: body.resolved,
        selection: body.selection,
        local_changes: body.local_changes,
    };
    let (source, detached) = mutate::update(&state, &id, request).await?;
    Ok(Json(UpdateResponse {
        source,
        detached: view::detached_view(&detached),
    }))
}

/// `POST /admin/sources/{id}/check`
pub async fn check(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let check: CheckView = mutate::check(&state, &id).await?;
    Ok(Json(json!({"check": check})))
}

/// `POST /admin/sources/check`
pub async fn check_all(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let checks: BTreeMap<String, CheckView> = mutate::check_all(&state).await?;
    Ok(Json(json!({"checks": checks})))
}

/// `DELETE /admin/sources/{id}`
pub async fn forget(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let detached = apply::forget(&state, &id).await?;
    Ok(Json(json!({"detached": view::detached_view(&detached)})))
}

#[derive(Deserialize)]
pub struct EnableBody {
    name: Option<String>,
}

/// `POST /admin/sources/{id}/drafts/{draft}/enable`
pub async fn enable_draft(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((id, draft)): Path<(String, String)>,
    parts: Parts,
    Json(body): Json<EnableBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let name = apply::enable_draft(&state, &id, &draft, body.name).await?;
    Ok(Json(json!({"name": name})))
}

/// `DELETE /admin/sources/{id}/drafts/{draft}`
pub async fn discard_draft(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((id, draft)): Path<(String, String)>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    apply::discard_draft(&state, &id, &draft).await?;
    Ok(Json(json!({"status": "ok"})))
}

#[derive(Deserialize)]
pub struct OriginBody {
    origin: SourceSpec,
}

/// `PUT /admin/mcp-origins/{name}`
pub async fn put_origin(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
    Json(body): Json<OriginBody>,
) -> Result<Json<SourceEnvelope>, AppError> {
    require_admin_csrf(&parts)?;
    let source = mutate::declare_origin(&state, &name, body.origin).await?;
    Ok(Json(SourceEnvelope { source }))
}

/// `DELETE /admin/mcp-origins/{name}`
pub async fn delete_origin(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    mutate::clear_origin(&state, &name).await?;
    Ok(Json(json!({"status": "ok"})))
}
