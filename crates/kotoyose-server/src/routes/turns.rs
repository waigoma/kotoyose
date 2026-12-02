//! Console のターン管理と再購読を HTTP に公開する。
use super::chat_response::{TEXT_BLOCK_START_FRAME, assistant_role, standard_event};
use super::transcript::RecordedRoute;
use crate::{
    auth::RequireAdmin,
    error::AppError,
    state::AppState,
    turns::{ContextBreakdown, ConversationLease, FIRST_EVENT_SEQ, LiveTurn, TurnMeta},
};
use axum::{
    Json,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, request::Parts},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, pin_mut};
use kotoyose_domain::TurnEvent;
use kotoyose_protocol::{sse_data_line, turn_event_to_sse};
use kotoyose_runtime::TurnStream;
use kotoyose_storage::InteractionRecord;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    panic::AssertUnwindSafe,
    sync::{Arc, OnceLock},
};
use tokio::sync::watch;

pub(super) const ADMIN_OWNER: &str = "admin";
const INITIAL_CURSOR: i64 = -1;
const STARTED_SEQ: i64 = 0;
const ROLE_SEQ: i64 = FIRST_EVENT_SEQ - 1;
const DONE_FRAME: &str = "data: [DONE]\n\n";
const ASCII_BYTES_PER_TOKEN: usize = 4;

#[derive(Clone, Copy)]
pub(super) enum Delivery {
    Attached,
    Detached,
}

impl Delivery {
    pub(super) fn from_headers(headers: &HeaderMap) -> Self {
        // 明示的な "1" だけを受理し、信頼できないヘッダーは既存の接続連動動作に倒す。
        match headers.get("x-kotoyose-detach") {
            Some(value) if value == "1" => Self::Detached,
            _ => Self::Attached,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EventFrames {
    Standard,
    Extended,
}

impl EventFrames {
    pub(super) fn from_headers(headers: &HeaderMap) -> Self {
        if flag(headers, "x-kotoyose-events") || flag(headers, "x-kotoyose-approvals") {
            Self::Extended
        } else {
            Self::Standard
        }
    }
}

pub(super) fn flag(headers: &HeaderMap, name: &str) -> bool {
    headers
        .get(name)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}
pub(super) fn context_breakdown<'a>(
    system: &[String],
    skills: &[String],
    sandbox: Option<&str>,
    mcp_servers: impl Iterator<Item = &'a String>,
) -> ContextBreakdown {
    ContextBreakdown {
        system_prompt_tokens: estimate_tokens(&system.join("\n\n")),
        skills_tokens: estimate_tokens(&skills.join("\n\n")),
        sandbox_tokens: sandbox.map_or(0, estimate_tokens),
        mcp_servers: mcp_servers.cloned().collect(),
    }
}

fn estimate_tokens(text: &str) -> usize {
    let (ascii, non_ascii) = text.chars().fold((0usize, 0), |(ascii, non_ascii), ch| {
        if ch.is_ascii() {
            (ascii + 1, non_ascii)
        } else {
            (ascii, non_ascii + 1)
        }
    });
    ascii.div_ceil(ASCII_BYTES_PER_TOKEN) + non_ascii
}

pub(super) fn busy() -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({"error":{"code":"turn_in_progress","message":"A turn is already running in this conversation."}})),
    ).into_response()
}

pub(super) async fn save_console_settings(
    state: &AppState,
    policy: Option<&kotoyose_domain::ClientPolicy>,
    record: &InteractionRecord,
    body: &kotoyose_protocol::ChatCompletionRequest,
) -> Result<(), AppError> {
    if policy.is_none()
        && let Some(key) = &record.conversation_key
    {
        state
            .sessions
            .set_session_settings(
                key,
                &kotoyose_storage::SessionSettings {
                    cwd: body.cwd.clone(),
                    reasoning_effort: body.reasoning_effort.clone(),
                },
            )
            .await?;
    }
    Ok(())
}

pub(super) struct Admission {
    pub record: InteractionRecord,
    pub context: Option<ContextBreakdown>,
    pub lease: ConversationLease,
    pub session_event: &'static str,
    pub resolved_alias: Option<String>,
}

pub(super) struct Selected {
    pub record: InteractionRecord,
    pub cache_key: String,
    pub session_event: &'static str,
    pub stream: TurnStream,
}

