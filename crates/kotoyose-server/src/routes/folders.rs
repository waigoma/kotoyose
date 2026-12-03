//! Place の作業フォルダ一覧・作成・最近使ったフォルダ。
//! 境界は Place の roots だけで、Host は runtime の folders、Child は Child hub へ委ねる。
use super::chat::require_admin_csrf;
use crate::{ChildFolderError, auth::RequireAdmin, error::AppError, state::AppState};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{StatusCode, request::Parts},
};
use kotoyose_domain::{ConfigV2, Machine};
use kotoyose_protocol::{
    FolderCreateRequest, FolderCreateResult, FolderListRequest, FolderListResult,
};
use kotoyose_runtime::folders::{FolderError, create_dir, list_dir};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};

/// 最近使ったフォルダの表示件数。
const RECENT_LIMIT: usize = 8;

/// フォルダ操作の実行先。Place の `on` と roots から一度だけ決める。
pub(crate) enum FolderSite {
    Host { roots: Vec<PathBuf> },
    Child { name: String, roots: Vec<String> },
}

/// 設定から Place を引く。未知の Place と roots の無い Place は、フォルダ操作の前に拒否する。
pub(crate) fn folder_site(config: &ConfigV2, place: &str) -> Result<FolderSite, AppError> {
    let place = config
        .places
        .get(place)
        .ok_or_else(|| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "unknown place"))?;
    if place.roots.is_empty() {
        return Err(AppError::new(StatusCode::CONFLICT, "place_has_no_roots"));
    }
    Ok(match &place.on {
        Machine::Host => FolderSite::Host {
            roots: place.roots.iter().map(PathBuf::from).collect(),
        },
        Machine::Child(name) => FolderSite::Child {
            name: name.clone(),
            roots: place.roots.clone(),
        },
    })
}

pub(crate) async fn list_folders_in(
    state: &AppState,
    site: FolderSite,
    path: Option<String>,
) -> Result<FolderListResult, AppError> {
    match site {
        FolderSite::Host { roots } => {
            let path = path.map(PathBuf::from);
            tokio::task::spawn_blocking(move || list_dir(path.as_deref(), &roots))
                .await
                .map_err(|_| blocking_failed())?
                .map_err(host_folder_error)
        }
        FolderSite::Child { name, roots } => state
            .child_hub
            .list_folders(&name, FolderListRequest { path, roots })
            .await
            .map_err(child_folder_error),
    }
}

/// root の内側にフォルダを作る。既にあれば `created` は false。
pub(crate) async fn create_folder_in(
    state: &AppState,
    site: FolderSite,
    path: String,
) -> Result<FolderCreateResult, AppError> {
    match site {
        FolderSite::Host { roots } => {
            let path = PathBuf::from(path);
            tokio::task::spawn_blocking(move || create_dir(&path, &roots))
                .await
                .map_err(|_| blocking_failed())?
                .map_err(host_folder_error)
        }
        FolderSite::Child { name, roots } => state
            .child_hub
            .create_folder(&name, FolderCreateRequest { path, roots })
            .await
            .map_err(child_folder_error),
    }
}

fn blocking_failed() -> AppError {
    AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "folder task failed")
}

/// runtime の拒否理由をそのまま文面にし、範囲外だけ 403 にする。
fn host_folder_error(error: FolderError) -> AppError {
    let status = match error {
        FolderError::NotAbsolute | FolderError::ParentSegment | FolderError::NotDirectory => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        FolderError::OutsideRoots => StatusCode::FORBIDDEN,
        FolderError::NotFound => StatusCode::NOT_FOUND,
        FolderError::Io => StatusCode::INTERNAL_SERVER_ERROR,
    };
    AppError::new(status, error.to_string())
}

/// Child の拒否文面は runtime の FolderError と同じ定数で、範囲外かどうかを見分ける。
fn child_folder_error(error: ChildFolderError) -> AppError {
    match error {
        ChildFolderError::Offline => {
            AppError::new(StatusCode::SERVICE_UNAVAILABLE, "child_offline")
        }
        ChildFolderError::Unsupported => {
            AppError::new(StatusCode::CONFLICT, "child_folders_unsupported")
        }
        ChildFolderError::Timeout => AppError::new(StatusCode::GATEWAY_TIMEOUT, "child_timeout"),
        ChildFolderError::Rejected(message) if message == FolderError::OutsideRoots.to_string() => {
            AppError::new(StatusCode::FORBIDDEN, message)
        }
        ChildFolderError::Rejected(message) => {
            AppError::new(StatusCode::UNPROCESSABLE_ENTITY, message)
        }
    }
}

#[derive(Deserialize)]
pub struct FolderQuery {
    path: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateFolderBody {
    path: String,
}

pub async fn list(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(place): Path<String>,
    Query(query): Query<FolderQuery>,
) -> Result<Json<FolderListResult>, AppError> {
    let site = folder_site(&*state.config.read().await, &place)?;
    // 空の path は root 自体の一覧と同じ扱い。
    let path = query.path.filter(|path| !path.is_empty());
    Ok(Json(list_folders_in(&state, site, path).await?))
}

pub async fn create(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(place): Path<String>,
    parts: Parts,
    Json(body): Json<CreateFolderBody>,
) -> Result<Json<FolderCreateResult>, AppError> {
    require_admin_csrf(&parts)?;
    let site = folder_site(&*state.config.read().await, &place)?;
    Ok(Json(create_folder_in(&state, site, body.path).await?))
}

/// 最近使われたフォルダ。一覧の境界は Place の roots で、ここでは保存済みの記録を返すだけ。
pub async fn recent(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(place): Path<String>,
) -> Result<Json<Value>, AppError> {
    known_place(&*state.config.read().await, &place)?;
    let folders = state.sessions.recent_folders(&place, RECENT_LIMIT).await?;
    Ok(Json(json!({"folders": folders})))
}

pub(crate) fn known_place(config: &ConfigV2, place: &str) -> Result<(), AppError> {
    if config.places.contains_key(place) {
        Ok(())
    } else {
        Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unknown place",
        ))
    }
}
