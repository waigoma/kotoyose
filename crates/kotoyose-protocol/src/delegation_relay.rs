//! Child の委譲 MCP 専用フレーム。要求 ID は接続内で照合する。
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};

pub const FEATURE: &str = "delegation-relay/1";
pub const REQUEST: &str = "mcp_relay";
pub const RESULT: &str = "mcp_relay_result";
pub const CANCEL: &str = "mcp_relay_cancel";

/// Host の Axum Bytes デフォルト上限に合わせる。
pub const MAX_BODY: usize = 2 * 1024 * 1024;
/// Base64 化した本文とフレームのメタデータを収める。
pub const MAX_RELAY_RECORD: usize = MAX_BODY.div_ceil(3) * 4 + 4096;
pub const MAX_IN_FLIGHT: usize = 16;

pub fn carries_body(kind: &str) -> bool {
    matches!(kind, REQUEST | RESULT)
}

#[derive(Serialize, Deserialize)]
pub struct TurnDelegation {
    pub token: String,
}

#[derive(Serialize, Deserialize)]
pub struct RelayRequest {
    pub id: u64,
    pub token: String,
    pub body: String,
}

#[derive(Serialize, Deserialize)]
pub struct RelayResult {
    pub id: u64,
    pub status: u16,
    pub body: String,
    pub content_type: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct RelayCancel {
    pub id: u64,
}

pub fn encode_body(body: &[u8]) -> String {
    STANDARD.encode(body)
}

pub fn decode_body(body: &str) -> Option<Vec<u8>> {
    if body.len() > MAX_BODY.div_ceil(3) * 4 {
        return None;
    }
    STANDARD
        .decode(body)
        .ok()
        .filter(|bytes| bytes.len() <= MAX_BODY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode_frame, encode_frame};

    #[test]
    fn binary_body_round_trips_at_the_limit() {
        let body = vec![0xff; MAX_BODY];
        let payload = serde_json::json!(RelayRequest {
            id: 1,
            token: "kyd_fixture".into(),
            body: encode_body(&body),
        });
        let bytes = encode_frame(0, REQUEST, &payload).unwrap();
        let frame = decode_frame(&bytes).unwrap();
        assert_eq!(
            decode_body(frame.payload["body"].as_str().unwrap()),
            Some(body)
        );
        assert!(encode_frame(0, "unrelated", &payload).is_err());
        assert!(decode_body(&encode_body(&vec![0; MAX_BODY + 1])).is_none());
        assert!(decode_body("invalid base64").is_none());
    }
}
