use super::chat::require_admin_csrf;
use crate::{auth::RequireAdmin, error::AppError, state::AppState};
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
use kotoyose_protocol::{Frame, decode_frame, encode_frame};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
#[derive(Deserialize)]
pub struct Enrollment {
    name: String,
}
pub async fn list(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(
        json!({"children":state.child_hub.names().into_iter().map(|name|json!({"name":name,"connected":true})).collect::<Vec<_>>()}),
    )
}
pub async fn enroll(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<Enrollment>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    if body.name.is_empty()
        || !body
            .name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
    {
        return Err(AppError::new(StatusCode::BAD_REQUEST, "invalid child name"));
    }
    let code = state
        .child_hub
        .issue_enrollment(body.name, Duration::from_secs(300));
    Ok(Json(
        json!({"code":code,"enrollment_code":code,"expires_in":300}),
    ))
}
pub async fn delete(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    state.child_hub.remove(&name);
    Ok(Json(json!({"status":"ok"})))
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
        let offers = state
            .declarations
            .read()
            .await
            .iter()
            .map(|row| json!({"id":row.id,"sha256":row.sha256,"document":row.document}))
            .collect::<Vec<_>>();
        state
            .child_hub
            .send(
                &name,
                Frame {
                    stream: 0,
                    kind: "provider_catalog".into(),
                    payload: json!({"offers":offers}),
                },
            )
            .await
            .map_err(|_| AppError::new(StatusCode::SERVICE_UNAVAILABLE, "child unavailable"))?;
        return Ok(Json(json!({"status":"sent"})));
    }
    let kind = match parts.uri.path().rsplit('/').next() {
        Some("status") => "status",
        Some("collect") => "session_collect",
        _ => "provider_declarations",
    };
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
