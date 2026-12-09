//! 埋め込みコンソール。
//!
//! `rust-embed` のフォルダは `CARGO_MANIFEST_DIR`（クレートのルート）からの相対パスである。
//! ソースファイル起点の `../../../` ではリポジトリの外に出るため、
//! `../../assets/console` を埋め込む。

use std::sync::{Arc, LazyLock};

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION, SET_COOKIE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use http_body_util::BodyExt;
use rust_embed::Embed;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::auth::{
    RequireAdmin, SESSION_MAX_AGE, authenticate_admin, clear_cookie_header, cookie_header,
    cookie_value, enforce_csrf, json_error, request_is_https,
};
use crate::state::AppState;

#[derive(Embed)]
#[folder = "../../assets/console"]
#[exclude = "*.test.mjs"]
struct ConsoleAssets;

static CONSOLE_VERSION: LazyLock<String> = LazyLock::new(|| {
    let mut paths: Vec<String> = ConsoleAssets::iter()
        .map(|path| path.into_owned())
        .collect();
    paths.sort();
    let mut digest = Sha256::new();
    for path in paths {
        digest.update(path.as_bytes());
        if let Some(file) = ConsoleAssets::get(&path) {
            digest.update(file.data.as_ref());
        }
    }
    hex::encode(digest.finalize()).chars().take(12).collect()
});

/// コンソール全ファイルから決まる URL 用ハッシュ。プロセス中は変わらない。
pub fn console_version() -> &'static str {
    CONSOLE_VERSION.as_str()
}

fn asset_base() -> String {
    format!("/admin/ui/console/{}", console_version())
}

#[derive(Debug, Deserialize)]
pub(crate) struct LoginQuery {
    next: Option<String>,
}

pub async fn login_page(
    State(state): State<Arc<AppState>>,
    Query(query): Query<LoginQuery>,
) -> Response {
    html_page(
        StatusCode::OK,
        render_login(
            &sanitize_next(query.next.as_deref()),
            None,
            "",
            state.auth.auth_disabled(),
        ),
    )
}

pub async fn login_css() -> Response {
    match bundled_console_css() {
        Some(css) => asset_response(css.as_bytes(), "text/css"),
        None => json_error(StatusCode::NOT_FOUND, "asset not found"),
    }
}

/// ログイン画面のファビコン。認証前に読まれるため、版付き URL の外で配る。
pub async fn login_favicon() -> Response {
    match ConsoleAssets::get("brand/kotoyose.svg") {
        Some(file) => asset_response(&file.data, "image/svg+xml"),
        None => json_error(StatusCode::NOT_FOUND, "asset not found"),
    }
}

/// `console.css` の `@import url("...");` 行を参照先の本文で置き換えた 1 ファイル。
///
/// ログイン画面は認証前に読まれ、`css/` 配下の個別ファイルは認証付きの版付き URL でしか配信しないため、
/// 取り込み先を展開して返す。取り込みは 1 段だけで、許可されないパスや欠けたファイルがあれば `None`。
fn bundled_console_css() -> Option<String> {
    let entry = ConsoleAssets::get("console.css")?;
    let entry = String::from_utf8_lossy(&entry.data).into_owned();
    let mut bundle = String::with_capacity(entry.len());
    for line in entry.lines() {
        match css_import_target(line) {
            Some(path) if asset_path_allowed(path) => {
                let file = ConsoleAssets::get(path)?;
                bundle.push_str(&String::from_utf8_lossy(&file.data));
            }
            Some(_) => return None,
            None => bundle.push_str(line),
        }
        bundle.push('\n');
    }
    Some(bundle)
}

fn css_import_target(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix("@import url(\"")?
        .strip_suffix("\");")
}

pub async fn login_submit(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let secure = request_is_https(&parts);
    let bytes = match body.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => return json_error(StatusCode::BAD_REQUEST, "Invalid request body."),
    };
    let content_type = parts
        .headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let wants_json = content_type == "application/json";
    let form = if wants_json {
        match parse_json_login(&bytes) {
            Ok(form) => form,
            Err(response) => return *response,
        }
    } else if content_type == "application/x-www-form-urlencoded" {
        parse_form(&String::from_utf8_lossy(&bytes))
    } else if content_type.is_empty() {
        LoginForm::default()
    } else {
        return json_error(StatusCode::BAD_REQUEST, "Invalid request body.");
    };
    let next = sanitize_next(form.next.as_deref());
    if state.auth.auth_disabled() {
        return login_failure(
            wants_json,
            StatusCode::UNAUTHORIZED,
            "Authentication is disabled (KOTOYOSE_TOKEN is unset).",
            &next,
            &form.username,
            true,
        );
    }
    if !state.auth.verify_password(&form.username, &form.password) {
        return login_failure(
            wants_json,
            StatusCode::UNAUTHORIZED,
            "Invalid username or password.",
            &next,
            &form.username,
            false,
        );
    }
    let (session_id, expires_at) = match state.admin_sessions.create(&state.auth.basic_user) {
        Ok(created) => created,
        Err(response) => return *response,
    };
    let cookie = cookie_header(
        &state.auth.cookie_name,
        &session_id,
        SESSION_MAX_AGE,
        secure,
    );
    let mut response = if wants_json {
        json_response(
            StatusCode::OK,
            json!({
                "user": state.auth.basic_user,
                "expires_at": expires_at.to_rfc3339(),
                "next": next,
            }),
        )
    } else {
        redirect(StatusCode::SEE_OTHER, &next)
    };
    insert_header(&mut response, SET_COOKIE, &cookie);
    insert_header(&mut response, CACHE_CONTROL, "no-store");
    response
}

