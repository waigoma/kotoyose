use super::chat::require_admin_csrf;
use super::tags::warn_tag_failure;
use crate::{auth::RequireAdmin, error::AppError, state::AppState};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{StatusCode, request::Parts},
};
use kotoyose_domain::{
    ConfigV2, McpServer, ModelOverride, ModelRef, TagKind, ToolsetRef, remove_toolset_refs,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};

/// 項目の削除後に、その項目のタグも消す。タグを持てない種類 (combo・place) は `None`。
/// 設定の削除は済んでいるので、タグの失敗は記録だけして削除の成功を返す。
async fn cascade_tags(state: &AppState, kind: Option<TagKind>, name: &str) {
    if let Some(kind) = kind {
        warn_tag_failure(
            state.tags.delete_entity(kind, name).await,
            "delete",
            kind,
            name,
        );
    }
}

/// alias の削除に合わせて、client の許可一覧と alias / toolset の委譲先から外す。
/// client の `*` は特定の alias を指さないので残す。
fn detach_alias_refs(config: &mut ConfigV2, name: &str) {
    for client in config.clients.values_mut() {
        client.aliases.retain(|alias| alias != name);
    }
    for alias in config.aliases.values_mut() {
        alias.delegates.retain(|delegate| delegate != name);
    }
    remove_toolset_refs(config, ToolsetRef::Delegate, name);
}

/// 削除時に他の項目からの参照を外さない種類に渡す。
fn keep_refs(_: &mut ConfigV2, _: &str) {}

macro_rules! crud {
    ($list:ident, $put:ident, $delete:ident, $field:ident, $tags:expr) => {
        crud!($list, $put, $delete, $field, $tags, keep_refs);
    };
    ($list:ident, $put:ident, $delete:ident, $field:ident, $tags:expr, $detach:expr) => {
        crud!(@list_delete $list, $delete, $field, $tags, $detach);
        pub async fn $put(_admin:RequireAdmin, State(state):State<Arc<AppState>>, Path(name):Path<String>, parts:Parts, Json(body):Json<Value>) -> Result<Json<Value>,AppError> {
            require_admin_csrf(&parts)?;
            let mut guard=state.config.write().await;
            let mut config=guard.clone();
            let entry=serde_json::from_value(body).map_err(|_| AppError::new(StatusCode::UNPROCESSABLE_ENTITY,"invalid configuration entry"))?;
            config.$field.insert(name.clone(),entry);
            *guard = state.commit_config(config).await?;
            Ok(Json(json!({"status":"ok","name":name})))
        }
    };
    (@list_delete $list:ident, $delete:ident, $field:ident, $tags:expr, $detach:expr) => {
        pub async fn $list(_admin:RequireAdmin, State(state):State<Arc<AppState>>) -> Json<Value> {
            Json(json!({stringify!($field): state.config.read().await.$field}))
        }
        pub async fn $delete(_admin:RequireAdmin, State(state):State<Arc<AppState>>, Path(name):Path<String>, parts:Parts) -> Result<Json<Value>,AppError> {
            require_admin_csrf(&parts)?;
            let mut guard=state.config.write().await;
            let mut config=guard.clone();
            if config.$field.remove(&name).is_none() { return Err(AppError::new(StatusCode::NOT_FOUND,"entry not found")); }
            $detach(&mut config, &name);
            *guard = state.commit_config(config).await?;
            cascade_tags(&state, $tags, &name).await;
            Ok(Json(json!({"status":"ok"})))
        }
    }
}

crud!(
    aliases,
    put_alias,
    delete_alias,
    aliases,
    Some(TagKind::Alias),
    detach_alias_refs
);
crud!(pools, put_pool, delete_pool, pools, None);
crud!(
    toolsets,
    put_toolset,
    delete_toolset,
    toolsets,
    Some(TagKind::Toolset)
);
crud!(places, put_place, delete_place, places, None);

/// MCP の削除。alias / toolset からの参照も同じ書き込みで外す。一覧は `admin_mcp::list` (伏せ字付き)。
pub async fn delete_mcp(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let mut guard = state.config.write().await;
    let mut config = guard.clone();
    if config.mcps.remove(&name).is_none() {
        return Err(AppError::new(StatusCode::NOT_FOUND, "entry not found"));
    }
    super::admin_mcp::detach_mcp_refs(&mut config, &name);
    *guard = state.commit_config(config).await?;
    state.mcp_status.write().await.invalidate(&name);
    cascade_tags(&state, Some(TagKind::Mcp), &name).await;
    Ok(Json(json!({"status":"ok"})))
}

/// 一覧で伏せた `***` は、同名 MCP の同じ env / headers キーに保存済みの値へ戻す。
pub async fn put_mcp(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
    Json(body): Json<Value>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let mut entry: McpServer = serde_json::from_value(body).map_err(|_| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid configuration entry",
        )
    })?;
    let mut guard = state.config.write().await;
    restore_masked_values(&mut entry, guard.mcps.get(&name))?;
    let mut config = guard.clone();
    config.mcps.insert(name.clone(), entry);
    *guard = state.commit_config(config).await?;
    state.mcp_status.write().await.invalidate(&name);
    Ok(Json(json!({"status":"ok","name":name})))
}

