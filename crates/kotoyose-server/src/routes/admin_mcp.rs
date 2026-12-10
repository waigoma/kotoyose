//! MCP の一覧 (伏せ字付き)、接続確認、直接値の Secrets への移行。
use super::chat::require_admin_csrf;
use super::tags::warn_tag_failure;
use crate::{auth::RequireAdmin, error::AppError, mcp, state::AppState};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, request::Parts},
};
use kotoyose_domain::{
    ConfigV2, McpServer, TagKind, ToolsetRef, remove_toolset_refs, rewrite_toolset_refs, valid_slug,
};
use kotoyose_sources::model::ItemKind;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// `GET /admin/mcps` — `mcps` は伏せ字付きの定義、`mcp_values` は各値の種別。
pub async fn list(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    let config = state.config.read().await;
    let mut mcps = mcp::masked_mcps(&config.mcps);
    super::admin_providers::mask_inline_secrets(&mut mcps);
    Json(json!({"mcps": mcps, "mcp_values": mcp::value_views(&config.mcps)}))
}

/// `POST /admin/mcps/{name}/check` — `initialize` と `tools/list` で接続を確かめる。
///
/// 確認の失敗は 200 の `{ok:false, error}` で返す。秘密値は応答に含めない。
pub async fn check(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let config = state.config.read().await;
    let server = config
        .mcps
        .get(&name)
        .cloned()
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "entry not found"))?;
    let revision = state.mcp_status.read().await.revision;
    drop(config);
    let result = check_server(&state, &name, server.clone()).await?;
    super::mcp_status::cache_result(&state, &name, &server, revision, &result.0).await;
    Ok(result)
}

#[derive(Deserialize)]
struct DraftBody {
    name: Option<String>,
    server: McpServer,
}

/// `POST /admin/mcps/check` — ドメイン型で検証した未保存の定義を確認する。
/// 伏せ字は同名・同じ section/key の保存値に戻す。設定は保存しない。
pub async fn check_draft(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    body: Bytes,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let mut body: DraftBody = serde_json::from_slice(&body).map_err(|_| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid configuration entry",
        )
    })?;
    let config = state.config.read().await;
    let saved = body.name.as_ref().and_then(|name| config.mcps.get(name));
    super::admin_crud::restore_masked_values(&mut body.server, saved)?;
    let mut validation = ConfigV2::default();
    validation.mcps.insert("draft".into(), body.server.clone());
    validation.validate()?;
    drop(config);
    check_server(&state, body.name.as_deref().unwrap_or("draft"), body.server).await
}

pub(super) async fn check_server(
    state: &AppState,
    name: &str,
    mut server: McpServer,
) -> Result<Json<Value>, AppError> {
    let transport = mcp::transport(&server);
    let mut secrets = match mcp::resolve_secrets_checked(state, name, &mut server).await {
        Ok(secrets) => secrets,
        Err(error) => {
            let (category, detail) = match error {
                mcp::SecretError::Missing(name) | mcp::SecretError::Unconfigured(name) => (
                    mcp::CheckCategory::AuthError,
                    format!("missing secret '{name}'"),
                ),
                mcp::SecretError::Store(_) => (
                    mcp::CheckCategory::Error,
                    "secret store could not be read".into(),
                ),
            };
            return Ok(Json(json!({
                "ok": false, "category": category, "transport": transport, "tool_count": 0, "tools": [], "tool_details": [], "error": detail,
            })));
        }
    };
    // 直接値も応答・エラー文から伏せる。
    secrets.extend(mcp::values(&server).1.values().cloned());
    Ok(Json(mcp::check(&server, &secrets).await))
}

#[derive(Deserialize)]
pub struct RenameBody {
    name: String,
}

/// `POST /admin/mcps/{name}/rename` — alias 参照も含めて 1 回の設定保存で改名する。
/// 未登録は 404、既存の移動先は 409、不正な slug は 422。Secrets の参照名は変えない。
pub async fn rename(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
    Json(body): Json<RenameBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    if !valid_slug(&body.name) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid slug",
        ));
    }
    let mut guard = state.config.write().await;
    let mut next = guard.clone();
    let server = next
        .mcps
        .remove(&name)
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "entry not found"))?;
    if next.mcps.contains_key(&body.name) || name == body.name {
        return Err(AppError::new(StatusCode::CONFLICT, "target already exists"));
    }
    next.mcps.insert(body.name.clone(), server);
    // alias と toolset の参照も同じ書き込みで移す。参照のある項目を改名しても 422 にしない。
    let updated_aliases = rename_mcp_refs(&mut next, &name, &body.name);
    *guard = state.commit_config(next).await?;
    crate::sources::follow_rename(&state, ItemKind::Mcp, &name, &body.name).await;
    state.mcp_status.write().await.invalidate(&name);
    state.mcp_status.write().await.invalidate(&body.name);
    state.provider_cache.write().await.clear();
    warn_tag_failure(
        state
            .tags
            .rename_entity(TagKind::Mcp, &name, &body.name)
            .await,
        "rename",
        TagKind::Mcp,
        &name,
    );
    Ok(Json(
        json!({"status":"ok", "name":body.name, "updated_aliases":updated_aliases}),
    ))
}

