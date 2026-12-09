pub(crate) use super::chat_prepare::{expand_host_alias_paths, policy_for_place};
use super::{
    chat_candidates::candidates, chat_context::ExecutionContext, chat_headers::Delivery,
    chat_turn::TurnOrigin,
};
use crate::{
    auth::{ApiKeyPrincipal, RequireAdmin},
    error::AppError,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, request::Parts},
    response::Response,
};
use kotoyose_domain::{ApprovalDecision, ClientPolicy, approval::ToolClass};
use kotoyose_protocol::ChatCompletionRequest;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) fn require_admin_csrf(parts: &Parts) -> Result<(), AppError> {
    crate::auth::enforce_csrf(parts)
        .map_err(|_| AppError::new(StatusCode::FORBIDDEN, "CSRF verification failed"))
}
pub async fn client(
    principal: ApiKeyPrincipal,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(mut body): Json<ChatCompletionRequest>,
) -> Result<Response, AppError> {
    // 組み合わせと承認の上書きは Console (管理 API) だけが使える。
    body.selection = None;
    body.handoff = None;
    body.rewind = None;
    execute(
        state,
        Some(principal.policy),
        principal.key.name,
        headers,
        body,
        Delivery::Attached,
    )
    .await
}
pub async fn admin(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<ChatCompletionRequest>,
) -> Result<Response, AppError> {
    require_admin_csrf(&parts)?;
    let delivery = Delivery::from_headers(&parts.headers);
    let run = execute(
        state,
        None,
        crate::ADMIN_OWNER.into(),
        parts.headers,
        body,
        delivery,
    );
    match delivery {
        Delivery::Attached => run.await,
        // ドライバーの起動中に HTTP が切れても、会話の登録まで続ける。
        Delivery::Detached => tokio::spawn(run).await.map_err(|error| {
            tracing::error!(%error, "detached turn setup failed");
            AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "turn setup failed")
        })?,
    }
}
pub(super) async fn execute(
    state: Arc<AppState>,
    policy: Option<ClientPolicy>,
    owner: String,
    headers: HeaderMap,
    body: ChatCompletionRequest,
    delivery: Delivery,
) -> Result<Response, AppError> {
    let work = state
        .work
        .enter()
        .map_err(crate::work_gauge::Draining::http)?;
    let execution = prepare(
        state,
        policy,
        owner,
        headers,
        body,
        delivery,
        TurnOrigin::Direct,
    )
    .await?;
    super::chat_execution::run(execution, work).await
}

