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

/// デバッグ出力から値を隠す認証トークン。
pub struct Token(String);

impl Token {
    /// 取得時の認証にのみ使用する値を保持する。
    pub fn new(value: String) -> Self {
        Self(value)
    }

    // HTTP アダプターが実装されるまで、このアクセサーは内部テストだけで使う。
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Task 4 uses this accessor in the HTTP adapter")
    )]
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
    use super::Token;

    #[test]
    fn internal_accessor_returns_token() {
        assert_eq!(Token::new("secret".into()).expose(), "secret");
    }
}