pub(super) async fn launch<F: Future<Output = Result<Selected, TurnEvent>> + Send>(
    state: Arc<AppState>,
    admission: Admission,
    execute: impl FnOnce(i64, watch::Receiver<bool>) -> F + Send + 'static,
    events: EventFrames,
) -> Result<Response, AppError> {
    let Admission {
        mut record,
        context,
        lease,
        session_event,
        resolved_alias,
    } = admission;
    let resolved_header = resolved_alias
        .as_deref()
        .map(|alias| alias.parse())
        .transpose()
        .map_err(|_| AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid model name"))?;
    // 最初のフレームで実際の interactions.id を返すため、デタッチ時だけ先に行を確保する。
    record.id = state.sessions.record_received(record.clone()).await?;
    let meta = TurnMeta {
        interaction_id: record.id,
        owner: record.api_key_name.clone().expect("detached turn owner"),
        conversation_key: record
            .conversation_key
            .clone()
            .expect("detached conversation key"),
        model: record.model.clone(),
        request_id: record.request_id.clone(),
        context_breakdown: context,
        requested_pool: resolved_alias.is_none().then(|| record.model.clone()),
    };
    let registry = state.turns.clone();
    let turn = registry.start_reserved(meta, lease, move |cancel, live| {
        let interaction_id = record.id;
        let resolved = Arc::new(OnceLock::new());
        let selected_route = resolved.clone();
        let mut cancel = cancel;
        let guard_cancel = cancel.clone();
        let stream = async_stream::stream! {
            // 選択後のキャンセルはガードが保留テキストを流してから通知する。
            let started = tokio::select! {
                biased;
                _ = cancel.changed() => None,
                started = execute(interaction_id, guard_cancel) => Some(started),
            };
            match started {
                None => yield crate::turns::cancelled_event(),
                Some(Ok(selected)) => {
                    let Selected {record, cache_key, mut stream, ..} = selected;
                    live.set_resolved_model(record.model.clone());
                    let _ = selected_route.set(RecordedRoute {cache_key, provider: record.provider, model: record.model});
                    while let Some(event) = stream.next().await {
                        yield event;
                    }
                }
                Some(Err(event)) => yield event,
            }
        };
        let stream: TurnStream = Box::pin(stream);
        let stream: TurnStream = Box::pin(async_stream::stream! {
            let mut stream = AssertUnwindSafe(stream).catch_unwind();
            while let Some(event) = stream.next().await {
                match event {
                    Ok(event) => yield event,
                    Err(_) => {
                        tracing::error!(interaction_id, "detached turn execution panicked");
                        yield crate::turns::internal_error();
                        return;
                    }
                }
            }
        });
        super::transcript::record_stream(state, stream, record, String::new(), Some(resolved))
    });
    let id = turn.turn_id.parse().expect("UUID header");
    let mut response = subscription(turn, INITIAL_CURSOR, events);
    response.headers_mut().insert("x-kotoyose-turn-id", id);
    response
        .headers_mut()
        .insert("x-session-event", session_event.parse().unwrap());
    if let Some(resolved) = resolved_header {
        response.headers_mut().insert("x-resolved-model", resolved);
    }
    Ok(response)
}

pub(super) fn preflight_error(error: AppError) -> TurnEvent {
    const ERROR_CODES: &[(StatusCode, &str)] = &[
        (StatusCode::BAD_REQUEST, "bad_request"),
        (StatusCode::FORBIDDEN, "forbidden"),
        (StatusCode::NOT_FOUND, "not_found"),
        (StatusCode::CONFLICT, "conflict"),
        (StatusCode::UNPROCESSABLE_ENTITY, "unprocessable_entity"),
        (StatusCode::BAD_GATEWAY, "bad_gateway"),
        (StatusCode::SERVICE_UNAVAILABLE, "service_unavailable"),
        (StatusCode::GATEWAY_TIMEOUT, "timeout"),
    ];
    let code = ERROR_CODES
        .iter()
        .find(|(status, _)| *status == error.status)
        .map_or("internal", |(_, code)| *code);
    TurnEvent::Error {
        code: code.into(),
        message: error.detail,
        retryable: false,
    }
}

pub(crate) async fn list(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({"turns": state.turns.list(ADMIN_OWNER)}))
}

#[derive(Deserialize)]
pub(crate) struct Resume {
    after_seq: Option<i64>,
}

pub(crate) async fn events(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(resume): Query<Resume>,
) -> Result<Response, AppError> {
    let turn = state.turns.get(ADMIN_OWNER, &id).ok_or_else(not_found)?;
    Ok(subscription(
        turn,
        resume.after_seq.unwrap_or(INITIAL_CURSOR),
        EventFrames::Extended,
    ))
}

pub(crate) async fn cancel(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    parts: Parts,
) -> Result<impl IntoResponse, AppError> {
    super::chat::require_admin_csrf(&parts)?;
    state.turns.get(ADMIN_OWNER, &id).ok_or_else(not_found)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"cancelled": state.turns.cancel(&id)})),
    ))
}

