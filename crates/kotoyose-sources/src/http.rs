//! 取得用 HTTP クライアント。

use std::net::SocketAddr;

use bytes::{Bytes, BytesMut};
use reqwest::{Client, Response, header, redirect::Policy};
use tokio::time::{Instant, timeout_at};
use url::{Host, Url};

use crate::{
    error::{SourceError, Token},
    policy::{AddressRule, AuthScope, Endpoints, HostRule, Limits, public_address},
};

/// 許可された宛先から上限付きでレスポンスを取得する。
pub struct SourceHttp {
    endpoints: Endpoints,
    limits: Limits,
}

impl SourceHttp {
    /// 各取得に適用する宛先ルールと上限を設定する。
    pub fn new(endpoints: Endpoints, limits: Limits) -> Self {
        Self { endpoints, limits }
    }

    /// 取得 API のベース URL と宛先ルールを返す。
    pub fn endpoints(&self) -> &Endpoints {
        &self.endpoints
    }

    pub(crate) fn limits(&self) -> &Limits {
        &self.limits
    }

    pub(crate) async fn get(
        &self,
        url: Url,
        accept: &str,
        token: Option<&Token>,
        cap: u64,
        label: &str,
    ) -> Result<Bytes, SourceError> {
        let deadline = Instant::now() + self.limits.timeout;
        let response = self.follow(url, accept, token, deadline).await?;
        let host = response.url().host_str().unwrap_or("<missing>").to_owned();
        timeout_at(deadline, read_body(response, &host, cap, label))
            .await
            .map_err(|_| network(&host))?
    }

    pub(crate) async fn get_stream(&self, url: Url) -> Result<Response, SourceError> {
        self.follow(
            url,
            "application/octet-stream",
            None,
            Instant::now() + self.limits.timeout,
        )
        .await
    }

    pub(crate) async fn stream_chunk(
        &self,
        response: &mut Response,
    ) -> Result<Option<Bytes>, SourceError> {
        tokio::time::timeout(self.limits.timeout, response.chunk())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| network(response.url().host_str().unwrap_or("<missing>")))
    }

    async fn follow(
        &self,
        mut url: Url,
        accept: &str,
        token: Option<&Token>,
        deadline: Instant,
    ) -> Result<Response, SourceError> {
        for followed in 0..=self.limits.redirects {
            let host = url.host_str().unwrap_or("<missing>");
            let rule = self
                .endpoints
                .rule_for(&url)
                .ok_or_else(|| forbidden(host))?;
            let response = timeout_at(deadline, self.request(&url, rule, accept, token))
                .await
                .map_err(|_| network(host))??;
            if !response.status().is_redirection() {
                check_status(&response, host)?;
                return Ok(response);
            }

            if followed == self.limits.redirects {
                return Err(SourceError::Unsafe("too many redirects".into()));
            }
            url = response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| url.join(value).ok())
                .ok_or_else(|| SourceError::Unsafe("invalid redirect location".into()))?;
        }
        unreachable!("the last hop returns a result");
    }

    async fn request(
        &self,
        url: &Url,
        rule: &HostRule,
        accept: &str,
        token: Option<&Token>,
    ) -> Result<Response, SourceError> {
        let host = rule.host.as_str();
        let addresses = match url.host() {
            Some(Host::Ipv4(ip)) => vec![SocketAddr::new(ip.into(), rule.port)],
            Some(Host::Ipv6(ip)) => vec![SocketAddr::new(ip.into(), rule.port)],
            Some(Host::Domain(domain)) => tokio::time::timeout(
                self.limits.timeout,
                tokio::net::lookup_host((domain, rule.port)),
            )
            .await
            .map_err(|_| network(host))?
            .map_err(|_| network(host))?
            .collect(),
            None => return Err(forbidden(host)),
        };
        if addresses.is_empty()
            || addresses.iter().any(|addr| match rule.addresses {
                AddressRule::PublicOnly => !public_address(addr.ip()),
                AddressRule::LoopbackOnly => !addr.ip().is_loopback(),
            })
        {
            return Err(forbidden(host));
        }

        // 検査済みの IP を固定し、各ホップで認証と接続先を決め直す。
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .resolve_to_addrs(host, &addresses)
            .build()
            .map_err(|_| network(host))?;
        let mut request = client
            .get(url.clone())
            .header(header::USER_AGENT, "kotoyose-sources")
            .header(header::ACCEPT, accept);
        if let (AuthScope::GithubToken, Some(token)) = (rule.auth, token) {
            request = request
                .header("X-GitHub-Api-Version", "2022-11-28")
                .bearer_auth(token.expose());
        }
        request.send().await.map_err(|_| network(host))
    }
}