/// 入力の検査、設定の確定、候補と会話キーの決定まで行う。HTTP 経路と `start_turn` が共有する。
pub(super) async fn prepare(
    state: Arc<AppState>,
    policy: Option<ClientPolicy>,
    owner: String,
    headers: HeaderMap,
    mut body: ChatCompletionRequest,
    delivery: Delivery,
    origin: TurnOrigin,
) -> Result<ExecutionContext, AppError> {
    let received_at = chrono::Utc::now();
    // 現行 TurnRequest に token 上限を渡す契約がないため、指定を黙って無視しない。
    if body.max_tokens.is_some() {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "max_tokens is not supported by the current runtime contract",
        ));
    }
    // Wake は会話を予約してから通知だけで本文を組み立てられる。
    if body.messages.is_empty() && !matches!(origin, TurnOrigin::Wake { .. }) {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "messages cannot be empty",
        ));
    }
    let mut config = state.config.read().await.clone();
    super::chat_prepare::apply_delegated_place(&mut config, &origin, &body);
    // 管理 API の組み合わせは、保存されない一時 alias として複製した設定にだけ加える。
    let composition = match policy {
        None => super::chat_selection::apply(&mut config, &mut body)?,
        Some(_) => super::chat_selection::Composition::Named,
    };
    // combo を指す alias は、候補ごとの一時 alias に展開する。候補の effort は combo が決める。
    // client は展開の前に認可し、許可のない combo の 503 の理由を見せない。
    if let Some(policy) = &policy
        && super::chat_combo::is_combo_alias(&config, &body.model)
    {
        kotoyose_domain::authorize_alias(policy, &body.model, &config).map_err(AppError::from)?;
    }
    let combo = match super::chat_combo::expand(&mut config, &body.model) {
        // client には候補の理由を返さない。
        Err(error) if policy.is_some() && error.status == StatusCode::SERVICE_UNAVAILABLE => {
            return Err(super::chat_combo::generic_no_members());
        }
        other => other?,
    };
    expand_host_alias_paths(&mut config);
    let names = match &combo {
        Some(run) => {
            body.reasoning_effort = None;
            run.names.clone()
        }
        None => candidates(&config, &body.model)?,
    };
    // 保存済みのセッション許可は管理 API の turn だけが受け取る。
    let requested_approval = body
        .selection
        .as_ref()
        .and_then(|selection| selection.approval);
    // 会話キーは turn ごとに 1 度だけ決める。pool は cooldown で候補が変わっても設定上の先頭候補で決まる。
    let configured_conversation = super::chat_context::configured_conversation(
        &headers,
        &config,
        names.first().map(String::as_str),
    );
    let session_grants = match (&policy, &configured_conversation) {
        (None, Some(conversation)) => {
            super::chat_context::load_session_grants(&state, conversation, requested_approval)
                .await?
        }
        _ => Default::default(),
    };
    let grants = super::chat_delegation::TurnGrants::new(state.delegation.clone());
    Ok(ExecutionContext {
        default_timeout_seconds: None,
        received_at,
        state,
        policy,
        owner,
        headers,
        body,
        delivery,
        config,
        names,
        combo,
        composition,
        configured_conversation,
        session_grants,
        origin,
        grants,
        handoff_attempt: Default::default(),
    })
}
#[derive(Deserialize)]
pub struct DecisionBody {
    decision: ApprovalDecision,
}
pub async fn client_approval(
    principal: ApiKeyPrincipal,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, AppError> {
    // セッション許可は Console (admin) 専用。API 経路の承認は 1 回限りに保つ。
    if body.decision == ApprovalDecision::AllowForSession {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "allow_for_session is not available for API keys",
        ));
    }
    decide(&state, &principal.key.name, &id, body.decision)
}
pub async fn admin_approval(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    parts: Parts,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    // 旧 alias の turn はセッション許可の対象外。分類単位の許可を持たない。
    if body.decision == ApprovalDecision::AllowForSession
        && !state.approvals.allows_session_grant(&id)
    {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "allow_for_session is not available for this alias",
        ));
    }
    let owner = state
        .approval_owners
        .lock()
        .expect("approval owners")
        .get(&id)
        .cloned()
        .unwrap_or_else(|| crate::ADMIN_OWNER.into());
    if body.decision == ApprovalDecision::AllowForSession {
        remember_session_grant(&state, &owner, &id).await?;
    }
    decide(&state, &owner, &id, body.decision)
}
/// 許可する分類を、要求を持つ実行中ターンの会話へ保存する。保存先は要求 ID から引いた会話だけで、
/// 実行中のターンが見つからない要求 (接続連動の実行など) はそのターンの間だけの許可になる。
async fn remember_session_grant(state: &AppState, owner: &str, id: &str) -> Result<(), AppError> {
    let Some(turn) = state.turns.awaiting_approval(owner, id) else {
        return Ok(());
    };
    let class = ToolClass::of_kind(&turn.tool_kind);
    state
        .sessions
        .add_approval_grant(&turn.conversation_key, class.name())
        .await?;
    Ok(())
}
fn decide(
    state: &AppState,
    owner: &str,
    id: &str,
    decision: ApprovalDecision,
) -> Result<Json<Value>, AppError> {
    if state.approvals.decide(owner, id, decision) {
        state
            .approval_owners
            .lock()
            .expect("approval owners")
            .remove(id);
        Ok(Json(json!({"status":"resolved"})))
    } else {
        Err(AppError::new(StatusCode::NOT_FOUND, "approval not found"))
    }
}
