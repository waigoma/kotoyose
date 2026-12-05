//! `POST /v1/mcp`: 委譲のツールを MCP (Streamable HTTP、JSON 応答のみ) で公開する。
//! 認証は `kyd_` の grant か `kys_` の API キー。管理セッションの Cookie は受け付けない。
mod tools;

use self::tools::ToolCall;
use crate::{
    auth::{ApiKeyPrincipal, api_key_unauthorized, bearer_token, reject_foreign_origin},
    delegation::{Caller, GRANT_PREFIX, GrantChannel, ToolError},
    state::AppState,
};
use axum::{
    Json,
    body::Bytes,
    extract::{FromRequestParts, State},
    http::{StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc};

/// `mcp.rs` (外部 MCP の確認) と同じ MCP のバージョン。
const PROTOCOL_VERSION: &str = "2025-06-18";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// 同じ機械の CLI が届く URL。全アドレス待ち受けと `127.0.0.1` は `127.0.0.1`。
/// IPv6 のループバック (`::1`) だけで待ち受けるときは IPv4 側に届かないので `[::1]` のまま、
/// それ以外は待ち受けたアドレス。
pub(crate) fn mcp_url(bound: SocketAddr) -> String {
    let ip = bound.ip();
    if ip.is_unspecified() || ip == std::net::Ipv4Addr::LOCALHOST {
        return format!("http://127.0.0.1:{}/v1/mcp", bound.port());
    }
    match ip {
        std::net::IpAddr::V4(ip) => format!("http://{ip}:{}/v1/mcp", bound.port()),
        std::net::IpAddr::V6(ip) => format!("http://[{ip}]:{}/v1/mcp", bound.port()),
    }
}

/// 認証済みの呼び出し主体。ツール入力ではなく、トークンから決まる。
pub(crate) struct McpCaller(Caller);

impl FromRequestParts<Arc<AppState>> for McpCaller {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        reject_foreign_origin(parts).map_err(|response| *response)?;
        if let Some(token) =
            bearer_token(&parts.headers).filter(|token| token.starts_with(GRANT_PREFIX))
        {
            return state
                .delegation
                .caller_for_token(token)
                .filter(|grant| grant.channel == GrantChannel::Loopback)
                .map(|grant| Self(Caller::Grant(grant)))
                .ok_or_else(api_key_unauthorized);
        }
        let ApiKeyPrincipal { key, policy } =
            ApiKeyPrincipal::from_request_parts(parts, state).await?;
        Ok(Self(Caller::ApiKey {
            name: key.name,
            policy,
        }))
    }
}

pub(crate) async fn method_not_allowed() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response()
}

pub(crate) async fn post(
    State(state): State<Arc<AppState>>,
    McpCaller(caller): McpCaller,
    body: Bytes,
) -> Response {
    dispatch(&state, &caller, &body).await
}

pub(crate) async fn dispatch(state: &Arc<AppState>, caller: &Caller, body: &[u8]) -> Response {
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return rpc_error(
            Value::Null,
            PARSE_ERROR,
            "Parse error",
            StatusCode::BAD_REQUEST,
        );
    };
    let Some(object) = message.as_object() else {
        return rpc_error(
            Value::Null,
            INVALID_REQUEST,
            "A JSON-RPC request object is required",
            StatusCode::BAD_REQUEST,
        );
    };
    // `id` の無いメッセージは通知。応答は 202 で本文なし。
    let Some(id) = object.get("id").cloned() else {
        return StatusCode::ACCEPTED.into_response();
    };
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return rpc_error(id, INVALID_REQUEST, "method is required", StatusCode::OK);
    };
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    match method {
        "initialize" => rpc_result(id, initialize()),
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, json!({ "tools": tools::definitions() })),
        "tools/call" => match ToolCall::parse(&params) {
            Ok(call) => rpc_result(id, tool_result(call.run(state, caller).await)),
            Err(message) => rpc_error(id, INVALID_PARAMS, &message, StatusCode::OK),
        },
        _ => rpc_error(id, METHOD_NOT_FOUND, "Method not found", StatusCode::OK),
    }
}

fn initialize() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": "kotoyose", "version": env!("CARGO_PKG_VERSION")},
    })
}

/// ツールの結果。失敗は JSON-RPC のエラーではなく、`isError` 付きの 1 文。
fn tool_result(outcome: Result<Value, ToolError>) -> Value {
    let (text, is_error) = match outcome {
        Ok(value) => {
            let failed = value.get("task_id").is_none()
                && value.get("worktree").is_some()
                && matches!(value["status"].as_str(), Some("failed" | "cancelled"));
            (value.to_string(), failed)
        }
        Err(error) => (error.to_string(), true),
    };
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

fn rpc_result(id: Value, result: Value) -> Response {
    Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response()
}

fn rpc_error(id: Value, code: i64, message: &str, status: StatusCode) -> Response {
    (
        status,
        Json(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_uses_loopback_for_wildcard_and_loopback_binds() {
        for bound in ["0.0.0.0:8000", "127.0.0.1:8000", "[::]:8000"] {
            assert_eq!(
                mcp_url(bound.parse().unwrap()),
                "http://127.0.0.1:8000/v1/mcp",
                "{bound}"
            );
        }
        assert_eq!(
            mcp_url("[::1]:8000".parse().unwrap()),
            "http://[::1]:8000/v1/mcp"
        );
        assert_eq!(
            mcp_url("192.0.2.7:9000".parse().unwrap()),
            "http://192.0.2.7:9000/v1/mcp"
        );
        assert_eq!(
            mcp_url("[2001:db8::1]:9000".parse().unwrap()),
            "http://[2001:db8::1]:9000/v1/mcp"
        );
    }

    #[test]
    fn failures_are_results_with_is_error() {
        let failed = tool_result(Err(ToolError("nope".into())));
        assert_eq!(failed["isError"], true);
        assert_eq!(failed["content"][0]["text"], "nope");
        let done = tool_result(Ok(json!({"a": 1})));
        assert_eq!(done["isError"], false);
        assert_eq!(done["content"][0]["text"], "{\"a\":1}");
    }
}
