//! 認証済み Child 接続から委譲 MCP を呼び出す。
use crate::{
    delegation::{Caller, GrantChannel},
    routes::mcp_server,
    state::AppState,
};
use axum::{
    body::to_bytes,
    http::{StatusCode, header},
    response::IntoResponse,
};
use futures_util::{
    StreamExt,
    future::{AbortHandle, Abortable, BoxFuture},
    stream::FuturesUnordered,
};
use kotoyose_protocol::{Frame, delegation_relay::*};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

#[derive(Default, Clone)]
pub(crate) struct Bindings(Arc<Mutex<HashMap<String, Binding>>>);

struct Binding {
    child: String,
    generation: String,
    ended: watch::Receiver<()>,
}

pub(crate) struct TurnBinding {
    bindings: Bindings,
    token: String,
    _lifetime: watch::Sender<()>,
}

impl Bindings {
    pub(crate) fn bind(&self, token: &str, child: &str, generation: &str) -> TurnBinding {
        let (lifetime, ended) = watch::channel(());
        self.0.lock().unwrap().insert(
            token.into(),
            Binding {
                child: child.into(),
                generation: generation.into(),
                ended,
            },
        );
        TurnBinding {
            bindings: self.clone(),
            token: token.into(),
            _lifetime: lifetime,
        }
    }

    fn authorize(&self, token: &str, child: &str, generation: &str) -> Option<watch::Receiver<()>> {
        self.0
            .lock()
            .unwrap()
            .get(token)
            .filter(|binding| binding.child == child && binding.generation == generation)
            .map(|binding| binding.ended.clone())
    }
}

impl Drop for TurnBinding {
    fn drop(&mut self) {
        self.bindings.0.lock().unwrap().remove(&self.token);
    }
}

type Call = BoxFuture<'static, (u64, Option<RelayResult>)>;

#[derive(Default)]
pub(crate) struct Connection {
    pending: FuturesUnordered<Call>,
    abort: HashMap<u64, AbortHandle>,
}

impl Connection {
    pub(crate) fn accept(
        &mut self,
        state: &Arc<AppState>,
        child: &str,
        generation: &str,
        frame: &Frame,
    ) -> anyhow::Result<bool> {
        if frame.stream != 0 {
            return Ok(false);
        }
        match frame.kind.as_str() {
            REQUEST => {
                let request: RelayRequest = serde_json::from_value(frame.payload.clone())?;
                anyhow::ensure!(
                    self.abort
                        .values()
                        .filter(|call| !call.is_aborted())
                        .count()
                        < MAX_IN_FLIGHT
                        && !self.abort.contains_key(&request.id),
                    "invalid relay request sequence"
                );
                let state = state.clone();
                let authorization =
                    state
                        .child_hub
                        .delegation_relays
                        .authorize(&request.token, child, generation);
                let (handle, registration) = AbortHandle::new_pair();
                let id = request.id;
                self.abort.insert(id, handle);
                self.pending.push(Box::pin(async move {
                    let result =
                        Abortable::new(dispatch(&state, request, authorization), registration)
                            .await
                            .ok();
                    (id, result)
                }));
            }
            CANCEL => {
                let cancel: RelayCancel = serde_json::from_value(frame.payload.clone())?;
                if let Some(handle) = self.abort.get(&cancel.id) {
                    handle.abort();
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) async fn next(&mut self) -> Option<RelayResult> {
        while let Some((id, result)) = self.pending.next().await {
            self.abort.remove(&id);
            if result.is_some() {
                return result;
            }
        }
        std::future::pending().await
    }
}

async fn dispatch(
    state: &Arc<AppState>,
    request: RelayRequest,
    authorization: Option<watch::Receiver<()>>,
) -> RelayResult {
    let id = request.id;
    let response = match (
        state
            .delegation
            .caller_for_token(&request.token)
            .filter(|grant| grant.channel == GrantChannel::ChildRelay),
        authorization,
    ) {
        (None, _) => StatusCode::UNAUTHORIZED.into_response(),
        (Some(_), None) => StatusCode::FORBIDDEN.into_response(),
        (Some(grant), Some(mut ended)) => {
            let Some(body) = decode_body(&request.body) else {
                return status_only(id, StatusCode::BAD_REQUEST);
            };
            let caller = Caller::Grant(grant);
            tokio::select! {
                biased;
                _ = ended.changed() => (StatusCode::GONE, axum::Json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": serde_json::from_slice::<serde_json::Value>(&body).ok()
                        .and_then(|message| message.get("id").cloned()),
                    "error": {"code": -32000, "message": "Delegation turn ended"},
                }))).into_response(),
                response = mcp_server::dispatch(state, &caller, &body) => response,
            }
        }
    };
    let (parts, body) = response.into_parts();
    let Ok(body) = to_bytes(body, MAX_BODY).await else {
        return status_only(id, StatusCode::BAD_GATEWAY);
    };
    RelayResult {
        id,
        status: parts.status.as_u16(),
        body: encode_body(&body),
        content_type: parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
    }
}

fn status_only(id: u64, status: StatusCode) -> RelayResult {
    RelayResult {
        id,
        status: status.as_u16(),
        body: String::new(),
        content_type: None,
    }
}

#[cfg(test)]
#[path = "child_delegation_tests.rs"]
mod tests;
