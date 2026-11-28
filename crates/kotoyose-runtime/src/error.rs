use kotoyose_domain::TurnEvent;
use thiserror::Error;

/// 外部プロセスや接続の失敗。秘密値や provider 応答本文は保持しない。
#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("authentication failed")]
    AuthenticationFailed,
    #[error("unsupported model")]
    UnsupportedModel,
    #[error("capacity exhausted")]
    CapacityExhausted,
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
    pub(crate) fn event(&self) -> TurnEvent {
        TurnEvent::Error {
            code: match self {
                Self::AuthenticationFailed => "authentication_failed",
                Self::UnsupportedModel => "unsupported_model",
                Self::CapacityExhausted => "capacity_exhausted",
                Self::Timeout => "timeout",
                Self::Cancelled => "cancelled",
                Self::ProcessFailed(_) => "process_failed",
                Self::ProtocolError(_) => "protocol_error",
                Self::IsolationError(_) => "isolation_error",
                Self::ProviderError(_) => "provider_error",
            }
            .into(),
            message: self.to_string(),
            retryable: matches!(self, Self::CapacityExhausted | Self::Timeout),
        }
    }
}
