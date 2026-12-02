use kotoyose_domain::TurnEvent;
use thiserror::Error;

/// 外部プロセスや接続の失敗。秘密値や provider 応答本文は保持しない。
#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("authentication failed")]
    AuthenticationFailed,
    #[error("unsupported model")]
    UnsupportedModel,
    /// 利用制限。再試行までの秒数が通知された場合は保持する。
    #[error("rate limited: {message}")]
    RateLimited {
        message: String,
        retry_after_secs: Option<u64>,
    },
    #[error("capacity exhausted")]
    CapacityExhausted,
    #[error("child '{0}' is not connected")]
    ChildUnavailable(String),
    #[error("turn timed out")]
    Timeout,
    #[error("turn cancelled")]
    Cancelled,
    #[error("process failed: {0}")]
    ProcessFailed(String),
    #[error("protocol error: {0}")]
    ProtocolError(String),
    #[error("isolation error: {0}")]
    IsolationError(String),
    #[error("provider error: {0}")]
    ProviderError(String),
}
impl From<std::io::Error> for RuntimeError {
    fn from(_: std::io::Error) -> Self {
        Self::ProcessFailed("I/O failure".into())
    }
}
impl From<serde_json::Error> for RuntimeError {
    fn from(_: serde_json::Error) -> Self {
        Self::ProtocolError("invalid JSON".into())
    }
}
impl RuntimeError {
    /// Provider の構造化エラーを分類する。応答本文や秘密値はエラーへ持ち込まない。
    pub fn classify_provider(value: &serde_json::Value) -> Self {
        let text = value.to_string().to_ascii_lowercase();
        if [
            "rate_limit",
            "rate-limit",
            "ratelimitexceeded",
            "usagelimitexceeded",
            "resource_exhausted",
            "quota exceeded",
            "overloaded",
            "rate limit",
            "too many requests",
            "usage limit",
        ]
        .iter()
        .any(|marker| text.contains(marker))
            || regex::Regex::new(r#"(?:\b(?:http|status|error|code)[\s:\"']+429\b|\"429\")"#)
                .expect("status pattern")
                .is_match(&text)
        {
            Self::RateLimited {
                message: "provider usage limit reached".into(),
                retry_after_secs: value["retry_after_secs"].as_u64(),
            }
        } else {
            Self::ProviderError("provider request failed".into())
        }
    }
    pub(crate) fn event(&self) -> TurnEvent {
        self.event_with_message(self.to_string())
    }

    /// 呼び出し側で秘匿処理したメッセージを使い、実行エラーの分類と再試行可否を保持する。
    pub fn event_with_message(&self, message: String) -> TurnEvent {
        TurnEvent::Error {
            code: match self {
                Self::AuthenticationFailed => "authentication_failed",
                Self::UnsupportedModel => "unsupported_model",
                Self::RateLimited { .. } => "rate_limited",
                Self::CapacityExhausted => "capacity_exhausted",
                Self::ChildUnavailable(_) => "child_unavailable",
                Self::Timeout => "timeout",
                Self::Cancelled => "cancelled",
                Self::ProcessFailed(_) => "process_failed",
                Self::ProtocolError(_) => "protocol_error",
                Self::IsolationError(_) => "isolation_error",
                Self::ProviderError(_) => "provider_error",
            }
            .into(),
            message,
            retryable: matches!(
                self,
                Self::RateLimited { .. }
                    | Self::CapacityExhausted
                    | Self::ChildUnavailable(_)
                    | Self::Timeout
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn event_with_message_preserves_code_and_uses_supplied_message() {
        let error = RuntimeError::RateLimited {
            message: "private".into(),
            retry_after_secs: None,
        };
        assert!(matches!(error.event_with_message("redacted".into()),
            TurnEvent::Error { code, message, retryable: true }
                if code == "rate_limited" && message == "redacted"));
    }

    #[test]
    fn unavailable_child_remains_retryable_like_capacity_exhaustion() {
        for error in [
            RuntimeError::CapacityExhausted,
            RuntimeError::ChildUnavailable("win".into()),
        ] {
            assert!(matches!(
                error.event(),
                TurnEvent::Error {
                    retryable: true,
                    ..
                }
            ));
        }
        assert!(
            matches!(RuntimeError::ChildUnavailable("win".into()).event(), TurnEvent::Error { code, message, .. } if code == "child_unavailable" && message == "child 'win' is not connected")
        );
    }

    #[test]
    fn classifies_provider_limits_without_copying_diagnostics() {
        for text in ["port 14290", "request 4290", "id 1429", "429 unrelated"] {
            assert!(
                matches!(
                    RuntimeError::classify_provider(&serde_json::json!({"message":text})),
                    RuntimeError::ProviderError(_)
                ),
                "{text}"
            );
        }
        for text in [
            "status: 429",
            "status 429",
            "error 429",
            "code: 429",
            "too many requests",
            "usage limit",
        ] {
            assert!(
                matches!(
                    RuntimeError::classify_provider(&serde_json::json!({"message":text})),
                    RuntimeError::RateLimited { .. }
                ),
                "{text}"
            );
        }
        for marker in [
            "HTTP 429",
            "error_rate_limit",
            "rate_limit_exceeded",
            "overloaded",
            "rateLimitExceeded",
            "usageLimitExceeded",
            "RESOURCE_EXHAUSTED",
            "RATE_LIMITED",
            "quota exceeded",
        ] {
            let error = RuntimeError::classify_provider(
                &serde_json::json!({"error": marker,"retry_after_secs":17}),
            );
            assert!(
                matches!(
                    error,
                    RuntimeError::RateLimited {
                        retry_after_secs: Some(17),
                        ..
                    }
                ),
                "{marker}"
            );
            assert!(matches!(
                error.event(),
                TurnEvent::Error {
                    retryable: true,
                    ..
                }
            ));
        }
        assert!(matches!(
            RuntimeError::classify_provider(&serde_json::json!({"message":"bad input"})),
            RuntimeError::ProviderError(_)
        ));
    }
}
