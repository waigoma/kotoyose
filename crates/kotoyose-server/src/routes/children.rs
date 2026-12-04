use super::chat::require_admin_csrf;
use crate::{auth::RequireAdmin, child_registry::PurgeOutcome, error::AppError, state::AppState};
use axum::{
    Json,
    extract::{
        Path, Query, State,
        ws::{Message, WebSocketUpgrade},
    },
    http::{StatusCode, request::Parts},
    response::Response,
};
use futures_util::{SinkExt, StreamExt};
use kotoyose_protocol::{decode_frame, encode_frame};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
#[derive(Deserialize)]
pub struct Enrollment {
    name: String,
    address: Option<String>,
}
pub async fn list(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    let online = state.child_hub.names();
    let mut children = state
        .child_registry
        .read()
        .expect("child registry slot")
        .as_ref()
        .map(|registry| registry.children())
        .unwrap_or_default();
    for name in &online {
        if !children.iter().any(|child| child["name"] == *name) {
            children.push(json!({"name":name}));
        }
    }
    for child in &mut children {
        let connected = child["revoked"] != true
            && child["name"]
                .as_str()
                .is_some_and(|name| online.iter().any(|n| n == name));
        let status = if child["revoked"] == true {
            "revoked"
        } else if connected {
            "online"
        } else if child["last_heartbeat"].is_null() {
            "waiting"
        } else {
            "disconnected"
        };
        child["connected"] = json!(connected);
        child["state"] = json!(status);
        child["status"] = json!(status);
        child["child_state"] = json!(status);
        if connected
            && let Some(info) = child["name"]
                .as_str()
                .and_then(|name| state.child_hub.child_info(name))
        {
            child["info"] = json!({"platform": info.platform, "features": info.features, "providers": info.providers, "workspace_roots": info.workspace_roots});
        }
        child.as_object_mut().expect("child").remove("cert_pem");
    }
    Json(json!({"children":children}))
}
pub async fn enroll(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<Enrollment>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    if !crate::child_registry::valid_name(&body.name) {
        return Err(AppError::new(StatusCode::BAD_REQUEST, "invalid child name"));
    }
    if let Some(registry) = state
        .child_registry
        .read()
        .expect("child registry slot")
        .as_ref()
    {
        let port = std::env::var("KOTOYOSE_CHILD_PORT").unwrap_or_else(|_| "8443".into());
        let address = body
            .address
            .or_else(|| std::env::var("KOTOYOSE_CHILD_ADDRESS").ok())
            .unwrap_or_else(|| {
                let host = parts
                    .headers
                    .get(axum::http::header::HOST)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<axum::http::uri::Authority>().ok())
                    .map(|authority| authority.host().to_owned())
                    .unwrap_or_else(|| "localhost".into());
                format!("{host}:{port}")
            });
        let (code, expires_at) = registry
            .issue(&address, Some(&body.name), Duration::from_secs(300))
            .map_err(|_| {
                AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "enrollment issue failed")
            })?;
        return Ok(Json(
            json!({"code":code,"enrollment_code":code,"expires_in":300,"expires_at":expires_at,"address":address,"fingerprint":registry.host_fingerprint}),
        ));
    }
    let code = state
        .child_hub
        .issue_enrollment(body.name, Duration::from_secs(300));
    Ok(Json(
        json!({"code":code,"enrollment_code":code,"expires_in":300}),
    ))
}
/// `purge=1`、`purge=true`、`purge=yes` で失効済みの登録を削除する。
#[derive(Deserialize, Default)]
pub struct DeleteQuery {
    purge: Option<String>,
}

