use crate::state::AppState;
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) async fn resolve_secret(
    state: &AppState,
    reference: Option<&str>,
    env: Option<&str>,
) -> Option<String> {
    let stored = if let Some(reference) = reference {
        if let Some(name) = reference.strip_prefix("env:") {
            std::env::var(name).ok()
        } else if let Some(store) = state.secrets.read().await.as_ref() {
            store
                .get_async(reference.strip_prefix("secret:").unwrap_or(reference))
                .await
                .ok()
                .flatten()
        } else {
            None
        }
    } else {
        None
    };
    stored.filter(|v| !v.is_empty()).or_else(|| {
        env.and_then(|e| std::env::var(e).ok())
            .filter(|v| !v.is_empty())
    })
}

/// API キー接続への要求が出せなかった理由。鍵を含めない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApiRequestError {
    /// HTTPS でない非 loopback の base URL。
    InsecureBase,
    /// 接続できない、タイムアウト、または URL を組めない。
    Unreachable,
}

/// `GET {base}/v1/models?{query}` (anthropic) または `GET {base}/models` (openai 互換) を送る。
/// URL の組み立て・ヘッダー・HTTPS 強制 (loopback のみ http 可)・リダイレクト無効・8 秒の上限を
/// probe と一覧取得で共有する。`query` は anthropic の要求にだけ付く。
pub(crate) async fn api_models_get(
    provider: &str,
    base_url: Option<&str>,
    key: &str,
    query: &[(&str, &str)],
) -> Result<reqwest::Response, ApiRequestError> {
    if let Some(base) = base_url {
        let safe = reqwest::Url::parse(base).is_ok_and(|url| {
            url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost")))
        });
        if !safe {
            return Err(ApiRequestError::InsecureBase);
        }
    }
    let anthropic = matches!(provider, "claude" | "anthropic")
        || base_url
            .and_then(|url| reqwest::Url::parse(url).ok())
            .is_some_and(|url| url.host_str() == Some("api.anthropic.com"));
    let base = base_url
        .unwrap_or(if anthropic {
            "https://api.anthropic.com"
        } else {
            "https://api.openai.com/v1"
        })
        .trim_end_matches('/');
    let mut url = reqwest::Url::parse(&if anthropic {
        format!("{base}/v1/models")
    } else {
        format!("{base}/models")
    })
    .map_err(|_| ApiRequestError::Unreachable)?;
    if anthropic && !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|_| ApiRequestError::Unreachable)?;
    let request = client.get(url);
    let request = if anthropic && base_url.is_none() {
        request
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
    } else {
        let request = request.bearer_auth(key);
        if anthropic {
            request.header("anthropic-version", "2023-06-01")
        } else {
            request
        }
    };
    request
        .send()
        .await
        .map_err(|_| ApiRequestError::Unreachable)
}

pub(super) async fn probe_api_key(provider: &str, base_url: Option<&str>, key: &str) -> Value {
    let mut result_view = json!({"auth":"unknown","cli_version":null,"quota":[]});
    match api_models_get(provider, base_url, key, &[("limit", "1")]).await {
        Err(ApiRequestError::InsecureBase) => {
            return json!({"auth":"unknown","cli_version":null,"quota":[],"last_error":"API base URL requires HTTPS unless loopback"});
        }
        Ok(response) if response.status().is_success() => result_view["auth"] = json!("ok"),
        Ok(response) if matches!(response.status().as_u16(), 401 | 403) => {
            result_view["auth"] = json!("logged_out");
            result_view["last_error"] = json!("API key rejected");
        }
        _ => result_view["last_error"] = json!("API endpoint unreachable"),
    }
    result_view
}

