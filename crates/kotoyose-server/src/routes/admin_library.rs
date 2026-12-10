//! Library (Prompts / Skills) の管理 API。
//!
//! 管理型 (設定に `path` がない) は本文を [`kotoyose_storage::LibraryStore`] に、
//! リンク型は設定が参照するファイルを読み書きする。設定と本文の両方を変える操作は
//! 設定の書き込みロックを保持したまま行い、途中で失敗したら本文側を元に戻す。
use super::chat::require_admin_csrf;
use super::tags::warn_tag_failure;
use crate::{
    auth::RequireAdmin,
    error::AppError,
    library::{self, LinkedTarget},
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, request::Parts},
};
use kotoyose_domain::{ConfigV2, PromptFile, SkillContent, SkillDef, SkillLimits, TagKind};
use kotoyose_sources::model::ItemKind;
use kotoyose_storage::{LibraryKind, library::SKILL_MAIN};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};

fn parse_kind(kind: &str) -> Result<LibraryKind, AppError> {
    LibraryKind::parse(kind)
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "unknown library kind"))
}

/// Library の種類に対応するタグの種類。Prompt と Skill は別の項目として扱う。
fn tag_kind(kind: LibraryKind) -> TagKind {
    match kind {
        LibraryKind::Prompts => TagKind::Prompt,
        LibraryKind::Skills => TagKind::Skill,
    }
}

fn mode(path: &Option<String>) -> &'static str {
    if path.is_some() { "linked" } else { "managed" }
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|_| AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "file task failed"))?
}

/// リンク型の本文ファイル。prompt はそのファイル、skill はディレクトリ内の `SKILL.md` かファイル自体。
fn linked_main_file(kind: LibraryKind, path: &str) -> Result<PathBuf, AppError> {
    let resolved = crate::linked_paths::validate(std::path::Path::new(path))?;
    let path = if kind == LibraryKind::Skills {
        resolved
    } else {
        PathBuf::from(path)
    };
    if kind == LibraryKind::Skills && library::linked_target(&path) == LinkedTarget::Directory {
        library::skill_dir_file(&path, SKILL_MAIN, false)?;
        Ok(path.join(SKILL_MAIN))
    } else {
        Ok(path)
    }
}

#[derive(Deserialize)]
pub struct ContentBody {
    content: String,
}

#[derive(Deserialize)]
pub struct RenameBody {
    name: String,
}

/// `GET /admin/library/{kind}` — 本文を読まずに設定と保存メタデータを一覧する。
/// `exists` はリンク型のみ、`file_count` は skill のみ。管理型は主文書の欠如を示す。
pub async fn list(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(kind): Path<String>,
) -> Result<Json<Value>, AppError> {
    let kind = parse_kind(&kind)?;
    let config = state.config.read().await;
    let entries: Vec<_> = match kind {
        LibraryKind::Prompts => config
            .prompts
            .iter()
            .map(|(name, entry)| (name.clone(), entry.path.clone()))
            .collect(),
        LibraryKind::Skills => config
            .skills
            .iter()
            .map(|(name, entry)| (name.clone(), entry.path.clone()))
            .collect(),
    };
    let summaries = state.library.summaries(kind).await?;
    let mut items = serde_json::Map::new();
    for (name, path) in entries {
        let (exists, file_count, missing_content) = match &path {
            None => {
                let (has_main, count) = summaries.get(&name).copied().unwrap_or_default();
                (
                    None,
                    (kind == LibraryKind::Skills).then_some(count),
                    !has_main,
                )
            }
            Some(path) => {
                let path = PathBuf::from(path);
                let (exists, count) = blocking(move || {
                    crate::linked_paths::validate(&path)?;
                    let target = library::linked_target(&path);
                    let count = match (kind, target) {
                        (LibraryKind::Prompts, _) => None,
                        (LibraryKind::Skills, LinkedTarget::File) => Some(1),
                        (LibraryKind::Skills, LinkedTarget::Missing) => Some(0),
                        (LibraryKind::Skills, LinkedTarget::Directory) => {
                            Some(library::count_skill_dir(&path)?)
                        }
                    };
                    Ok((target != LinkedTarget::Missing, count))
                })
                .await?;
                (Some(exists), count, false)
            }
        };
        items.insert(
            name,
            json!({"mode":mode(&path), "exists":exists,
            "file_count":file_count, "missing_content":missing_content}),
        );
    }
    Ok(Json(
        json!({"storage":state.library.backend(), "items":items}),
    ))
}

