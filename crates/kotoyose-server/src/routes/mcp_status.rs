//! 保存済み MCP の接続状態。設定変更前に開始した確認結果はキャッシュしない。
use crate::{auth::RequireAdmin, error::AppError, mcp, state::AppState};
use axum::{
    Json,
    body::Bytes,
    extract::State,
    http::{StatusCode, request::Parts},
};
use futures_util::{StreamExt, stream};
use kotoyose_domain::McpServer;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default)]
pub(crate) struct StatusCache {
    pub(super) revision: u64,
    checked_at: Option<String>,
    items: BTreeMap<String, Value>,
}

impl StatusCache {
    pub(crate) fn invalidate(&mut self, name: &str) {
        self.revision = self.revision.wrapping_add(1);
        self.items.remove(name);
    }
}

pub(super) async fn cache_result(
    state: &AppState,
    name: &str,
    server: &McpServer,
    revision: u64,
    result: &Value,
) {
    // 設定 → キャッシュの順でロックし、CRUD の失効との競合を防ぐ。
    let config = state.config.read().await;
    let mut cache = state.mcp_status.write().await;
    if cache.revision != revision || config.mcps.get(name) != Some(server) {
        return;
    }
    let checked_at = chrono::Utc::now().to_rfc3339();
    cache.checked_at = Some(checked_at.clone());
    cache.items.insert(name.into(), json!({
        "state": result["category"],
        "tool_count": if result["ok"] == true { result["tool_count"].clone() } else { Value::Null },
        "tools": if result["ok"] == true { result["tool_details"].clone() } else { Value::Null },
        "checked_at": checked_at,
        "error": result.get("error"),
        "transport": mcp::transport(server),
    }));
}

async fn snapshot(state: &AppState) -> Value {
    let config = state.config.read().await;
    let cache = state.mcp_status.read().await;
    let items: BTreeMap<_, _> =
        config
            .mcps
            .iter()
            .map(|(name, server)| {
                (name, cache.items.get(name).cloned().unwrap_or_else(|| json!({
            "state": "unknown", "tool_count": null, "tools": null, "checked_at": null, "error": null,
            "transport": mcp::transport(server),
        })))
            })
            .collect();
    json!({"checked_at": cache.checked_at, "items": items})
}

/// `GET /admin/mcps/status`。外部への接続は行わず、未確認は unknown を返す。
pub async fn overview(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(snapshot(&state).await)
}

#[derive(Default, Deserialize)]
struct RefreshBody {
    names: Option<Vec<String>>,
}

/// `POST /admin/mcps/status/refresh`。本文省略時は全件、サーバ全体で最大 4 件を並列確認する。
/// 未登録名は処理開始前に 404、不正な本文は 422。Admin と CSRF を必須とする。
pub async fn refresh(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    body: Bytes,
) -> Result<Json<Value>, AppError> {
    super::chat::require_admin_csrf(&parts)?;
    let body: RefreshBody = if body.is_empty() {
        RefreshBody::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| {
            AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid status refresh")
        })?
    };
    let config = state.config.read().await;
    let revision = state.mcp_status.read().await.revision;
    let selected = match body.names {
        None => config.mcps.clone(),
        Some(names) => {
            let mut selected = BTreeMap::new();
            for name in names {
                let server = config
                    .mcps
                    .get(&name)
                    .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "entry not found"))?;
                selected.insert(name, server.clone());
            }
            selected
        }
    };
    drop(config);
    let mut results = stream::iter(selected)
        .map(|(name, server)| {
            let state = state.clone();
            async move {
                let _permit = state
                    .mcp_check_slots
                    .acquire()
                    .await
                    .expect("open semaphore");
                let result = super::admin_mcp::check_server(&state, &name, server.clone()).await?;
                cache_result(&state, &name, &server, revision, &result.0).await;
                Ok::<_, AppError>(())
            }
        })
        .buffer_unordered(4);
    while let Some(result) = results.next().await {
        result?;
    }
    Ok(Json(snapshot(&state).await))
}