pub async fn logout(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    let secure = request_is_https(&parts);
    if let Some(id) = cookie_value(&parts.headers, &state.auth.cookie_name) {
        match state.admin_sessions.verify(id) {
            Ok(Some(_)) => {
                if let Err(response) = enforce_csrf(&parts) {
                    return *response;
                }
                if let Err(response) = state.admin_sessions.delete(id) {
                    return *response;
                }
            }
            Ok(None) => {}
            Err(response) => return *response,
        }
    }
    let mut response = json_response(StatusCode::OK, json!({ "status": "ok" }));
    insert_header(
        &mut response,
        SET_COOKIE,
        &clear_cookie_header(&state.auth.cookie_name, secure),
    );
    insert_header(&mut response, CACHE_CONTROL, "no-store");
    response
}

pub async fn session_info(RequireAdmin(principal): RequireAdmin) -> Response {
    let mut response = json_response(
        StatusCode::OK,
        json!({
            "user": principal.user,
            "expires_at": principal.expires_at.map(|time| time.to_rfc3339()),
            "auth": principal.scheme,
        }),
    );
    insert_header(&mut response, CACHE_CONTROL, "no-store");
    response
}

pub async fn admin_ui(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    if authenticate_admin(&parts, &state).is_err() {
        let mut next = parts.uri.path().to_owned();
        if let Some(query) = parts.uri.query() {
            next.push('?');
            next.push_str(query);
        }
        let location = format!(
            "/admin/login?next={}",
            percent_encode(&sanitize_next(Some(&next)))
        );
        return redirect(StatusCode::FOUND, &location);
    }
    let Some(file) = ConsoleAssets::get("index.html") else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "console index missing");
    };
    let html = String::from_utf8_lossy(&file.data).replace("__ASSET_BASE__", &asset_base());
    let mut response = Response::new(Body::from(html));
    *response.status_mut() = StatusCode::OK;
    insert_header(&mut response, CONTENT_TYPE, "text/html; charset=utf-8");
    insert_header(&mut response, CACHE_CONTROL, "no-cache");
    response
}

pub async fn console_asset(
    _principal: RequireAdmin,
    Path((version, path)): Path<(String, String)>,
) -> Response {
    if version != console_version() {
        return json_error(StatusCode::NOT_FOUND, "asset version not found");
    }
    if !asset_path_allowed(&path) {
        return json_error(StatusCode::NOT_FOUND, "asset not found");
    }
    let Some(file) = ConsoleAssets::get(&path) else {
        return json_error(StatusCode::NOT_FOUND, "asset not found");
    };
    asset_response(file.data.as_ref(), content_type(&path))
}

#[derive(Default)]
struct LoginForm {
    username: String,
    password: String,
    next: Option<String>,
}