/// `GET /admin/library/{kind}/{name}`
pub async fn get_entry(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((kind, name)): Path<(String, String)>,
) -> Result<Json<Value>, AppError> {
    let kind = parse_kind(&kind)?;
    let (entry, limits) = {
        let config = state.config.read().await;
        (
            library::require_entry(&config, kind, &name)?,
            config.skill_limits(),
        )
    };
    let mut view = json!({
        "kind": kind.as_str(),
        "name": name,
        "mode": mode(&entry.path),
        "description": entry.description,
        "storage": state.library.backend(),
    });
    match &entry.path {
        None => {
            let main = state.library.get(kind, &name, kind.main_path()).await?;
            view["exists"] = json!(main.is_some());
            view["content"] = json!(
                main.as_ref()
                    .and_then(|d| d.content.as_text())
                    .unwrap_or("")
            );
            view["updated_at"] = json!(main.as_ref().map(|d| d.updated_at));
            if kind == LibraryKind::Skills {
                view["files"] = json!(state.library.list_files(kind, &name).await?);
                view["files_truncated"] = json!(false);
            }
        }
        Some(path) => {
            view["path"] = json!(path);
            let root = PathBuf::from(path);
            let main = linked_main_file(kind, path)?;
            crate::linked_paths::validate(&main)?;
            let (target, read, listing) = blocking(move || {
                let target = library::linked_target(&root);
                let read = if kind == LibraryKind::Skills && target == LinkedTarget::Directory {
                    library::read_skill_text(&root, SKILL_MAIN, &limits)
                } else {
                    library::read_text_file(&main, &limits)
                };
                let listing = (kind == LibraryKind::Skills && target == LinkedTarget::Directory)
                    .then(|| library::list_skill_dir(&root));
                Ok((target, read, listing))
            })
            .await?;
            view["target"] = json!(target);
            view["exists"] = json!(target != LinkedTarget::Missing);
            match read {
                Ok(Some((content, info))) => {
                    view["content"] = json!(content);
                    view["updated_at"] = json!(info.updated_at);
                }
                Ok(None) => view["content"] = Value::Null,
                Err(error) => {
                    view["content"] = Value::Null;
                    view["error"] = json!(error.detail);
                }
            }
            if kind == LibraryKind::Skills {
                match listing {
                    Some(Ok((files, truncated))) => {
                        view["files"] = json!(files);
                        view["files_truncated"] = json!(truncated);
                    }
                    Some(Err(error)) => {
                        view["files"] = json!([]);
                        view["error"] = json!(error.detail);
                    }
                    None => {
                        view["files"] = json!([]);
                        view["files_truncated"] = json!(false);
                    }
                }
            }
        }
    }
    Ok(Json(view))
}

/// `PUT /admin/library/{kind}/{name}/content` — `{content}` を本文として保存する。
pub async fn put_content(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((kind, name)): Path<(String, String)>,
    parts: Parts,
    Json(body): Json<ContentBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let kind = parse_kind(&kind)?;
    // 書き込み中に設定が変わらないよう、設定の読み取りロックを保持する。
    let config = state.config.read().await;
    let limits = config.skill_limits();
    library::check_content_size(&body.content, &limits)?;
    let entry = library::require_entry(&config, kind, &name)?;
    match entry.path {
        None => {
            let file = state
                .library
                .put_with(
                    kind,
                    &name,
                    kind.main_path(),
                    &body.content.as_str().into(),
                    &limits,
                )
                .await?;
            Ok(Json(json!({
                "status": "ok", "mode": "managed", "size": file.size, "updated_at": file.updated_at,
            })))
        }
        Some(path) => {
            let target = linked_main_file(kind, &path)?;
            let content = body.content;
            let info = blocking(move || {
                if kind == LibraryKind::Skills
                    && library::linked_target(std::path::Path::new(&path)) == LinkedTarget::Missing
                {
                    return Err(AppError::new(
                        StatusCode::NOT_FOUND,
                        "linked skill path not found",
                    ));
                }
                if kind == LibraryKind::Skills
                    && library::linked_target(std::path::Path::new(&path))
                        == LinkedTarget::Directory
                {
                    library::write_skill_file(
                        std::path::Path::new(&path),
                        SKILL_MAIN,
                        &content,
                        &limits,
                    )
                } else {
                    library::atomic_write(&target, &content, &limits)
                }
            })
            .await?;
            Ok(Json(json!({
                "status": "ok", "mode": "linked", "size": info.size, "updated_at": info.updated_at,
            })))
        }
    }
}

