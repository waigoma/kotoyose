//! Place の作業フォルダ一覧・作成・最近使ったフォルダ。
//! 境界は Place の roots だけで、Host は runtime の folders、Child は Child hub へ委ねる。
use super::chat::require_admin_csrf;
use crate::{ChildFolderError, auth::RequireAdmin, error::AppError, state::AppState};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{StatusCode, request::Parts},
};
use kotoyose_domain::{ConfigV2, Machine, Place};
use kotoyose_protocol::{
    FolderCreateRequest, FolderCreateResult, FolderErrorReason, FolderListRequest, FolderListResult,
};
use kotoyose_runtime::folders::{FolderError, contains, create_dir, list_dir};
use kotoyose_storage::RecentFolder;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path as FsPath, PathBuf},
    sync::Arc,
};

/// 最近使ったフォルダの表示件数。
const RECENT_LIMIT: usize = 8;
/// 最近の記録を最初に読む件数。範囲外の記録が続くときは `RECENT_SCAN_MAX` まで 4 倍ずつ広げる。
const RECENT_SCAN: usize = 64;
/// 読む件数の上限。これを超えて範囲外の記録だけが続く場合は、見つかった分だけを返す。
const RECENT_SCAN_MAX: usize = 4096;

/// フォルダを作る理由。Child が落ちているときの文面を決める。
#[derive(Clone, Copy)]
pub(crate) enum FolderPurpose {
    /// フォルダを一覧・作成する。
    Browse,
    BrowseHome,
    /// プロジェクトを保存する途中で作業フォルダを確かめる。
    SaveProject,
}

/// フォルダ操作の実行先。Place の `on` と roots から一度だけ決める。
pub(crate) enum FolderSite {
    Host { roots: Vec<PathBuf> },
    Child { name: String, roots: Vec<String> },
}

/// 設定から Place を引く。未知の Place と roots の無い Place は、フォルダ操作の前に拒否する。
pub(crate) fn folder_site(config: &ConfigV2, name: &str) -> Result<FolderSite, AppError> {
    let place = known_place(config, name)?;
    if place.roots.is_empty() {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            format!("Place '{name}' has no folder roots"),
        ));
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
            .map_err(|error| child_folder_error(&name, error, FolderPurpose::Browse)),
    }
}

/// root の内側にフォルダを作る。既にあれば `created` は false。
pub(crate) async fn create_folder_in(
    state: &AppState,
    site: FolderSite,
    path: String,
    purpose: FolderPurpose,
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
            .map_err(|error| child_folder_error(&name, error, purpose)),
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

/// Child の失敗を HTTP 応答にする。文面は Child の文言を返さず、名前を含む固定の文にする。
/// 範囲外かどうかは Child の構造化した理由で決め、文面では判定しない。
pub(crate) fn child_folder_error(
    name: &str,
    error: ChildFolderError,
    purpose: FolderPurpose,
) -> AppError {
    match error {
        ChildFolderError::Offline => match purpose {
            FolderPurpose::Browse | FolderPurpose::BrowseHome => AppError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("Child '{name}' is offline"),
            ),
            FolderPurpose::SaveProject => AppError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                format!(
                    "Child '{name}' is offline, so the project cannot be saved; save it again when the Child is online"
                ),
            ),
        },
        ChildFolderError::Unsupported => AppError::new(
            StatusCode::CONFLICT,
            match purpose {
                FolderPurpose::BrowseHome => {
                    format!("Child '{name}' must be updated to browse its folders")
                }
                _ => format!("Child '{name}' must be updated to browse folders"),
            },
        ),
        ChildFolderError::Timeout => AppError::new(
            StatusCode::GATEWAY_TIMEOUT,
            format!("Child '{name}' did not answer in time"),
        ),
        ChildFolderError::Rejected {
            reason: Some(FolderErrorReason::OutsideRoots),
            ..
        } => AppError::new(StatusCode::FORBIDDEN, FolderError::OutsideRoots.to_string()),
        ChildFolderError::Rejected {
            reason: Some(FolderErrorReason::NotFound),
            ..
        } => AppError::new(StatusCode::NOT_FOUND, FolderError::NotFound.to_string()),
        ChildFolderError::Rejected {
            reason: Some(FolderErrorReason::Disabled),
            ..
        } if matches!(purpose, FolderPurpose::BrowseHome) => AppError::new(
            StatusCode::FORBIDDEN,
            format!("Folder browsing is turned off on Child '{name}'"),
        ),
        ChildFolderError::Rejected { reason, message } => {
            tracing::warn!(child = name, ?reason, child_message = %message, "child rejected a folder request");
            AppError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("Child '{name}' rejected the folder request"),
            )
        }
    }
}