pub(super) fn restore_masked_values(
    next: &mut McpServer,
    current: Option<&McpServer>,
) -> Result<(), AppError> {
    // stdio は command / args だけでなく env 全体が実行文脈になる。NODE_OPTIONS や
    // LD_PRELOAD 等の追加・変更で伏せ字値を持ち出せないよう、伏せ字以外の env も不変を要求する。
    let same_destination = match (&*next, current) {
        (
            McpServer::Stdio { command, args, env },
            Some(McpServer::Stdio {
                command: old_command,
                args: old_args,
                env: old_env,
            }),
        ) => {
            command == old_command
                && args == old_args
                && env.keys().eq(old_env.keys())
                && env
                    .iter()
                    .all(|(key, value)| value == "***" || old_env.get(key) == Some(value))
        }
        (McpServer::Http { url, .. }, Some(McpServer::Http { url: old_url, .. }))
        | (McpServer::Sse { url, .. }, Some(McpServer::Sse { url: old_url, .. })) => url == old_url,
        _ => false,
    };
    let has_mask = match &*next {
        McpServer::Stdio { env, .. } => env.values().any(|v| v == "***"),
        McpServer::Http { headers, .. } | McpServer::Sse { headers, .. } => {
            headers.values().any(|v| v == "***")
        }
    };
    if has_mask && current.is_some() && !same_destination {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "masked values can only be reused with the same destination; re-enter them",
        ));
    }
    let (values, saved) = match next {
        McpServer::Stdio { env, .. } => (
            env,
            match current {
                Some(McpServer::Stdio { env, .. }) => Some(env),
                _ => None,
            },
        ),
        McpServer::Http { headers, .. } | McpServer::Sse { headers, .. } => (
            headers,
            match current {
                Some(McpServer::Http { headers, .. } | McpServer::Sse { headers, .. }) => {
                    Some(headers)
                }
                _ => None,
            },
        ),
    };
    for (key, value) in values.iter_mut().filter(|(_, value)| *value == "***") {
        *value = saved
            .and_then(|saved| saved.get(key))
            .ok_or_else(|| {
                AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "masked placeholder '***' has no existing value to preserve",
                )
            })?
            .clone();
    }
    Ok(())
}

/// combo の cooldown 状態。鍵は `{connection}|{model_ref}` で、同じモデルなら combo をまたいで共有する。
pub async fn pool_state(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({"pools":*state.pool_state.read().await}))
}

fn model_ref_of(raw: &str) -> Result<String, AppError> {
    ModelRef::parse(raw).map_err(|_| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "model reference must be <provider>/<model>",
        )
    })?;
    Ok(raw.to_owned())
}

/// モデルごとの上書きの一覧 (キーはモデル参照)。モデルの一覧そのものは `/admin/components/catalog`。
pub async fn models(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({"models": state.config.read().await.models}))
}

/// 1 件の上書き。`model_ref` は URL エンコードされた `<provider>/<model>`。
pub async fn get_model(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(model_ref): Path<String>,
) -> Result<Json<Value>, AppError> {
    let model_ref = model_ref_of(&model_ref)?;
    let config = state.config.read().await;
    let over = config
        .models
        .get(&model_ref)
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "entry not found"))?;
    Ok(Json(json!({"model_ref": model_ref, "override": over})))
}

pub async fn put_model(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(model_ref): Path<String>,
    parts: Parts,
    Json(body): Json<Value>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let model_ref = model_ref_of(&model_ref)?;
    let entry: ModelOverride = serde_json::from_value(body).map_err(|_| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid configuration entry",
        )
    })?;
    let mut guard = state.config.write().await;
    let mut config = guard.clone();
    config.models.insert(model_ref.clone(), entry);
    *guard = state.commit_config(config).await?;
    Ok(Json(json!({"status":"ok","model_ref":model_ref})))
}