/// skill の付属ファイル操作の対象。管理型はストア、リンク型はディレクトリ内のパス。
enum FileTarget {
    Managed,
    Linked(PathBuf),
}

fn skill_target(config: &ConfigV2, name: &str) -> Result<FileTarget, AppError> {
    Ok(
        match library::require_entry(config, LibraryKind::Skills, name)?.path {
            None => FileTarget::Managed,
            Some(path) => FileTarget::Linked(PathBuf::from(path)),
        },
    )
}

fn check_relative(path: &str) -> Result<(), AppError> {
    kotoyose_storage::library::validate_relative_path(path)
        .map_err(|_| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid relative path"))
}

/// `GET /admin/library/skills/{name}/files/{*path}`
pub async fn get_file(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((name, path)): Path<(String, String)>,
) -> Result<Json<Value>, AppError> {
    check_relative(&path)?;
    let (target, limits) = {
        let config = state.config.read().await;
        (skill_target(&config, &name)?, config.skill_limits())
    };
    let not_found = || AppError::new(StatusCode::NOT_FOUND, "file not found");
    let (content, size, updated_at) = match target {
        FileTarget::Managed => {
            let doc = state
                .library
                .get(LibraryKind::Skills, &name, &path)
                .await?
                .ok_or_else(not_found)?;
            let size = doc.content.len() as u64;
            (doc.content, size, Some(doc.updated_at))
        }
        FileTarget::Linked(root) => {
            let relative = path.clone();
            let (content, info) =
                blocking(move || library::read_skill_file(&root, &relative, &limits))
                    .await?
                    .ok_or_else(not_found)?;
            (content, info.size, info.updated_at)
        }
    };
    Ok(Json(file_view(&path, &content, size, updated_at)))
}

/// ファイルの応答。テキストは本文を含め、バイナリは本文を返さず `binary: true` とサイズだけを示す。
fn file_view(
    path: &str,
    content: &SkillContent,
    size: u64,
    updated_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Value {
    json!({
        "path": path,
        "content": content.as_text(),
        "binary": content.is_binary(),
        "size": size,
        "updated_at": updated_at,
    })
}

/// `PUT /admin/library/skills/{name}/files/{*path}` — `{content}` を保存する。
pub async fn put_file(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((name, path)): Path<(String, String)>,
    parts: Parts,
    Json(body): Json<ContentBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    check_relative(&path)?;
    let config = state.config.read().await;
    let limits = config.skill_limits();
    library::check_content_size(&body.content, &limits)?;
    match skill_target(&config, &name)? {
        FileTarget::Managed => {
            let file = state
                .library
                .put_with(
                    LibraryKind::Skills,
                    &name,
                    &path,
                    &body.content.as_str().into(),
                    &limits,
                )
                .await?;
            Ok(Json(json!({
                "status": "ok", "path": path, "size": file.size, "updated_at": file.updated_at,
            })))
        }
        FileTarget::Linked(root) => {
            let relative = path.clone();
            let content = body.content;
            let info =
                blocking(move || library::write_skill_file(&root, &relative, &content, &limits))
                    .await?;
            Ok(Json(json!({
                "status": "ok", "path": path, "size": info.size, "updated_at": info.updated_at,
            })))
        }
    }
}

/// `DELETE /admin/library/skills/{name}/files/{*path}` — `SKILL.md` は削除できない。
pub async fn delete_file(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((name, path)): Path<(String, String)>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    check_relative(&path)?;
    if path == SKILL_MAIN {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "SKILL.md cannot be deleted",
        ));
    }
    let config = state.config.read().await;
    let removed = match skill_target(&config, &name)? {
        FileTarget::Managed => {
            state
                .library
                .delete_file(LibraryKind::Skills, &name, &path)
                .await?
        }
        FileTarget::Linked(root) => {
            let relative = path.clone();
            blocking(move || {
                let file = library::skill_dir_file(&root, &relative, false)?;
                file.delete().map_err(|_| {
                    AppError::new(StatusCode::CONFLICT, "file delete failed (links refused)")
                })
            })
            .await?
        }
    };
    if !removed {
        return Err(AppError::new(StatusCode::NOT_FOUND, "file not found"));
    }
    Ok(Json(json!({"status": "ok"})))
}