#[derive(Deserialize)]
pub struct FolderQuery {
    path: Option<String>,
}

/// Child の接続フォーム用に、その Child のホーム配下のフォルダを返す。
pub async fn list_child_home(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Query(query): Query<FolderQuery>,
) -> Result<Json<FolderListResult>, AppError> {
    let enrolled = state
        .registered_children()
        .iter()
        .any(|child| child["name"] == name);
    if !enrolled && !state.child_hub.names().contains(&name) {
        return Err(AppError::new(StatusCode::NOT_FOUND, "child not found"));
    }
    let request = kotoyose_protocol::HomeFolderListRequest {
        path: query.path.filter(|path| !path.is_empty()),
    };
    state
        .child_hub
        .list_home_folders(&name, request)
        .await
        .map(Json)
        .map_err(|error| child_folder_error(&name, error, FolderPurpose::BrowseHome))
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
    Ok(Json(
        create_folder_in(&state, site, body.path, FolderPurpose::Browse).await?,
    ))
}

/// `path` が Place の roots の内側かを調べ、字句を正規化した絶対パスを返す。
/// Host は実パス (symlink 解決後) で、Child は字句だけで比べる。roots の無い Place は cwd を受け付けない。
pub(crate) fn inside_roots(place: &Place, path: &str) -> Result<PathBuf, String> {
    if place.roots.is_empty() {
        return Err("The place has no folder roots; cwd is not accepted".into());
    }
    let normalized = kotoyose_domain::policy::normalize_path(path)
        .map_err(|_| format!("cwd {path:?} must be an absolute path without '..'"))?;
    let inside = match &place.on {
        Machine::Host => {
            let roots: Vec<PathBuf> = place.roots.iter().map(PathBuf::from).collect();
            contains(FsPath::new(&normalized), &roots)
        }
        Machine::Child(_) => place
            .roots
            .iter()
            .any(|root| kotoyose_domain::policy::path_within(&normalized, root).unwrap_or(false)),
    };
    if inside {
        Ok(PathBuf::from(normalized))
    } else {
        Err(format!("cwd {path:?} is outside the place roots"))
    }
}

/// 最近使われたフォルダ。Host の Place は現在の roots の内側だけを返す。
/// Child の Place は Host から Child のファイルシステムを確かめられないため絞らず、Child 側が使うときに範囲を見る。
pub async fn recent(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, AppError> {
    let (on, roots) = {
        let config = state.config.read().await;
        let place = known_place(&config, &name)?;
        (place.on.clone(), place.roots.clone())
    };
    let folders = recent_filled(&state, &name, on, roots).await?;
    Ok(Json(json!({"folders": folders})))
}

/// 範囲内の記録で上限件数を埋める。範囲外の記録が窓を占めたときは、埋まるか読み尽くすまで窓を広げる。
async fn recent_filled(
    state: &AppState,
    place: &str,
    on: Machine,
    roots: Vec<String>,
) -> Result<Vec<RecentFolder>, AppError> {
    let mut scan = RECENT_SCAN;
    loop {
        let recorded = state.sessions.recent_folders(place, scan).await?;
        let exhausted = recorded.len() < scan;
        let (on, roots) = (on.clone(), roots.clone());
        let folders = tokio::task::spawn_blocking(move || recent_within(&on, &roots, recorded))
            .await
            .map_err(|_| blocking_failed())?;
        if folders.len() >= RECENT_LIMIT || exhausted || scan >= RECENT_SCAN_MAX {
            return Ok(folders);
        }
        scan = (scan * 4).min(RECENT_SCAN_MAX);
    }
}

/// 記録を Place の表示対象に絞り、上限件数で切る。絞った後に切るので、範囲外の記録が枠を奪わない。
fn recent_within(on: &Machine, roots: &[String], recorded: Vec<RecentFolder>) -> Vec<RecentFolder> {
    match on {
        Machine::Host => {
            let roots: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
            recorded
                .into_iter()
                .filter(|folder| contains(FsPath::new(&folder.path), &roots))
                .take(RECENT_LIMIT)
                .collect()
        }
        Machine::Child(_) => recorded.into_iter().take(RECENT_LIMIT).collect(),
    }
}

/// Place を名前で引く。無ければ 422 で拒否する。
pub(crate) fn known_place<'a>(config: &'a ConfigV2, name: &str) -> Result<&'a Place, AppError> {
    config.places.get(name).ok_or_else(|| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("Place '{name}' is not configured"),
        )
    })
}

#[cfg(test)]
#[path = "folders_tests.rs"]
mod tests;