// 実行用の認証値と出力マスク対象を同じスナップショットから解決する。
pub(super) async fn execution_secrets(
    state: &AppState,
    config: &kotoyose_domain::ConfigV2,
    connection: &kotoyose_domain::Connection,
    connection_id: &str,
) -> Result<(Option<String>, Vec<String>), crate::error::AppError> {
    use crate::error::AppError;
    use axum::http::StatusCode;
    let resolved_secret = match &connection.auth {
        kotoyose_domain::AuthConfig::ApiKey {
            secret: Some(key), ..
        } if key.starts_with("env:") => std::env::var(key.trim_start_matches("env:")).ok(),
        kotoyose_domain::AuthConfig::ApiKey {
            secret: Some(key), ..
        } => {
            state
                .secrets
                .read()
                .await
                .as_ref()
                .ok_or_else(|| {
                    AppError::new(StatusCode::SERVICE_UNAVAILABLE, "secret store unavailable")
                })?
                .get_async(key.strip_prefix("secret:").unwrap_or(key))
                .await?
        }
        kotoyose_domain::AuthConfig::Subscription {
            config_dir: None,
            home: None,
        } if super::admin_providers::provider(connection) == "claude" => {
            let reference = config
                .settings
                .get("migration_v1_subscription_secrets")
                .and_then(|m| m.get(connection_id))
                .and_then(|v| v.as_str());
            if let Some(reference) = reference {
                if let Some(env) = reference.strip_prefix("env:") {
                    std::env::var(env).ok()
                } else if let Some(store) = state.secrets.read().await.as_ref() {
                    store
                        .get_async(reference.strip_prefix("secret:").unwrap_or(reference))
                        .await?
                } else {
                    None
                }
            } else {
                None
            }
        }
        _ => None,
    };
    let mut output_secrets: Vec<String> = resolved_secret.iter().cloned().collect();
    if let kotoyose_domain::AuthConfig::ApiKey { env: Some(env), .. } = &connection.auth
        && let Ok(value) = std::env::var(env)
    {
        output_secrets.push(value);
    }
    if let Some(store) = state.secrets.read().await.as_ref() {
        for metadata in store.list_metadata_async().await? {
            if metadata.decryptable
                && let Some(value) = store.get_async(&metadata.name).await.ok().flatten()
            {
                output_secrets.push(value);
            }
        }
    }
    for key in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "OPENAI_API_KEY",
        "XAI_API_KEY",
        "GROK_API_KEY",
    ] {
        if let Ok(value) = std::env::var(key) {
            output_secrets.push(value);
        }
    }
    Ok((resolved_secret, output_secrets))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::Request, http::StatusCode};

    #[tokio::test]
    async fn probes_use_provider_headers_paths_and_status_codes() {
        for (provider, path, status, expected) in [
            ("claude", "/v1/models?limit=1", 200, "ok"),
            ("anthropic", "/v1/models?limit=1", 401, "logged_out"),
            ("openai", "/v1/models", 403, "logged_out"),
            ("codex", "/v1/models", 204, "ok"),
            ("openai_compat", "/v1/models", 503, "unknown"),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                axum::serve(
                    listener,
                    Router::new().fallback(move |req: Request| async move {
                        assert_eq!(req.method(), "GET");
                        assert_eq!(req.uri().to_string(), path);
                        if matches!(provider, "claude" | "anthropic") {
                            assert_eq!(req.headers()["authorization"], "Bearer fixture-key");
                            assert!(!req.headers().contains_key("x-api-key"));
                            assert_eq!(req.headers()["anthropic-version"], "2023-06-01");
                        } else {
                            assert_eq!(req.headers()["authorization"], "Bearer fixture-key");
                        }
                        StatusCode::from_u16(status).unwrap()
                    }),
                )
                .await
                .unwrap();
            });
            let base = if matches!(provider, "claude" | "anthropic") {
                base
            } else {
                format!("{base}/v1")
            };
            let result = probe_api_key(provider, Some(&base), "fixture-key").await;
            server.abort();
            assert_eq!(result["auth"], expected);
            if expected == "logged_out" {
                assert_eq!(result["last_error"], "API key rejected");
            }
            assert!(!result.to_string().contains("fixture-key"));
        }
    }

    #[tokio::test]
    async fn insecure_remote_and_invalid_base_urls_are_rejected() {
        for base in [
            "http://example.com",
            "ftp://localhost",
            "not a URL",
            "http://localhost.evil.test",
            "http://127.0.0.2",
        ] {
            let result = probe_api_key("claude", Some(base), "fixture-key").await;
            assert_eq!(result["auth"], "unknown");
            assert_eq!(
                result["last_error"],
                "API base URL requires HTTPS unless loopback"
            );
            assert!(!result.to_string().contains("fixture-key"));
        }
    }

    #[tokio::test]
    async fn unreachable_endpoint_is_unknown_and_does_not_expose_key() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let result = probe_api_key("claude", Some(&base), "fixture-key").await;
        assert_eq!(result["auth"], "unknown");
        assert_eq!(result["last_error"], "API endpoint unreachable");
    }
}
