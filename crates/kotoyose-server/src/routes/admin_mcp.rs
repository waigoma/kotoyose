//! MCP の一覧 (伏せ字付き)、接続確認、直接値の Secrets への移行。
use super::chat::require_admin_csrf;
use crate::{auth::RequireAdmin, error::AppError, mcp, state::AppState};
use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, request::Parts},
};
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
    let mut server = state
        .config
        .read()
        .await
        .mcps
        .get(&name)
        .cloned()
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "entry not found"))?;
    let transport = match &server {
        kotoyose_domain::McpServer::Stdio { .. } => "stdio",
        kotoyose_domain::McpServer::Http { .. } => "http",
        kotoyose_domain::McpServer::Sse { .. } => "sse",
    };
    let mut secrets = match mcp::resolve_secrets(&state, &name, &mut server).await {
        Ok(secrets) => secrets,
        Err(error) => {
            return Ok(Json(json!({
                "ok": false, "transport": transport, "tool_count": 0, "tools": [], "error": error.detail,
            })));
        }
    };
    // 直接値も応答・エラー文から伏せる。
    secrets.extend(mcp::values(&server).1.values().cloned());
    Ok(Json(mcp::check(&server, &secrets).await))
}

/// `POST /admin/mcps/{name}/move-secrets` — headers / env の直接値を Secrets に保存し、
/// 設定を `secret:<name>` 参照に置き換える。応答はキー名と Secrets 名だけ。
pub async fn move_secrets(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let store_guard = super::admin_api::secret_guard(&state).await?;
    let store = store_guard.as_ref().expect("configured store");
    let mut guard = state.config.write().await;
    let mut next = guard.clone();
    let server = next
        .mcps
        .get_mut(&name)
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "entry not found"))?;
    let mut moved = Vec::new();
    let mut created = Vec::new();
    let result = async {
        for (key, value) in mcp::values_mut(server).iter_mut() {
            if value.is_empty() || mcp::secret_reference(value).is_some() {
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
                match store.get_async(&candidate).await? {
                    None => {
                        store
                            .set_async(&candidate, value, Some(&format!("MCP {name} {key}")))
                            .await?;
                        created.push(candidate.clone());
                        chosen = Some(candidate);
                        break;
                    }
                    Some(existing) if existing == *value => {
                        chosen = Some(candidate);
                        break;
                    }
                    Some(_) => continue,
                }
            }
            let secret = chosen.ok_or_else(|| {
                AppError::new(StatusCode::CONFLICT, "no free secret name for MCP value")
            })?;
            *value = format!("secret:{secret}");
            moved.push(json!({"key": key, "secret": secret}));
        }
        Ok::<_, AppError>(())
    }
    .await;
    let result = match result {
        Ok(()) if moved.is_empty() => Ok(()),
        Ok(()) => state.write_config(&next).await,
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        // 今回作った Secrets だけを消し、既存の値は残す。
        for secret in &created {
            let _ = store.delete_async(secret).await;
        }
        return Err(error);
    }
    if !moved.is_empty() {
        *guard = next;
        state.provider_cache.write().await.clear();
    }
    Ok(Json(json!({"status": "ok", "moved": moved})))
}