/// MCP の改名に伴う参照の書き換え。alias の `mcps` と toolset の `mcps` を同じ設定の中で `from` から `to` へ移し、
/// 参照を直した alias の名前を返す。
fn rename_mcp_refs(config: &mut ConfigV2, from: &str, to: &str) -> Vec<String> {
    let mut updated_aliases = Vec::new();
    for (alias_name, alias) in &mut config.aliases {
        let mut touched = false;
        for reference in alias.mcps.iter_mut().filter(|reference| *reference == from) {
            *reference = to.to_owned();
            touched = true;
        }
        if touched {
            updated_aliases.push(alias_name.clone());
        }
    }
    rewrite_toolset_refs(config, ToolsetRef::Mcp, from, to);
    updated_aliases
}

/// MCP の削除に合わせて、alias と toolset の `mcps` から `name` を外す。
/// 参照が残ると設定の検証で弾かれ、参照されている MCP を削除できなくなる。
pub(super) fn detach_mcp_refs(config: &mut ConfigV2, name: &str) {
    for alias in config.aliases.values_mut() {
        alias.mcps.retain(|reference| reference != name);
    }
    remove_toolset_refs(config, ToolsetRef::Mcp, name);
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Section {
    Headers,
    Env,
}

impl Section {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Headers => "headers",
            Self::Env => "env",
        }
    }
}

#[derive(Deserialize)]
struct SelectedKey {
    section: Section,
    key: String,
}

#[derive(Default, Deserialize)]
struct MoveBody {
    keys: Option<Vec<SelectedKey>>,
}

/// `POST /admin/mcps/{name}/move-secrets` — headers / env の直接値を Secrets に保存し、
/// 設定を `secret:<name>` 参照に置き換える。`keys` 指定時は選択値だけを移す。
/// 応答は section・キー名・Secrets 名のみで、値は含めない。
pub async fn move_secrets(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
    body: Bytes,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let body: MoveBody = if body.is_empty() {
        MoveBody::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid key selection"))?
    };
    let store_guard = super::admin_api::secret_guard(&state).await?;
    let store = store_guard.as_ref().expect("configured store");
    let mut guard = state.config.write().await;
    let mut next = guard.clone();
    let server = next
        .mcps
        .get_mut(&name)
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "entry not found"))?;
    let section = mcp::values(server).0;
    if let Some(keys) = &body.keys {
        for selected in keys {
            if selected.section.as_str() != section
                || !mcp::values(server)
                    .1
                    .get(&selected.key)
                    .is_some_and(|value| mcp::secret_reference(section, value).is_none())
            {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "key is missing or already a secret reference",
                ));
            }
        }
    }
    let mut moved = Vec::new();
    let mut created = Vec::new();
    let result = async {
        for (key, value) in mcp::values_mut(server).iter_mut() {
            if body
                .keys
                .as_ref()
                .is_some_and(|keys| !keys.iter().any(|selected| selected.key == *key))
                || (body.keys.is_none() && value.is_empty())
                || mcp::secret_reference(section, value).is_some()
            {
                continue;
            }
            let base = mcp::secret_name_base(&name, key);
            let mut chosen = None;
            for attempt in 1..100 {
                let candidate = if attempt == 1 {
                    base.clone()
                } else {
                    format!("{base}-{attempt}")
                };
                if let Some(metadata) = store
                    .create_async(&candidate, value, Some(&format!("MCP {name} {key}")))
                    .await?
                {
                    created.push(metadata);
                    chosen = Some(candidate);
                    break;
                }
                if store.get_async(&candidate).await?.as_deref() == Some(value.as_str()) {
                    chosen = Some(candidate);
                    break;
                }
            }
            let secret = chosen.ok_or_else(|| {
                AppError::new(StatusCode::CONFLICT, "no free secret name for MCP value")
            })?;
            *value = format!("secret:{secret}");
            moved.push(json!({"section": section, "key": key, "secret": secret}));
        }
        Ok::<_, AppError>(())
    }
    .await;
    let result = match result {
        Ok(()) if moved.is_empty() => Ok(()),
        Ok(()) => state.commit_config(next).await.map(|saved| *guard = saved),
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        // 今回作った Secrets だけを消し、既存の値は残す。
        for secret in &created {
            let _ = store.delete_created_async(secret).await;
        }
        return Err(error);
    }
    if !moved.is_empty() {
        state.mcp_status.write().await.invalidate(&name);
        state.provider_cache.write().await.clear();
    }
    Ok(Json(json!({"status": "ok", "moved": moved})))
}