fn not_found() -> AppError {
    AppError::new(StatusCode::NOT_FOUND, "turn not found")
}

fn frame(seq: i64, event: &str, data: &str) -> Result<bytes::Bytes, Infallible> {
    Ok(bytes::Bytes::from(format!("id: {seq}\n{event}{data}")))
}

fn subscription(turn: Arc<LiveTurn>, after: i64, events: EventFrames) -> Response {
    let stream = async_stream::stream! {
        let meta = &turn.meta;
        let chunk_id = format!("chatcmpl-{}", meta.request_id);
        let created = turn.started_at.timestamp() as u64;
        let model = &meta.model;
        // 終端 chunk を受信した直後の再接続でも [DONE] を取得できるよう、1 件手前から読む。
        let source = turn.subscribe(after.saturating_sub(1));
        pin_mut!(source);
        if events == EventFrames::Extended && after < STARTED_SEQ {
            let mut started = json!({
                "object":"kotoyose.event", "kind":"turn_started", "turn_id":turn.turn_id,
                "interaction_id":meta.interaction_id, "conversation_key":meta.conversation_key
            });
            if let Some(pool) = &meta.requested_pool {
                started["requested"] = json!(pool);
            }
            if let Some(context) = &meta.context_breakdown {
                started["context_breakdown"] = json!(context);
            }
            yield frame(STARTED_SEQ, "event: kotoyose\n", &sse_data_line(&started));
        }
        if after < ROLE_SEQ {
            yield frame(ROLE_SEQ, "", &assistant_role(json!({
                "id":chunk_id,"object":"chat.completion.chunk","created":created,"model":model
            })));
        }
        let mut previous = after.saturating_sub(1).max(ROLE_SEQ);
        let mut last_sent = after.max(ROLE_SEQ);
        while let Some((seq, event)) = source.next().await {
            if let TurnEvent::Error { code, message, .. } = &event
                && code == "lagged" && seq <= previous
            {
                yield frame(last_sent, "event: kotoyose\n", &sse_data_line(&json!({
                    "object":"kotoyose.event", "kind":"lagged", "message":message
                })));
                break;
            }
            previous = seq;
            let terminal = matches!(event, TurnEvent::Done { .. } | TurnEvent::Error { .. });
            let standard = standard_event(&event);
            if seq > after && (standard || events == EventFrames::Extended)
                && let Some(data) = turn_event_to_sse(&chunk_id, created, turn.model(), &event)
            {
                let tag = if standard { "" } else { "event: kotoyose\n" };
                last_sent = seq;
                let data = data.strip_suffix(DONE_FRAME).unwrap_or(&data);
                let content = frame(seq, tag, data);
                if events == EventFrames::Extended && turn.starts_text_block(seq) {
                    // 補助フレームに ID を付けず、直後の content だけが再開カーソルを進める。
                    yield content.map(|content| {
                        let mut combined = bytes::BytesMut::with_capacity(TEXT_BLOCK_START_FRAME.len() + content.len());
                        combined.extend_from_slice(TEXT_BLOCK_START_FRAME.as_bytes());
                        combined.extend_from_slice(&content);
                        combined.freeze()
                    });
                } else {
                    yield content;
                }
            }
            if terminal && seq + 1 > after {
                yield frame(seq + 1, "", DONE_FRAME);
            }
        }
    };
    (
        [
            ("content-type", "text/event-stream"),
            ("cache-control", "no-cache"),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_error_keeps_http_error_classification() {
        for (status, expected) in [
            (StatusCode::BAD_REQUEST, "bad_request"),
            (StatusCode::NOT_FOUND, "not_found"),
            (StatusCode::CONFLICT, "conflict"),
            (StatusCode::GATEWAY_TIMEOUT, "timeout"),
            (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        ] {
            assert!(matches!(
                preflight_error(AppError::new(status, "test detail")),
                TurnEvent::Error {code, message, retryable: false}
                    if code == expected && message == "test detail"
            ));
        }
    }

    #[test]
    fn estimate_rounds_ascii_bytes_and_counts_multibyte_characters_once() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("a日bc語d🙂e"), 5);
    }

    #[test]
    fn detach_requires_exact_opt_in() {
        let mut headers = HeaderMap::new();
        assert!(matches!(
            Delivery::from_headers(&headers),
            Delivery::Attached
        ));
        headers.insert("x-kotoyose-detach", "true".parse().unwrap());
        assert!(matches!(
            Delivery::from_headers(&headers),
            Delivery::Attached
        ));
        headers.insert("x-kotoyose-detach", "1".parse().unwrap());
        assert!(matches!(
            Delivery::from_headers(&headers),
            Delivery::Detached
        ));
    }
}