/// `POST /admin/library/{kind}/{name}/import` — リンク型の本文 (skill はツリー) を取り込み、
/// 設定から `path` を外して管理型にする。途中で失敗したら何も変えない。
pub async fn import(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((kind, name)): Path<(String, String)>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let kind = parse_kind(&kind)?;
    let mut guard = state.config.write().await;
    let limits = guard.skill_limits();
    let entry = library::require_entry(&guard, kind, &name)?;
    let Some(path) = entry.path else {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "entry is already managed",
        ));
    };
    let files = blocking(move || {
        let root = crate::linked_paths::validate(std::path::Path::new(&path))?;
        match (kind, library::linked_target(&root)) {
            (_, LinkedTarget::Missing) => Err(AppError::new(
                StatusCode::NOT_FOUND,
                "linked path not found",
            )),
            (LibraryKind::Skills, LinkedTarget::Directory) => {
                library::collect_skill_tree(&root, &limits)
            }
            (LibraryKind::Prompts, LinkedTarget::Directory) => Err(AppError::new(
                StatusCode::CONFLICT,
                "linked prompt path is a directory",
            )),
            (_, LinkedTarget::File) => {
                let (content, _) = library::read_text_file(&root, &limits)?
                    .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "linked path not found"))?;
                Ok(vec![(kind.main_path().to_owned(), content.into())])
            }
        }
    })
    .await?;
    let mut next = guard.clone();
    library::set_path(&mut next, kind, &name, None);
    next.validate()?;
    let previous = snapshot(&state, kind, &name).await?;
    state
        .library
        .replace_all_with(kind, &name, &files, &limits)
        .await?;
    *guard = match state.commit_config(next).await {
        Ok(saved) => saved,
        Err(error) => {
            restore(&state, kind, &name, &previous).await;
            return Err(error);
        }
    };
    Ok(Json(
        json!({"status": "ok", "mode": "managed", "files": files.len()}),
    ))
}

/// `POST /admin/library/{kind}/{name}/rename` — `{name}` へ改名し、alias の参照と管理型の本文を移す。
pub async fn rename(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((kind, name)): Path<(String, String)>,
    parts: Parts,
    Json(body): Json<RenameBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let kind = parse_kind(&kind)?;
    let mut guard = state.config.write().await;
    let mut next = guard.clone();
    library::rename_entry(&mut next, kind, &name, &body.name)?;
    next.validate()?;
    let moved = state.library.rename(kind, &name, &body.name).await?;
    *guard = match state.commit_config(next).await {
        Ok(saved) => saved,
        Err(error) => {
            if let Err(rollback) = state.library.rename(kind, &body.name, &name).await {
                tracing::error!(error = %rollback, "library rename rollback failed");
            }
            return Err(error);
        }
    };
    warn_tag_failure(
        state
            .tags
            .rename_entity(tag_kind(kind), &name, &body.name)
            .await,
        "rename",
        tag_kind(kind),
        &name,
    );
    if matches!(kind, LibraryKind::Skills) {
        crate::sources::follow_rename(&state, ItemKind::Skill, &name, &body.name).await;
    }
    Ok(Json(
        json!({"status": "ok", "name": body.name, "moved_documents": moved}),
    ))
}

async fn snapshot(
    state: &AppState,
    kind: LibraryKind,
    name: &str,
) -> Result<Vec<(String, SkillContent)>, AppError> {
    let mut documents = Vec::new();
    for file in state.library.list_files(kind, name).await? {
        if let Some(doc) = state.library.get(kind, name, &file.path).await? {
            documents.push((doc.path, doc.content));
        }
    }
    Ok(documents)
}

/// 以前の本文へ戻す。保存済みの内容は以前の上限で通っているため、設定の上限は使わない。
async fn restore(
    state: &AppState,
    kind: LibraryKind,
    name: &str,
    documents: &[(String, SkillContent)],
) {
    if let Err(error) = state
        .library
        .replace_all_with(kind, name, documents, &SkillLimits::CEILING)
        .await
    {
        tracing::error!(error = %error, "library rollback failed");
    }
}

