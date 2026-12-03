//! 取り込み元の管理 API (一覧・カタログ・プレビュー)。ハンドラは解析と呼び出しだけを行う。
use super::chat::require_admin_csrf;
use crate::{
    auth::RequireAdmin,
    error::AppError,
    sources::{
        self, PolicyLocalReader, catalog_credential, source_error,
        view::{self, CatalogView, ListView, PreviewView},
    },
    state::AppState,
};
use axum::{Json, extract::State, http::request::Parts};
use kotoyose_sources::model::{CatalogLocation, SourceSpec};
use serde::Deserialize;
use std::sync::Arc;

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