pub async fn delete_model(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(model_ref): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let model_ref = model_ref_of(&model_ref)?;
    let mut guard = state.config.write().await;
    let mut config = guard.clone();
    if config.models.remove(&model_ref).is_none() {
        return Err(AppError::new(StatusCode::NOT_FOUND, "entry not found"));
    }
    *guard = state.commit_config(config).await?;
    Ok(Json(json!({"status":"ok"})))
}
pub async fn reload(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let path = state
        .config_path
        .as_ref()
        .ok_or_else(|| AppError::new(StatusCode::CONFLICT, "config path is not configured"))?;
    let mut guard = state.config.write().await;
    let text = tokio::fs::read_to_string(path)
        .await
        .map_err(|_| AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "config read failed"))?;
    *guard = kotoyose_domain::ConfigV2::from_yaml_str(&text)?;
    Ok(Json(json!({"status":"ok"})))
}
#[derive(Deserialize)]
pub struct BrowseQuery {
    path: Option<PathBuf>,
}
pub async fn browse(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<BrowseQuery>,
) -> Result<Json<Value>, AppError> {
    let path = match query.path {
        Some(p) if !p.as_os_str().is_empty() && p != std::path::Path::new("~") => p,
        _ => std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "home unavailable"))?,
    };
    if !path.is_absolute() {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "absolute path required",
        ));
    }
    let path = tokio::fs::canonicalize(path)
        .await
        .map_err(|_| AppError::new(StatusCode::NOT_FOUND, "directory not found"))?;
    let mut roots = environment_roots("KOTOYOSE_BROWSE_ROOTS");
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home));
    }
    for alias in state.config.read().await.aliases.values() {
        roots.extend(alias.cwd.iter().map(PathBuf::from));
        roots.extend(alias.cwd_allowed_roots.iter().map(PathBuf::from));
    }
    let roots = canonical_roots(roots);
    require_contained(&path, &roots, "path outside allowed roots")?;
    let parent = path
        .parent()
        .filter(|p| roots.iter().any(|root| p.starts_with(root)));
    let mut reader = tokio::fs::read_dir(&path)
        .await
        .map_err(|_| AppError::new(StatusCode::FORBIDDEN, "directory unavailable"))?;
    let mut entries = Vec::new();
    while let Some(entry) = reader
        .next_entry()
        .await
        .map_err(|_| AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "directory read failed"))?
    {
        if entries.len() >= 2000 {
            break;
        }
        if let Ok(kind) = entry.file_type().await
            && (kind.is_dir() || kind.is_file())
        {
            entries.push(json!({"name":entry.file_name().to_string_lossy(),"path":entry.path(),"is_dir":kind.is_dir()}));
        }
    }
    entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let directories: Vec<_> = entries.iter().filter(|e| e["is_dir"] == true).collect();
    let files: Vec<_> = entries.iter().filter(|e| e["is_dir"] == false).collect();
    Ok(Json(
        json!({"current":path,"path":path,"parent":parent,"entries":entries,"directories":directories,"files":files}),
    ))
}
#[derive(Deserialize)]
pub struct ImportBody {
    path: PathBuf,
    source_kind: String,
}
pub async fn imports(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(mut body): Json<ImportBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let mut roots = environment_roots("KOTOYOSE_IMPORT_ROOTS");
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        roots.extend([
            home.join(".claude"),
            home.join(".codex"),
            home.join(".local/share/kotoyose"),
        ]);
    }
    body.path = tokio::fs::canonicalize(&body.path)
        .await
        .map_err(|_| AppError::new(StatusCode::NOT_FOUND, "import path not found"))?;
    require_contained(
        &body.path,
        &canonical_roots(roots),
        "import path outside allowed roots",
    )?;
    let turns = tokio::task::spawn_blocking(move || match body.source_kind.as_str() {
        "claude" => kotoyose_storage::importer::parse_claude(&body.path),
        "codex" => kotoyose_storage::importer::parse_codex(&body.path),
        _ => Err(kotoyose_storage::StorageError::Invalid(
            "unsupported source kind",
        )),
    })
    .await
    .map_err(|_| AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "import task failed"))??;
    let count = turns.len();
    for turn in turns {
        let id=state.sessions.record_received(kotoyose_storage::InteractionRecord {
            conversation_key:Some(turn.session_id.clone()), runtime_session_id:Some(turn.session_id), provider:Some(turn.source_kind), model:turn.model,
            source:Some("import".into()), prompt:turn.prompt, received_at:turn.received_at, metadata:json!({"session_title":turn.session_title,"is_subagent":turn.is_subagent}), ..Default::default()
        }).await?;
        state
            .sessions
            .record_completed(
                id,
                &turn.response,
                turn.tokens_in.and_then(|n| i32::try_from(n).ok()),
                turn.tokens_out.and_then(|n| i32::try_from(n).ok()),
            )
            .await?;
    }
    Ok(Json(json!({"status":"ok","imported":count})))
}

pub async fn delete_connection(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let mut guard = state.config.write().await;
    let mut next = guard.clone();
    if next.connections.remove(&name).is_none() {
        return Err(AppError::new(StatusCode::NOT_FOUND, "entry not found"));
    }
    if let Some(metadata) = next
        .settings
        .get_mut("migration_v1_subscription_secrets")
        .and_then(serde_yaml_ng::Value::as_mapping_mut)
    {
        metadata.remove(serde_yaml_ng::Value::String(name));
    }
    *guard = state.commit_config(next).await?;
    state.provider_cache.write().await.clear();
    Ok(Json(json!({"status":"ok"})))
}

fn environment_roots(name: &str) -> Vec<PathBuf> {
    std::env::var_os(name)
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default()
}
fn canonical_roots(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    roots
        .into_iter()
        .filter_map(|p| p.canonicalize().ok())
        .filter(|p| p.is_dir())
        .collect()
}
fn require_contained(
    path: &std::path::Path,
    roots: &[PathBuf],
    message: &str,
) -> Result<(), AppError> {
    if roots.iter().any(|root| path.starts_with(root)) {
        Ok(())
    } else {
        Err(AppError::new(StatusCode::FORBIDDEN, message))
    }
}
