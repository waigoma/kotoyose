use super::chat::{execute, require_admin_csrf};
use crate::{
    auth::{ApiKeyPrincipal, RequireAdmin},
    error::AppError,
    state::AppState,
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, request::Parts},
    response::Response,
};
use kotoyose_protocol::TurnSelection;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
#[derive(Deserialize)]
pub struct ContinueBody {
    source_conversation_key: String,
    model: String,
    source_provider: Option<String>,
    source_runtime_session_id: Option<String>,
    #[serde(default)]
    message: String,
    cwd: Option<String>,
    reasoning_effort: Option<String>,
    /// Console の選択。管理 API だけが使え、`/v1` では捨てる。
    #[serde(default)]
    selection: Option<TurnSelection>,
}
async fn history(
    state: &AppState,
    body: &ContinueBody,
    owner: Option<&str>,
) -> Result<Handoff, AppError> {
    let mut details = Vec::new();
    if let Some(owner) = owner {
        details.extend(
            state
                .sessions
                .get_session_detail(
                    &body.source_conversation_key,
                    body.source_runtime_session_id.as_deref(),
                    body.source_provider.as_deref(),
                    Some(owner),
                )
                .await?,
        );
    } else {
        details.extend(
            state
                .sessions
                .get_session_detail(
                    &body.source_conversation_key,
                    body.source_runtime_session_id.as_deref(),
                    body.source_provider.as_deref(),
                    None,
                )
                .await?,
        );
        details.extend(
            state
                .sessions
                .get_session_detail(
                    &body.source_conversation_key,
                    body.source_runtime_session_id.as_deref(),
                    body.source_provider.as_deref(),
                    Some(crate::ADMIN_OWNER),
                )
                .await?,
        );
        for key in state.api_keys.list().await? {
            details.extend(
                state
                    .sessions
                    .get_session_detail(
                        &body.source_conversation_key,
                        body.source_runtime_session_id.as_deref(),
                        body.source_provider.as_deref(),
                        Some(&key.name),
                    )
                    .await?,
            );
        }
    }
    if details.is_empty() {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "source session not found",
        ));
    }
    // 転送元の公開区分は保存済みの証拠だけを使い、不明なら転送先を制限する。
    let mut config = state.config.read().await.clone();
    let mut blocked = None;
    config.validate()?;
    // 選択があれば、実際に動かす組み合わせ (一時 alias) を転送先として判定する。
    let target = match &body.selection {
        Some(selection) => {
            super::chat_selection::resolve(
                &mut config,
                &body.model,
                body.reasoning_effort.as_deref(),
                selection,
            )?
            .0
        }
        None => body.model.clone(),
    };
    for detail in &details {
        for row in &detail.interactions {
            if let Err(error) = kotoyose_domain::policy::check_handoff_data_policy(
                &config,
                &target,
                row.metadata["origin_hint"].as_str(),
            ) {
                blocked = Some(error.to_string());
            }
        }
    }
    let mut rows = details
        .into_iter()
        .flat_map(|d| d.interactions)
        .collect::<Vec<_>>();
    rows.sort_by_key(|r| r.received_at);
    let total = rows.len();
    let mut parts = Vec::new();
    let mut bytes = 0;
    for row in rows.into_iter().rev() {
        let text = format!(
            "User: {}\nAssistant: {}",
            row.prompt,
            row.response.unwrap_or_default()
        );
        if bytes + text.len() > 64 * 1024 {
            break;
        }
        bytes += text.len();
        parts.push(text);
    }
    parts.reverse();
    Ok(Handoff {
        included: parts.len(),
        total,
        summary: parts.join("\n\n"),
        blocked,
    })
}
struct Handoff {
    summary: String,
    total: usize,
    included: usize,
    blocked: Option<String>,
}

pub async fn preview(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<ContinueBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let summary = history(&state, &body, None).await?;
    Ok(Json(
        json!({"summary":summary.summary,"handoff_summary":summary.summary,
        "handoff_turns_total":summary.total,"handoff_turns_included":summary.included,
        "handoff_truncated":summary.total != summary.included,"preview_bytes":summary.summary.len(),
        "policy_blocked_reason":summary.blocked,"transfer_policy":{"allowed":summary.blocked.is_none()},"allowed":summary.blocked.is_none()}),
    ))
}

async fn run(
    state: Arc<AppState>,
    body: ContinueBody,
    owner: String,
    policy: Option<kotoyose_domain::ClientPolicy>,
    summary: Handoff,
) -> Result<Response, AppError> {
    if let Some(reason) = summary.blocked {
        return Err(AppError::new(StatusCode::FORBIDDEN, reason));
    }
    let summary = summary.summary;
    let key = uuid::Uuid::new_v4().to_string();
    let mut headers = HeaderMap::new();
    headers.insert("x-conversation-key", key.parse().unwrap());
    let request=serde_json::from_value(json!({"model":body.model,"messages":[{"role":"user","content":format!("Previous conversation:\n{summary}\n\n{}",body.message)}],"stream":false,"cwd":body.cwd,"reasoning_effort":body.reasoning_effort,"selection":body.selection})).map_err(|_|AppError::new(StatusCode::BAD_REQUEST,"invalid continuation"))?;
    let response = execute(
        state,
        policy,
        owner,
        headers,
        request,
        super::chat_headers::Delivery::Attached,
    )
    .await?;
    let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .map_err(|_| AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "response unavailable"))?;
    let completion: Value = serde_json::from_slice(&bytes)
        .map_err(|_| AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "response invalid"))?;
    use axum::response::IntoResponse;
    Ok(Json(json!({"conversation_key":key,"response":completion["choices"][0]["message"]["content"],"model":completion["model"]})).into_response())
}
pub async fn client(
    principal: ApiKeyPrincipal,
    State(state): State<Arc<AppState>>,
    Json(mut body): Json<ContinueBody>,
) -> Result<Response, AppError> {
    // 選択は Console (管理 API) だけが使える。
    body.selection = None;
    let summary = history(&state, &body, Some(&principal.key.name)).await?;
    run(
        state,
        body,
        principal.key.name,
        Some(principal.policy),
        summary,
    )
    .await
}
pub async fn admin(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<ContinueBody>,
) -> Result<Response, AppError> {
    require_admin_csrf(&parts)?;
    let summary = history(&state, &body, None).await?;
    run(state, body, crate::ADMIN_OWNER.into(), None, summary).await
}