/// 既存の CRUD (`PUT /admin/prompts/{name}` 等)。`path` を省略 (または空文字) すると管理型。
/// 管理型では任意の `content` を初期本文として保存する。本文がまだなければ空の本文を作る。
async fn put_entry(
    state: &AppState,
    kind: LibraryKind,
    name: String,
    mut body: Value,
) -> Result<Json<Value>, AppError> {
    let invalid = || {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid configuration entry",
        )
    };
    let object = body.as_object_mut().ok_or_else(invalid)?;
    let content = match object.remove("content") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text),
        Some(_) => return Err(invalid()),
    };
    if object
        .get("path")
        .is_some_and(|p| p.is_null() || p.as_str().is_some_and(|p| p.trim().is_empty()))
    {
        object.remove("path");
    }
    let mut guard = state.config.write().await;
    let mut next = guard.clone();
    let path = match kind {
        LibraryKind::Prompts => {
            let entry: PromptFile = serde_json::from_value(body).map_err(|_| invalid())?;
            let path = entry.path.clone();
            next.prompts.insert(name.clone(), entry);
            path
        }
        LibraryKind::Skills => {
            let entry: SkillDef = serde_json::from_value(body).map_err(|_| invalid())?;
            let path = entry.path.clone();
            next.skills.insert(name.clone(), entry);
            path
        }
    };
    next.validate()?;
    if let Some(path) = &path {
        linked_main_file(kind, path)?;
        if content.is_some() {
            return Err(AppError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "content is only accepted for managed entries; use the library content API",
            ));
        }
        *guard = state.commit_config(next).await?;
        return Ok(Json(json!({"status":"ok","name":name,"mode":"linked"})));
    }
    let limits = guard.skill_limits();
    if let Some(content) = &content {
        library::check_content_size(content, &limits)?;
    }
    let main = kind.main_path();
    if library::entry(&guard, kind, &name).is_none() {
        let previous = snapshot(state, kind, &name).await?;
        state
            .library
            .replace_all_with(
                kind,
                &name,
                &[(main.to_owned(), content.unwrap_or_default().into())],
                &limits,
            )
            .await?;
        *guard = match state.commit_config(next).await {
            Ok(saved) => saved,
            Err(error) => {
                restore(state, kind, &name, &previous).await;
                return Err(error);
            }
        };
        return Ok(Json(json!({"status":"ok","name":name,"mode":"managed"})));
    }
    let previous = state.library.get(kind, &name, main).await?;
    let written = match (&content, &previous) {
        (Some(content), _) => Some(content.as_str()),
        (None, None) => Some(""),
        (None, Some(_)) => None,
    };
    if let Some(text) = written {
        state
            .library
            .put_with(kind, &name, main, &text.into(), &limits)
            .await?;
    }
    *guard = match state.commit_config(next).await {
        Ok(saved) => saved,
        Err(error) => {
            if written.is_some() {
                let rollback = match &previous {
                    Some(doc) => state
                        .library
                        .put_with(kind, &name, main, &doc.content, &SkillLimits::CEILING)
                        .await
                        .map(drop),
                    None => state.library.delete_file(kind, &name, main).await.map(drop),
                };
                if let Err(rollback) = rollback {
                    tracing::error!(error = %rollback, "library rollback failed");
                }
            }
            return Err(error);
        }
    };
    Ok(Json(json!({"status":"ok","name":name,"mode":"managed"})))
}

/// 設定から削除し (alias / toolset からの参照も外す)、管理型の本文も消す。本文の削除失敗は記録だけして設定の削除を優先する。
async fn delete_entry(
    state: &AppState,
    kind: LibraryKind,
    name: String,
) -> Result<Json<Value>, AppError> {
    let mut guard = state.config.write().await;
    let mut next = guard.clone();
    let removed = match kind {
        LibraryKind::Prompts => next.prompts.remove(&name).is_some(),
        LibraryKind::Skills => next.skills.remove(&name).is_some(),
    };
    if !removed {
        return Err(AppError::new(StatusCode::NOT_FOUND, "entry not found"));
    }
    library::detach_entry_refs(&mut next, kind, &name);
    *guard = state.commit_config(next).await?;
    let deleted = match state.library.delete_all(kind, &name).await {
        Ok(count) => count,
        Err(error) => {
            tracing::warn!(error = %error, "library documents were not deleted");
            0
        }
    };
    warn_tag_failure(
        state.tags.delete_entity(tag_kind(kind), &name).await,
        "delete",
        tag_kind(kind),
        &name,
    );
    Ok(Json(json!({"status":"ok","deleted_documents":deleted})))
}

pub async fn prompts(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({"prompts": state.config.read().await.prompts}))
}
pub async fn skills(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({"skills": state.config.read().await.skills}))
}
pub async fn put_prompt(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
    Json(body): Json<Value>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    put_entry(&state, LibraryKind::Prompts, name, body).await
}
pub async fn put_skill(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
    Json(body): Json<Value>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    put_entry(&state, LibraryKind::Skills, name, body).await
}
pub async fn delete_prompt(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    delete_entry(&state, LibraryKind::Prompts, name).await
}
pub async fn delete_skill(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    delete_entry(&state, LibraryKind::Skills, name).await
}
