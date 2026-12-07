//! 管理セッションと API キーの認証。
//!
//! CSRF の判定は `the legacy authentication contract` の `verify_admin_csrf` に合わせる。
//! Cookie 名は v2 の契約どおり `kotoyose_admin_session` とする。
//! ブラウザは `Set-Cookie` をそのまま返すため、コンソール JS は名前を知らない。
//! 状態を変えるメソッドでは Basic 認証でも CSRF を要求する。コンソールは常に
//! `X-Kotoyose-Admin: 1` を付ける。

use std::{collections::HashMap, sync::Mutex};

use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::header::{self, AUTHORIZATION, ORIGIN, REFERER, WWW_AUTHENTICATE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use kotoyose_domain::ClientPolicy;
use kotoyose_storage::ApiKeyMetadata;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::json;
use subtle::ConstantTimeEq;

use crate::state::AppState;

const IDLE: ChronoDuration = ChronoDuration::hours(12);
const ABSOLUTE: ChronoDuration = ChronoDuration::days(7);
/// Cookie の Max-Age。絶対期限と同じ 7 日。
pub const SESSION_MAX_AGE: i64 = 7 * 24 * 3600;

/// 管理ログインの資格情報。`admin_token` が `None` のとき管理 API は認証なし。
pub struct AdminAuthConfig {
    pub basic_user: String,
    pub admin_token: Option<String>,
    /// 既定は `kotoyose_admin_session`。
    pub cookie_name: String,
}

impl AdminAuthConfig {
    /// 空のトークンは未設定として扱う。ユーザー名の既定は `kotoyose-service`。
    pub fn from_env() -> Self {
        let admin_token = std::env::var("KOTOYOSE_TOKEN")
            .ok()
            .filter(|value| !value.is_empty());
        let basic_user = std::env::var("KOTOYOSE_BASIC_USER")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "kotoyose-service".into());
        Self::new(basic_user, admin_token)
    }

    pub fn new(basic_user: impl Into<String>, admin_token: Option<String>) -> Self {
        Self {
            basic_user: basic_user.into(),
            admin_token,
            cookie_name: "kotoyose_admin_session".into(),
        }
    }

    /// ユーザー名とパスワードをどちらも比較してから結果を返す。
    pub fn verify_password(&self, user: &str, password: &str) -> bool {
        let Some(token) = &self.admin_token else {
            return false;
        };
        let user_ok = constant_time_eq(user.as_bytes(), self.basic_user.as_bytes());
        let pass_ok = constant_time_eq(password.as_bytes(), token.as_bytes());
        user_ok && pass_ok
    }

    pub fn auth_disabled(&self) -> bool {
        self.admin_token.is_none()
    }
}

#[derive(Clone)]
struct AdminSession {
    user: String,
    created_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
}

/// 32 バイトのランダム ID を持つインメモリ管理セッション。
#[derive(Default)]
pub struct AdminSessionStore {
    sessions: Mutex<HashMap<String, AdminSession>>,
}

impl AdminSessionStore {
    /// セッション ID と失効時刻。ID はこの戻り値のときだけ平文で渡す。
    pub fn create(&self, user: &str) -> Result<(String, DateTime<Utc>), Box<Response>> {
        let mut bytes = [0u8; 32];
        SystemRandom::new().fill(&mut bytes).map_err(|_| {
            fail(json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "session entropy failed",
            ))
        })?;
        let id = URL_SAFE_NO_PAD.encode(bytes);
        let now = Utc::now();
        let session = AdminSession {
            user: user.to_owned(),
            created_at: now,
            last_seen_at: now,
        };
        let expires = expires_at(&session);
        self.sessions
            .lock()
            .map_err(|_| {
                fail(json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "session store locked",
                ))
            })?
            .insert(id.clone(), session);
        Ok((id, expires))
    }

    /// 有効ならユーザーと失効時刻を返す。期限切れは削除する。
    pub fn verify(&self, id: &str) -> Result<Option<(String, DateTime<Utc>)>, Box<Response>> {
        let mut sessions = self.sessions.lock().map_err(|_| {
            fail(json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "session store locked",
            ))
        })?;
        let now = Utc::now();
        let stale = sessions
            .get(id)
            .is_some_and(|session| expired(session, now));
        if stale {
            sessions.remove(id);
            return Ok(None);
        }
        let Some(session) = sessions.get_mut(id) else {
            return Ok(None);
        };
        session.last_seen_at = now;
        Ok(Some((session.user.clone(), expires_at(session))))
    }

    pub fn delete(&self, id: &str) -> Result<bool, Box<Response>> {
        Ok(self
            .sessions
            .lock()
            .map_err(|_| {
                fail(json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "session store locked",
                ))
            })?
            .remove(id)
            .is_some())
    }
}

fn expires_at(session: &AdminSession) -> DateTime<Utc> {
    let idle = session.last_seen_at + IDLE;
    let absolute = session.created_at + ABSOLUTE;
    idle.min(absolute)
}