fn forbidden(host: &str) -> SourceError {
    SourceError::Unsafe(format!("host is not allowed: {host}"))
}

fn network(host: &str) -> SourceError {
    SourceError::Network { host: host.into() }
}

fn check_status(response: &Response, host: &str) -> Result<(), SourceError> {
    let status = response.status().as_u16();
    let host = host.to_owned();
    Err(match status {
        200..=299 => return Ok(()),
        404 => SourceError::NotFound(format!("not found on {host}")),
        429 => SourceError::RateLimited { host },
        403 if response
            .headers()
            .get("x-ratelimit-remaining")
            .is_some_and(|value| value == "0") =>
        {
            SourceError::RateLimited { host }
        }
        401 | 403 => SourceError::Unauthorized { host },
        _ => SourceError::Upstream { host, status },
    })
}

async fn read_body(
    mut response: Response,
    host: &str,
    cap: u64,
    label: &str,
) -> Result<Bytes, SourceError> {
    let too_large =
        || SourceError::TooLarge(format!("{label} exceeds {} MiB", cap.div_ceil(1024 * 1024)));
    if response.content_length().is_some_and(|length| length > cap) {
        return Err(too_large());
    }
    let mut body = BytesMut::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| network(host))? {
        if chunk.len() as u64 > cap - body.len() as u64 {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body.freeze())
}

#[cfg(test)]
mod tests {
    use axum::{Router, http::HeaderMap, response::Redirect, routing::get};

    use super::*;

    #[tokio::test]
    async fn redirect_reapplies_auth_and_hop_limit() {
        let app = Router::new()
            .route(
                "/github/start",
                get(|headers: HeaderMap| async move {
                    assert_eq!(headers["authorization"], "Bearer sekret");
                    assert_eq!(headers["x-github-api-version"], "2022-11-28");
                    Redirect::temporary("/codeload/end")
                }),
            )
            .route(
                "/codeload/end",
                get(|headers: HeaderMap| async move {
                    assert!(!headers.contains_key("authorization"));
                    assert!(!headers.contains_key("x-github-api-version"));
                    "ok"
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!(
            "http://{}/github/start",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let token = Token::new("sekret".into());
        for redirects in [1, 0] {
            let http = SourceHttp::new(
                Endpoints::loopback(&url),
                Limits {
                    redirects,
                    ..Limits::DEFAULT
                },
            );
            let actual = http
                .get(url.clone(), "*/*", Some(&token), 2, "catalog")
                .await;
            match redirects {
                1 => assert_eq!(actual.unwrap(), "ok"),
                _ => assert!(
                    matches!(actual, Err(SourceError::Unsafe(message)) if message == "too many redirects")
                ),
            }
        }
        server.abort();
    }

    #[test]
    fn maps_upstream_statuses() {
        for (status, remaining) in [
            (200, None),
            (404, None),
            (401, None),
            (403, None),
            (403, Some("0")),
            (429, None),
            (500, None),
        ] {
            let mut response = axum::http::Response::builder().status(status);
            if let Some(value) = remaining {
                response = response.header("x-ratelimit-remaining", value);
            }
            let response = Response::from(response.body("").unwrap());
            let result = check_status(&response, "example.test");
            match (status, remaining) {
                (200, _) => assert!(result.is_ok()),
                (404, _) => assert!(matches!(result, Err(SourceError::NotFound(_)))),
                (403, Some("0")) | (429, _) => {
                    assert!(matches!(result, Err(SourceError::RateLimited { .. })))
                }
                (401 | 403, _) => assert!(matches!(result, Err(SourceError::Unauthorized { .. }))),
                _ => assert!(matches!(
                    result,
                    Err(SourceError::Upstream { status: 500, .. })
                )),
            }
        }
    }
}
