//! 取り込み元のエラーを HTTP 応答へ対応づける。

use axum::http::StatusCode;
use kotoyose_runtime::redact::redact;
use kotoyose_sources::error::SourceError;

use crate::error::AppError;

/// 上流の 401 / 403 はコンソールで「再ログイン」と解釈される 401 にしないため、ここで 422 へ寄せる。
fn status_of(err: &SourceError) -> StatusCode {
    match err {
        SourceError::Invalid(_)
        | SourceError::Unsafe(_)
        | SourceError::TooLarge(_)
        | SourceError::Integrity
        | SourceError::Unauthorized { .. } => StatusCode::UNPROCESSABLE_ENTITY,
        SourceError::NotFound(_) => StatusCode::NOT_FOUND,
        SourceError::Mismatch | SourceError::Changed => StatusCode::CONFLICT,
        SourceError::RateLimited { .. } => StatusCode::TOO_MANY_REQUESTS,
        SourceError::Upstream { .. } | SourceError::Network { .. } => StatusCode::BAD_GATEWAY,
    }
}

/// `secrets` は解決済みの認証値。文面に残っていれば伏せる。
/// `redact` は短い値を伏せないので、トークンそのものは長さによらずここでも置き換える。
pub(crate) fn scrub(text: &str, secrets: &[String]) -> String {
    secrets
        .iter()
        .filter(|secret| !secret.is_empty())
        .fold(redact(text, secrets), |text, secret| {
            text.replace(secret.as_str(), "[redacted]")
        })
}

pub(crate) fn source_error(err: SourceError, secrets: &[String]) -> AppError {
    AppError::new(status_of(&err), scrub(&err.to_string(), secrets))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(err: SourceError) -> StatusCode {
        source_error(err, &[]).status
    }

    #[test]
    fn unprocessable_rows() {
        for err in [
            SourceError::Invalid("x".into()),
            SourceError::Unsafe("x".into()),
            SourceError::TooLarge("x".into()),
            SourceError::Integrity,
        ] {
            assert_eq!(status(err), StatusCode::UNPROCESSABLE_ENTITY);
        }
    }

    #[test]
    fn upstream_unauthorized_never_becomes_401() {
        let err = SourceError::Unauthorized {
            host: "api.github.com".into(),
        };
        assert_eq!(status(err), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[test]
    fn not_found_row() {
        assert_eq!(
            status(SourceError::NotFound("x".into())),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn conflict_rows() {
        assert_eq!(status(SourceError::Mismatch), StatusCode::CONFLICT);
        assert_eq!(status(SourceError::Changed), StatusCode::CONFLICT);
    }

    #[test]
    fn rate_limited_row() {
        let err = SourceError::RateLimited {
            host: "api.github.com".into(),
        };
        assert_eq!(status(err), StatusCode::TOO_MANY_REQUESTS);
    }

    #[test]
    fn bad_gateway_rows() {
        let upstream = SourceError::Upstream {
            host: "h".into(),
            status: 500,
        };
        let network = SourceError::Network { host: "h".into() };
        assert_eq!(status(upstream), StatusCode::BAD_GATEWAY);
        assert_eq!(status(network), StatusCode::BAD_GATEWAY);
    }

    #[test]
    fn detail_is_redacted_with_every_secret() {
        let secrets = vec!["t0ken-12345".to_owned(), "tiny".to_owned()];
        let err = SourceError::NotFound("reference t0ken-12345 / tiny".into());
        let app = source_error(err, &secrets);
        assert!(!app.detail.contains("t0ken-12345"));
        assert!(!app.detail.contains("tiny"));
    }

    #[test]
    fn scrub_hides_short_and_long_secrets() {
        let secrets = vec!["tok-12".to_owned(), "a-much-longer-secret".to_owned()];
        let text = scrub("saw tok-12 and a-much-longer-secret", &secrets);
        assert!(!text.contains("tok-12"));
        assert!(!text.contains("longer"));
        assert_eq!(scrub("plain", &[String::new()]), "plain");
    }
}
