//! インポートの失敗と認証情報の保持。

use std::fmt;

/// インポートの失敗。文字列には公開可能な説明、ホスト名、相対パスだけを渡す。
#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    NotFound(String),
    #[error("unauthorized by {host}")]
    Unauthorized { host: String },
    #[error("rate limited by GitHub; add a token secret")]
    RateLimited { host: String },
    #[error("source exceeds limits: {0}")]
    TooLarge(String),
    #[error("unsafe source: {0}")]
    Unsafe(String),
    #[error("source integrity verification failed")]
    Integrity,
    #[error("source does not match the preview")]
    Mismatch,
    #[error("source changed since preview")]
    Changed,
    #[error("{host} returned HTTP {status}")]
    Upstream { host: String, status: u16 },
    #[error("network error contacting {host}")]
    Network { host: String },
}

impl SourceError {
    pub(crate) fn redacted(mut self, token: Option<&Token>) -> Self {
        if let Some(secret) = token.map(Token::expose).filter(|secret| !secret.is_empty()) {
            let text = match &mut self {
                Self::Invalid(text)
                | Self::NotFound(text)
                | Self::TooLarge(text)
                | Self::Unsafe(text)
                | Self::Unauthorized { host: text }
                | Self::RateLimited { host: text }
                | Self::Upstream { host: text, .. }
                | Self::Network { host: text } => text,
                Self::Integrity | Self::Mismatch | Self::Changed => return self,
            };
            if text.contains(secret) {
                *text = text.replace(secret, "[redacted]");
            }
        }
        self
    }

    pub(crate) fn repo_not_found() -> Self {
        Self::NotFound("repository not found or private: set a token secret".into())
    }
}

/// デバッグ出力から値を隠す認証トークン。
pub struct Token(String);

impl Token {
    /// 取得時の認証にのみ使用する値を保持する。
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Token(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::{SourceError, Token};

    #[test]
    fn redacted_replaces_every_token_occurrence_and_preserves_variant() {
        let token = Token::new("test-secret".into());
        let error = SourceError::Invalid("bad test-secret / test-secret".into());
        assert!(
            matches!(error.redacted(Some(&token)), SourceError::Invalid(text)
            if text == "bad [redacted] / [redacted]")
        );
    }

    #[test]
    fn internal_accessor_returns_token() {
        assert_eq!(Token::new("secret".into()).expose(), "secret");
    }
}