pub async fn delete(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Query(query): Query<DeleteQuery>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let status = {
        let registry = state.child_registry.read().expect("child registry slot");
        if matches!(query.purge.as_deref(), Some("1" | "true" | "yes")) {
            let outcome = registry
                .as_ref()
                .map_or(Ok(PurgeOutcome::NotFound), |registry| {
                    registry.purge_revoked(&name)
                })
                .map_err(|_| {
                    AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "child deletion failed")
                })?;
            match outcome {
                PurgeOutcome::Deleted => "deleted",
                PurgeOutcome::NotRevoked => {
                    return Err(AppError::new(
                        StatusCode::CONFLICT,
                        "revoke child before deleting",
                    ));
                }
                PurgeOutcome::NotFound => {
                    return Err(AppError::new(StatusCode::NOT_FOUND, "child not found"));
                }
            }
        } else {
            if let Some(registry) = registry.as_ref() {
                registry.revoke(&name).map_err(|_| {
                    AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "child revocation failed")
                })?;
            }
            "ok"
        }
    };
    state.child_hub.remove(&name);
    Ok(Json(json!({"status":status})))
}
pub async fn command(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
    Json(body): Json<Value>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    if parts.uri.path().ends_with("/push-declarations") {
        let rows = state.declarations.read().await.clone();
        state
            .child_hub
            .send_provider_catalog(&name, "provider_catalog", &rows)
            .await
            .map_err(|_| AppError::new(StatusCode::SERVICE_UNAVAILABLE, "child unavailable"))?;
        return Ok(Json(json!({"status":"sent"})));
    }
    let kind = match parts.uri.path().rsplit('/').next() {
        Some("status") => "status",
        Some("collect") => "session_collect",
        _ => "provider_declarations",
    };
    if kind == "session_collect" {
        let (terminal, response) = state
            .child_hub
            .request_control_typed(
                &name,
                kind,
                body,
                Duration::from_secs(120),
                Some("session_collect_cancel"),
            )
            .await
            .map_err(|_| {
                AppError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "child collection unavailable",
                )
            })?;
        if terminal.ends_with("error") {
            return Err(AppError::new(
                StatusCode::BAD_GATEWAY,
                "child collection failed",
            ));
        }
        let imported = ingest_batches(&state, &name, &response).await?;
        let batches = response["batches"].as_array().map_or(0, Vec::len);
        let result = response.get("result").unwrap_or(&response);
        return Ok(Json(
            json!({"status":"ok","imported":imported,"batches":batches,"result":result}),
        ));
    }
    let response = state
        .child_hub
        .request_control(&name, kind, body)
        .await
        .map_err(|_| AppError::new(StatusCode::SERVICE_UNAVAILABLE, "child unavailable"))?;
    Ok(Json(response))
}
#[derive(Deserialize)]
pub struct WsQuery {
    code: String,
}
pub async fn websocket(
    State(state): State<Arc<AppState>>,
    Query(query): Query<WsQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, AppError> {
    let name = state
        .child_hub
        .verify_enrollment(&query.code)
        .ok_or_else(|| AppError::new(StatusCode::UNAUTHORIZED, "invalid or expired enrollment"))?;
    Ok(ws.on_upgrade(move |socket| async move {
        let (mut sink,mut source)=socket.split();
        let (tx,mut rx)=tokio::sync::mpsc::channel(64);
        let id=state.child_hub.register_child(&name,tx);
        loop { tokio::select! {
            frame=rx.recv() => { let Some(frame)=frame else {break}; let Ok(bytes)=encode_frame(frame.stream,&frame.kind,&frame.payload) else {break}; if sink.send(Message::Binary(bytes)).await.is_err(){break;} }
            message=source.next() => { match message {
                Some(Ok(Message::Binary(bytes))) => { let Ok(frame)=decode_frame(&bytes) else {break}; if !state.child_hub.is_current(&name,&id) { break; }
                    if state.child_hub.handle_incoming_frame(&name,frame).await.is_err(){break;} }
                Some(Ok(Message::Ping(bytes))) => { if sink.send(Message::Pong(bytes)).await.is_err(){break;} }
                Some(Ok(Message::Pong(_))) => {},
                _ => break,
            } }
        } }
        state.child_hub.disconnect(&name,&id);
    }))
}

async fn ingest_batches(
    state: &AppState,
    child: &str,
    response: &Value,
) -> Result<usize, AppError> {
    let mut imported = 0;
    for batch in response["batches"].as_array().into_iter().flatten() {
        for item in batch
            .get("turns")
            .or_else(|| batch.get("sessions"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let turn: kotoyose_storage::ImportedTurn = serde_json::from_value(item.clone())
                .map_err(|_| AppError::new(StatusCode::BAD_GATEWAY, "invalid collected turn"))?;
            let key = format!("child:{child}:{}:{}", turn.source_kind, turn.session_id);
            let prompt = kotoyose_runtime::redact::redact(&turn.prompt, &[]);
            if state
                .sessions
                .exists_duplicate(&key, turn.received_at, &prompt)
                .await?
            {
                continue;
            }
            let id = state.sessions.record_received(kotoyose_storage::InteractionRecord {
                conversation_key: Some(key), runtime_session_id: Some(turn.session_id),
                provider: Some(turn.source_kind), model: turn.model, source: Some(format!("child:{child}")),
                prompt, received_at: turn.received_at,
                metadata: json!({"session_title":turn.session_title,"is_subagent":turn.is_subagent,"completed_at":turn.completed_at}),
                ..Default::default()
            }).await?;
            state
                .sessions
                .record_completed(
                    id,
                    &kotoyose_runtime::redact::redact(&turn.response, &[]),
                    turn.tokens_in.and_then(|n| n.try_into().ok()),
                    turn.tokens_out.and_then(|n| n.try_into().ok()),
                )
                .await?;
            imported += 1;
        }
    }
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn collected_turns_are_completed_and_duplicates_are_skipped() {
        let state = AppState::new(
            kotoyose_domain::ConfigV2::default(),
            None,
            kotoyose_storage::StoragePool::memory(),
            crate::AdminAuthConfig::new("admin", None),
            None,
        );
        let turn = json!({"source_kind":"claude","session_id":"native","turn_index":0,"prompt":"hello","response":"sk-ant-secret","model":"claude","session_title":"title","received_at":"2026-01-01T00:00:00Z","completed_at":"2026-01-01T00:00:01Z","tokens_in":3,"tokens_out":5,"is_subagent":false});
        let response =
            json!({"batches":[{"turns":[turn.clone(),turn.clone()]},{"sessions":[turn]}]});
        assert_eq!(ingest_batches(&state, "child", &response).await.unwrap(), 1);
        assert_eq!(ingest_batches(&state, "child", &response).await.unwrap(), 0);
        let detail = state
            .sessions
            .get_session_detail("child:child:claude:native", None, None, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.interactions[0].status, "completed");
        assert_eq!(
            detail.interactions[0].response.as_deref(),
            Some("[REDACTED]")
        );
        assert_eq!(detail.interactions[0].tokens_in, Some(3));
        let mut same_prompt = response["batches"][0]["turns"][0].clone();
        same_prompt["received_at"] = json!("2026-01-01T00:01:00Z");
        let mut other_session = same_prompt.clone();
        other_session["session_id"] = json!("other");
        assert_eq!(
            ingest_batches(
                &state,
                "child",
                &json!({"batches":[{"turns":[same_prompt,other_session]}]})
            )
            .await
            .unwrap(),
            2
        );
    }
}
