use axum::http::HeaderMap;

#[derive(Clone, Copy, PartialEq, Eq)]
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