fn expired(session: &AdminSession, now: DateTime<Utc>) -> bool {
    now >= session.created_at + ABSOLUTE || now >= session.last_seen_at + IDLE
}

/// 認証済みの管理者。`expires_at` は Cookie セッションのときだけ Some。
#[derive(Clone)]
pub struct AdminPrincipal {
    pub user: String,
    pub scheme: &'static str,
    pub expires_at: Option<DateTime<Utc>>,
}

/// 管理 API 用の抽出子。失敗時は 401 または 403 の応答。
pub struct RequireAdmin(pub AdminPrincipal);

impl FromRequestParts<std::sync::Arc<AppState>> for RequireAdmin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &std::sync::Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        authenticate_admin(parts, state)
            .map(RequireAdmin)
            .map_err(|response| *response)
    }
}

/// Bearer `kys_...` を `ApiKeyStore` で確認し、`ConfigV2` の `ClientPolicy` を解決する。
pub struct ApiKeyPrincipal {
    pub key: ApiKeyMetadata,
    pub policy: ClientPolicy,
}

impl FromRequestParts<std::sync::Arc<AppState>> for ApiKeyPrincipal {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &std::sync::Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer_token(&parts.headers).ok_or_else(api_key_unauthorized)?;
        let key = state
            .api_keys
            .authenticate(token)
            .await
            .map_err(|_| json_error(StatusCode::INTERNAL_SERVER_ERROR, "storage error"))?
            .ok_or_else(api_key_unauthorized)?;
        // admin は Console の記録と承認の予約 principal。API キーによるなりすましを拒否する。
        if key.name == crate::ADMIN_OWNER {
            return Err(api_key_unauthorized());
        }
        let client_name = key.caller.clone().ok_or_else(api_key_unauthorized)?;
        let policy = state
            .config
            .read()
            .await
            .clients
            .get(&client_name)
            .cloned()
            .ok_or_else(api_key_unauthorized)?;
        Ok(Self { key, policy })
    }
}

pub fn authenticate_admin(
    parts: &Parts,
    state: &AppState,
) -> Result<AdminPrincipal, Box<Response>> {
    if state.auth.auth_disabled() {
        enforce_csrf(parts)?;
        if let Some(host) = parts.headers.get(header::HOST)
            && !host
                .to_str()
                .ok()
                .and_then(|h| split_host_port(h, 80))
                .is_some_and(|(h, _)| matches!(h.as_str(), "localhost" | "127.0.0.1" | "::1"))
        {
            return Err(fail(json_error(
                StatusCode::FORBIDDEN,
                "loopback Host required",
            )));
        }
        return Ok(AdminPrincipal {
            user: "auth-disabled".into(),
            scheme: "disabled",
            expires_at: None,
        });
    }
    if let Some((user, password)) = basic_credentials(&parts.headers) {
        if state.auth.verify_password(&user, &password) {
            if is_mutating(&parts.method) {
                enforce_csrf(parts)?;
            }
            return Ok(AdminPrincipal {
                user,
                scheme: "basic",
                expires_at: None,
            });
        }
        return Err(fail(admin_unauthorized(parts)));
    }
    if let Some(id) = cookie_value(&parts.headers, &state.auth.cookie_name)
        && let Some((user, expires_at)) = state.admin_sessions.verify(id)?
    {
        if is_mutating(&parts.method) {
            enforce_csrf(parts)?;
        }
        return Ok(AdminPrincipal {
            user,
            scheme: "cookie",
            expires_at: Some(expires_at),
        });
    }
    Err(fail(admin_unauthorized(parts)))
}

/// `X-Kotoyose-Admin: 1` と、Origin または Referer がリクエストの origin と一致することを要求する。
pub fn enforce_csrf(parts: &Parts) -> Result<(), Box<Response>> {
    if !is_mutating(&parts.method) {
        return Ok(());
    }
    let header_ok = parts
        .headers
        .get("x-kotoyose-admin")
        .and_then(|value| value.to_str().ok())
        == Some("1");
    if !header_ok {
        return Err(fail(json_error(
            StatusCode::FORBIDDEN,
            "CSRF verification failed",
        )));
    }
    let source = parts
        .headers
        .get(ORIGIN)
        .and_then(|value| value.to_str().ok())
        .or_else(|| {
            parts
                .headers
                .get(REFERER)
                .and_then(|value| value.to_str().ok())
        });
    let expected = request_origin(parts);
    let actual = source.and_then(origin_tuple);
    if expected.is_none() || actual.is_none() || expected != actual {
        return Err(fail(json_error(
            StatusCode::FORBIDDEN,
            "CSRF origin mismatch",
        )));
    }
    Ok(())
}