fn parse_json_login(bytes: &[u8]) -> Result<LoginForm, Box<Response>> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| Box::new(json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload.")))?;
    let Some(object) = value.as_object() else {
        return Err(Box::new(json_error(
            StatusCode::BAD_REQUEST,
            "Invalid JSON payload.",
        )));
    };
    Ok(LoginForm {
        username: object
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        password: object
            .get("password")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        next: object
            .get("next")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn parse_form(body: &str) -> LoginForm {
    let mut form = LoginForm::default();
    for pair in body.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match percent_decode(key).as_str() {
            "username" => form.username = percent_decode(value),
            "password" => form.password = percent_decode(value),
            "next" => form.next = Some(percent_decode(value)),
            _ => {}
        }
    }
    form
}

fn render_login(next: &str, error: Option<&str>, username: &str, auth_disabled: bool) -> String {
    let template = ConsoleAssets::get("login.html")
        .map(|file| String::from_utf8_lossy(&file.data).into_owned())
        .unwrap_or_else(|| "<p>Sign in</p>".into());
    let error_html = error
        .map(|message| {
            format!(
                r#"<p class="error" role="alert">{}</p>"#,
                html_escape(message)
            )
        })
        .unwrap_or_default();
    let notice = if auth_disabled {
        r#"<p class="hint">Authentication is disabled (KOTOYOSE_TOKEN is unset).</p>"#
    } else {
        ""
    };
    template
        .replace("__CONSOLE_VERSION__", console_version())
        .replace("__NEXT__", &html_escape(next))
        .replace("__USERNAME__", &html_escape(username))
        .replace("__ERROR__", &error_html)
        .replace("__NOTICE__", notice)
}

fn login_failure(
    wants_json: bool,
    status: StatusCode,
    message: &str,
    next: &str,
    username: &str,
    auth_disabled: bool,
) -> Response {
    let mut response = if wants_json {
        json_response(status, json!({ "detail": message }))
    } else {
        html_page(
            status,
            render_login(next, Some(message), username, auth_disabled),
        )
    };
    insert_header(&mut response, CACHE_CONTROL, "no-store");
    response
}

fn asset_path_allowed(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path == "index.html"
        || path == "login.html"
    {
        return false;
    }
    path.split('/')
        .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn content_type(path: &str) -> &'static str {
    if path.ends_with(".js") || path.ends_with(".mjs") {
        // mime_guess は text/javascript を返すことがある。コンソールとテストは application/javascript を期待する。
        "application/javascript"
    } else if path.ends_with(".css") {
        "text/css"
    } else {
        mime_guess::from_path(path)
            .first_raw()
            .unwrap_or("application/octet-stream")
    }
}

fn asset_response(bytes: &[u8], kind: &str) -> Response {
    let mut response = Response::new(Body::from(bytes.to_vec()));
    *response.status_mut() = StatusCode::OK;
    insert_header(&mut response, CONTENT_TYPE, kind);
    insert_header(
        &mut response,
        CACHE_CONTROL,
        "public, max-age=31536000, immutable",
    );
    response
}

fn html_page(status: StatusCode, html: String) -> Response {
    let mut response = Response::new(Body::from(html));
    *response.status_mut() = status;
    insert_header(&mut response, CONTENT_TYPE, "text/html; charset=utf-8");
    insert_header(&mut response, CACHE_CONTROL, "no-store");
    response
}

fn json_response(status: StatusCode, value: Value) -> Response {
    let mut response = Json(value).into_response();
    *response.status_mut() = status;
    response
}

fn redirect(status: StatusCode, location: &str) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    insert_header(&mut response, LOCATION, location);
    insert_header(&mut response, CACHE_CONTROL, "no-store");
    response
}

fn insert_header(response: &mut Response, name: axum::http::HeaderName, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        response.headers_mut().insert(name, value);
    }
}

/// 同一オリジンの相対パスだけを残す。スキーム付き URL と logout は `/admin/ui` に戻す。
pub fn sanitize_next(next: Option<&str>) -> String {
    let Some(next) = next else {
        return "/admin/ui".into();
    };
    if next.chars().any(char::is_control)
        || !next.starts_with('/')
        || next.starts_with("//")
        || next.starts_with("/\\")
        || next.contains('\\')
    {
        return "/admin/ui".into();
    }
    let path = next.split(['?', '#']).next().unwrap_or(next);
    if path.starts_with("/admin/logout") {
        return "/admin/ui".into();
    }
    next.to_owned()
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                let hex = &value[index + 1..index + 3];
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    out.push(byte);
                    index += 3;
                    continue;
                }
                out.push(b'%');
            }
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::{ConsoleAssets, bundled_console_css, content_type, css_import_target};

    #[test]
    fn test_files_are_not_embedded() {
        assert!(ConsoleAssets::get("index.html").is_some());
        assert!(ConsoleAssets::get("js/pages/providers/declaration-view.js").is_some());
        assert!(ConsoleAssets::get("js/pages/providers/declaration-view.test.mjs").is_none());
        assert!(ConsoleAssets::iter().all(|path| !path.ends_with(".test.mjs")));
    }

    #[test]
    fn console_css_imports_split_stylesheets() {
        let entry = ConsoleAssets::get("console.css").expect("console.css");
        let entry = String::from_utf8_lossy(&entry.data).into_owned();
        let imports: Vec<&str> = entry.lines().filter_map(css_import_target).collect();
        assert!(imports.contains(&"css/tokens.css"), "{imports:?}");
        for path in &imports {
            assert!(ConsoleAssets::get(path).is_some(), "missing {path}");
            assert_eq!(content_type(path), "text/css");
        }
    }

    #[test]
    fn login_stylesheet_is_self_contained() {
        let css = bundled_console_css().expect("bundle");
        assert!(!css.contains("@import"));
        assert!(css.contains("--accent:"));
        assert!(css.contains(".login-page"));
        assert!(css.contains(".card-head"));
    }
}