/// `Origin` を持つ要求は、その origin がリクエスト自身の origin と一致するときだけ通す。
/// ブラウザ (DNS rebinding や他サイトのページ) からの呼び出しを拒否する。CLI の MCP クライアントは
/// `Origin` を送らないので影響しない。
pub(crate) fn reject_foreign_origin(parts: &Parts) -> Result<(), Box<Response>> {
    let Some(origin) = parts.headers.get(ORIGIN) else {
        return Ok(());
    };
    let actual = origin.to_str().ok().and_then(origin_tuple);
    if actual.is_some() && actual == request_origin(parts) {
        return Ok(());
    }
    Err(Box::new(json_error(
        StatusCode::FORBIDDEN,
        "origin not allowed",
    )))
}

pub fn is_mutating(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

pub fn cookie_header(name: &str, value: &str, max_age: i64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}={value}; HttpOnly; SameSite=Strict; Path=/admin; Max-Age={max_age}{secure}")
}

pub fn clear_cookie_header(name: &str, secure: bool) -> String {
    cookie_header(name, "", 0, secure)
}

pub fn request_is_https(parts: &Parts) -> bool {
    forwarded_proto(parts) == Some("https") || parts.uri.scheme_str() == Some("https")
}

pub fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let header = headers.get(header::COOKIE)?.to_str().ok()?;
    let prefix = format!("{name}=");
    header.split(';').find_map(|part| {
        let part = part.trim();
        part.strip_prefix(&prefix).map(str::trim)
    })
}

fn admin_unauthorized(parts: &Parts) -> Response {
    let from_console = parts
        .headers
        .get("x-kotoyose-admin")
        .and_then(|value| value.to_str().ok())
        == Some("1")
        || parts.headers.get(header::COOKIE).is_some();
    let mut response = json_error(StatusCode::UNAUTHORIZED, "Authentication required");
    if !from_console {
        response.headers_mut().insert(
            WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Basic realm=\"kotoyose-admin\""),
        );
    }
    response
}

pub(crate) fn api_key_unauthorized() -> Response {
    let mut response = json_error(StatusCode::UNAUTHORIZED, "Invalid or missing API key");
    response
        .headers_mut()
        .insert(WWW_AUTHENTICATE, header::HeaderValue::from_static("Bearer"));
    response
}

pub fn json_error(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

fn basic_credentials(headers: &HeaderMap) -> Option<(String, String)> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let encoded = value
        .strip_prefix("Basic ")
        .or_else(|| value.strip_prefix("basic "))?;
    let bytes = STANDARD.decode(encoded.trim()).ok()?;
    let decoded = String::from_utf8(bytes).ok()?;
    let (user, password) = decoded.split_once(':')?;
    Some((user.to_owned(), password.to_owned()))
}

pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

fn forwarded_proto(parts: &Parts) -> Option<&str> {
    let value = parts.headers.get("x-forwarded-proto")?.to_str().ok()?;
    let proto = value.split(',').next()?.trim();
    matches!(proto, "http" | "https").then_some(proto)
}

fn request_origin(parts: &Parts) -> Option<(String, String, u16)> {
    let scheme = forwarded_proto(parts)
        .map(str::to_owned)
        .unwrap_or_else(|| parts.uri.scheme_str().unwrap_or("http").to_owned());
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            parts
                .uri
                .authority()
                .map(|authority| authority.as_str().to_owned())
        })?;
    origin_tuple(&format!("{scheme}://{host}"))
}

fn origin_tuple(raw: &str) -> Option<(String, String, u16)> {
    let raw = raw.trim();
    let (scheme, rest) = if let Some(rest) = raw.strip_prefix("https://") {
        ("https", rest)
    } else {
        let rest = raw.strip_prefix("http://")?;
        ("http", rest)
    };
    if rest.contains('@') {
        return None;
    }
    let hostport = rest.split(['/', '?', '#']).next().unwrap_or("");
    if hostport.is_empty() {
        return None;
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = split_host_port(hostport, default_port)?;
    Some((scheme.to_owned(), host, port))
}

fn split_host_port(hostport: &str, default_port: u16) -> Option<(String, u16)> {
    if let Some(rest) = hostport.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        let port = if let Some(port) = after.strip_prefix(':') {
            port.parse().ok()?
        } else if after.is_empty() {
            default_port
        } else {
            return None;
        };
        return Some((host.to_ascii_lowercase(), port));
    }
    if let Some((host, port)) = hostport.rsplit_once(':')
        && !host.is_empty()
        && !port.is_empty()
        && port.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some((host.to_ascii_lowercase(), port.parse().ok()?));
    }
    if hostport.is_empty() {
        return None;
    }
    Some((hostport.to_ascii_lowercase(), default_port))
}

fn fail(response: Response) -> Box<Response> {
    Box::new(response)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let (compared, mismatched) = if left.len() == right.len() {
        (right, false)
    } else {
        (left, true)
    };
    bool::from(left.ct_eq(compared)) && !mismatched
}
