//! MCP 設定の秘密値の扱いと接続確認。
//!
//! headers / env の値は「直接値」か、値全体が `secret:NAME` の Secrets 参照のどちらか。
//! `Bearer secret:NAME` のような部分参照は解決しない (値全体の参照だけを解決する)。
use crate::{error::AppError, state::AppState};
use axum::http::StatusCode;
use kotoyose_domain::McpServer;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// UI が値の代わりに受け取る伏せ字。PUT で同じ値を送ると保存済みの値を保持する。
pub(crate) const MASK: &str = "***";
/// 接続確認全体の時間上限。
pub(crate) const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const PROTOCOL_VERSION: &str = "2025-06-18";
const MAX_TOOLS_LISTED: usize = 50;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// headers / env のキーと値。stdio は env、http / sse は headers。
pub(crate) fn values(server: &McpServer) -> (&'static str, &BTreeMap<String, String>) {
    match server {
        McpServer::Stdio { env, .. } => ("env", env),
        McpServer::Http { headers, .. } | McpServer::Sse { headers, .. } => ("headers", headers),
    }
}

pub(crate) fn values_mut(server: &mut McpServer) -> &mut BTreeMap<String, String> {
    match server {
        McpServer::Stdio { env, .. } => env,
        McpServer::Http { headers, .. } | McpServer::Sse { headers, .. } => headers,
    }
}

/// 値全体が `secret:NAME` なら NAME を返す。
pub(crate) fn secret_reference(value: &str) -> Option<&str> {
    value.strip_prefix("secret:").map(str::trim)
}

/// 秘密値らしい env のキー。stdio の env は名前で判断し、headers は常に伏せる。
fn sensitive_env_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["key", "token", "secret", "password", "auth", "credential"]
        .iter()
        .any(|part| key.contains(part))
}

fn masks(kind: &str, key: &str, value: &str) -> bool {
    !value.is_empty()
        && secret_reference(value).is_none()
        && (kind == "headers" || sensitive_env_key(key))
}

/// 管理 API 向けに MCP 定義を伏せる。http / sse の headers の直接値はすべて、
/// stdio の env は秘密値らしいキーの直接値を `***` にする。`secret:` 参照はそのまま返す。
pub(crate) fn masked_mcps(mcps: &BTreeMap<String, McpServer>) -> Value {
    let mut out = Map::new();
    for (name, server) in mcps {
        let mut server = server.clone();
        let (kind, _) = values(&server);
        for (key, value) in values_mut(&mut server).iter_mut() {
            if masks(kind, key, value) {
                *value = MASK.into();
            }
        }
        out.insert(
            name.clone(),
            serde_json::to_value(&server).unwrap_or(Value::Null),
        );
    }
    Value::Object(out)
}

/// headers / env の各値の種別。値そのものは含めない。
///
/// `{name: {"env"|"headers": {KEY: {kind:"direct"|"secret", secret?:NAME, set:bool, masked:bool}}}}`
pub(crate) fn value_views(mcps: &BTreeMap<String, McpServer>) -> Value {
    let mut out = Map::new();
    for (name, server) in mcps {
        let (kind, map) = values(server);
        let mut fields = Map::new();
        for (key, value) in map {
            let view = match secret_reference(value) {
                Some(secret) => {
                    json!({"kind":"secret","secret":secret,"set":!secret.is_empty(),"masked":false})
                }
                None => {
                    json!({"kind":"direct","set":!value.is_empty(),"masked":masks(kind, key, value)})
                }
            };
            fields.insert(key.clone(), view);
        }
        out.insert(name.clone(), json!({ kind: fields }));
    }
    Value::Object(out)
}

/// 参照されている Secrets 名 (重複なし)。
pub(crate) fn secret_references(server: &McpServer) -> BTreeSet<String> {
    values(server)
        .1
        .values()
        .filter_map(|v| secret_reference(v))
        .map(str::to_owned)
        .collect()
}

/// `secret:NAME` を Secrets から解決した値へ置き換え、解決した値を返す (出力の秘匿対象に加える)。
/// 参照先がない、または Secrets が未設定の場合は失敗にする。
pub(crate) async fn resolve_secrets(
    state: &AppState,
    mcp: &str,
    server: &mut McpServer,
) -> Result<Vec<String>, AppError> {
    let names = secret_references(server);
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let guard = state.secrets.read().await;
    let store = guard.as_ref().ok_or_else(|| {
        AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("MCP '{mcp}' references secrets but the secret store is not configured"),
        )
    })?;
    let mut resolved = BTreeMap::new();
    for name in names {
        let value = store
            .get_async(&name)
            .await
            .map_err(|_| {
                AppError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("MCP '{mcp}' secret '{name}' could not be read"),
                )
            })?
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                AppError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("MCP '{mcp}' references missing secret '{name}'"),
                )
            })?;
        resolved.insert(name, value);
    }
    for value in values_mut(server).values_mut() {
        if let Some(name) = secret_reference(value).map(str::to_owned) {
            *value = resolved[&name].clone();
        }
    }
    Ok(resolved.into_values().collect())
}

/// 複数の MCP をまとめて解決する。戻り値は出力の秘匿対象。
pub(crate) async fn resolve_all(
    state: &AppState,
    mcps: &mut BTreeMap<String, McpServer>,
) -> Result<Vec<String>, AppError> {
    let mut secrets = Vec::new();
    for (name, server) in mcps.iter_mut() {
        secrets.extend(resolve_secrets(state, name, server).await?);
    }
    Ok(secrets)
}

/// move-secrets で使う Secrets 名の基底。`mcp-<name>-<key-slug>`。
pub(crate) fn secret_name_base(mcp: &str, key: &str) -> String {
    let mut slug = String::new();
    for c in key.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "value" } else { slug };
    let mut name = format!("mcp-{mcp}-{slug}");
    name.truncate(120);
    name
}

// ---------------------------------------------------------------------------
// 接続確認

/// 接続確認の結果。秘密値は含めない。
pub(crate) async fn check(server: &McpServer, secrets: &[String]) -> Value {
    let transport = match server {
        McpServer::Stdio { .. } => "stdio",
        McpServer::Http { .. } => "http",
        McpServer::Sse { .. } => "sse",
    };
    let outcome = tokio::time::timeout(CHECK_TIMEOUT, async {
        match server {
            McpServer::Stdio { command, args, env } => {
                let mut connection = StdioRpc::spawn(command, args, env).await?;
                let result = handshake(&mut connection).await;
                connection.shutdown().await;
                result
            }
            McpServer::Http { url, headers } => {
                let mut connection = HttpRpc::new(url, headers)?;
                handshake(&mut connection).await
            }
            McpServer::Sse { url, headers } => {
                let mut connection = LegacySseRpc::connect(url, headers).await?;
                handshake(&mut connection).await
            }
        }
    })
    .await
    .unwrap_or_else(|_| Err(format!("timed out after {}s", CHECK_TIMEOUT.as_secs())));
    match outcome {
        Ok((init, tools)) => {
            let mut result = json!({
                "ok": true,
                "transport": transport,
                "tool_count": tools.len(),
                "tools": tools.iter().take(MAX_TOOLS_LISTED).collect::<Vec<_>>(),
            });
            if let Some(info) = init.get("serverInfo").filter(|v| v.is_object()) {
                result["server_info"] =
                    json!({"name": info.get("name"), "version": info.get("version")});
            }
            if let Some(version) = init.get("protocolVersion").and_then(Value::as_str) {
                result["protocol_version"] = json!(version);
            }
            kotoyose_runtime::redact::redact_check_value(&mut result, secrets);
            result
        }
        Err(error) => json!({
            "ok": false,
            "transport": transport,
            "tool_count": 0,
            "tools": [],
            "error": kotoyose_runtime::redact::redact_check(&error, secrets),
        }),
    }
}

/// 解決済み headers / env を使う前提の最小 JSON-RPC 経路。
trait Rpc {
    async fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value, String>;
    async fn notify(&mut self, method: &str) -> Result<(), String>;
}

async fn handshake<C: Rpc>(connection: &mut C) -> Result<(Value, Vec<String>), String> {
    let init = connection
        .request(
            1,
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "kotoyose", "version": env!("CARGO_PKG_VERSION")},
            }),
        )
        .await?;
    connection.notify("notifications/initialized").await?;
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    for id in 2..12 {
        let params = cursor
            .as_ref()
            .map(|c| json!({"cursor": c}))
            .unwrap_or_else(|| json!({}));
        let result = connection.request(id, "tools/list", params).await?;
        let page = result
            .get("tools")
            .and_then(Value::as_array)
            .ok_or("tools/list returned no tools array")?;
        tools.extend(
            page.iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str))
                .map(str::to_owned),
        );
        cursor = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok((init, tools))
}

fn request_body(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// 応答 message から id の一致する結果を取り出す。一致しなければ None。
fn match_response(message: &Value, id: u64, method: &str) -> Option<Result<Value, String>> {
    if let Some(items) = message.as_array() {
        return items.iter().find_map(|m| match_response(m, id, method));
    }
    if message.get("id").and_then(Value::as_u64) != Some(id) || message.get("method").is_some() {
        return None;
    }
    if let Some(error) = message.get("error") {
        let text = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Some(Err(format!("{method} failed: {text}")));
    }
    Some(Ok(message.get("result").cloned().unwrap_or(Value::Null)))
}

struct StdioRpc {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    output: tokio::io::BufReader<tokio::io::Take<tokio::process::ChildStdout>>,
    bytes_read: usize,
    group: Option<u32>,
    workdir: std::path::PathBuf,
}

impl StdioRpc {
    async fn spawn(
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        use tokio::io::AsyncReadExt;
        let workdir =
            std::env::temp_dir().join(format!("kotoyose-mcp-check-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&workdir)
            .map_err(|_| "cannot create a working directory".to_owned())?;
        let mut cmd = tokio::process::Command::new(command);
        cmd.env_clear();
        for name in ["PATH", "HOME", "LANG", "LC_ALL", "TMPDIR", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        #[cfg(windows)]
        for name in ["SystemRoot", "ComSpec", "PATHEXT"] {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        #[cfg(unix)]
        cmd.process_group(0);
        let spawned = cmd
            .args(args)
            .envs(env)
            .current_dir(&workdir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&workdir);
                return Err(format!("cannot start the command: {}", error.kind()));
            }
        };
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        Ok(Self {
            group: child.id(),
            child,
            stdin,
            output: tokio::io::BufReader::new(stdout.take(MAX_RESPONSE_BYTES as u64 + 1)),
            bytes_read: 0,
            workdir,
        })
    }

    async fn send(&mut self, message: &Value) -> Result<(), String> {
        use tokio::io::AsyncWriteExt;
        let mut line = message.to_string();
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|_| "the server closed its input".to_owned())?;
        self.stdin
            .flush()
            .await
            .map_err(|_| "the server closed its input".to_owned())
    }

    async fn shutdown(mut self) {
        kotoyose_runtime::isolation::kill_tree(self.group.take());
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
        let _ = tokio::fs::remove_dir_all(&self.workdir).await;
    }
}

impl Drop for StdioRpc {
    fn drop(&mut self) {
        kotoyose_runtime::isolation::kill_tree(self.group.take());
        // タイムアウトで future ごと破棄された場合も作業ディレクトリを残さない。
        let _ = std::fs::remove_dir_all(&self.workdir);
    }
}

impl Rpc for StdioRpc {
    async fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value, String> {
        self.send(&request_body(id, method, params)).await?;
        loop {
            use tokio::io::AsyncBufReadExt;
            let mut line = Vec::new();
            let count = self
                .output
                .read_until(b'\n', &mut line)
                .await
                .map_err(|_| "cannot read the server output".to_owned())?;
            self.bytes_read += count;
            if self.bytes_read > MAX_RESPONSE_BYTES || line.len() > MAX_RESPONSE_BYTES {
                return Err("server stdout exceeds MAX_RESPONSE_BYTES (4 MiB)".into());
            }
            if count == 0 {
                return Err("the server exited before responding".into());
            }
            let Ok(line) = std::str::from_utf8(&line) else {
                continue;
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if let Some(result) = match_response(&message, id, method) {
                return result;
            }
            // server からの要求には未対応として応答し、待ちを防ぐ。
            if message.get("method").is_some()
                && let Some(request_id) = message.get("id")
            {
                self.send(&json!({"jsonrpc":"2.0","id":request_id,"error":{"code":-32601,"message":"method not found"}}))
                    .await?;
            }
        }
    }
    async fn notify(&mut self, method: &str) -> Result<(), String> {
        self.send(&json!({"jsonrpc":"2.0","method":method})).await
    }
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| "cannot build the HTTP client".to_owned())
}

fn header_map(headers: &BTreeMap<String, String>) -> Result<reqwest::header::HeaderMap, String> {
    let mut map = reqwest::header::HeaderMap::new();
    for (key, value) in headers {
        let name = reqwest::header::HeaderName::from_bytes(key.as_bytes())
            .map_err(|_| format!("invalid header name '{key}'"))?;
        let value = reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| format!("invalid value for header '{key}'"))?;
        map.insert(name, value);
    }
    Ok(map)
}

fn http_error(error: reqwest::Error) -> String {
    let error = error.without_url();
    if error.is_connect() {
        "connection failed".into()
    } else if error.is_timeout() {
        "request timed out".into()
    } else {
        format!("request failed: {error}")
    }
}

fn status_error(status: reqwest::StatusCode) -> String {
    format!(
        "HTTP {} {}",
        status.as_u16(),
        status.canonical_reason().unwrap_or("")
    )
    .trim_end()
    .to_owned()
}

/// `text/event-stream` を最小限に解釈する。`\r` は捨て、空行で 1 イベントとする。
struct SseReader {
    response: reqwest::Response,
    buffer: Vec<u8>,
}

impl SseReader {
    fn new(response: reqwest::Response) -> Self {
        Self {
            response,
            buffer: Vec::new(),
        }
    }
    async fn next_event(&mut self) -> Result<Option<(String, String)>, String> {
        loop {
            if let Some(end) = self.buffer.windows(2).position(|b| b == b"\n\n") {
                let bytes: Vec<_> = self.buffer.drain(..end + 2).collect();
                let block = std::str::from_utf8(&bytes)
                    .map_err(|_| "event stream is not UTF-8".to_owned())?;
                let mut event = String::from("message");
                let mut data = Vec::new();
                for line in block.lines() {
                    if let Some(value) = line.strip_prefix("event:") {
                        event = value.trim().to_owned();
                    } else if let Some(value) = line.strip_prefix("data:") {
                        data.push(value.strip_prefix(' ').unwrap_or(value).to_owned());
                    }
                }
                if data.is_empty() {
                    continue;
                }
                return Ok(Some((event, data.join("\n"))));
            }
            let Some(chunk) = self.response.chunk().await.map_err(http_error)? else {
                return Ok(None);
            };
            self.buffer
                .extend(chunk.iter().copied().filter(|b| *b != b'\r'));
            if self.buffer.len() > MAX_RESPONSE_BYTES {
                return Err("event stream too large".into());
            }
        }
    }
    async fn wait_for(&mut self, id: u64, method: &str) -> Result<Value, String> {
        while let Some((_, data)) = self.next_event().await? {
            if let Ok(message) = serde_json::from_str::<Value>(&data)
                && let Some(result) = match_response(&message, id, method)
            {
                return result;
            }
        }
        Err(format!("the stream ended before the {method} response"))
    }
}

/// Streamable HTTP。`Mcp-Session-Id` を引き継ぎ、JSON と SSE の両方の応答を受ける。
struct HttpRpc {
    client: reqwest::Client,
    url: reqwest::Url,
    headers: reqwest::header::HeaderMap,
    session: Option<String>,
    protocol: Option<String>,
}

impl HttpRpc {
    fn new(url: &str, headers: &BTreeMap<String, String>) -> Result<Self, String> {
        Ok(Self {
            client: http_client()?,
            url: reqwest::Url::parse(url).map_err(|_| "invalid URL".to_owned())?,
            headers: header_map(headers)?,
            session: None,
            protocol: None,
        })
    }
    async fn post(&mut self, body: &Value) -> Result<reqwest::Response, String> {
        let mut request = self
            .client
            .post(self.url.clone())
            .headers(self.headers.clone())
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .json(body);
        if let Some(session) = &self.session {
            request = request.header("mcp-session-id", session);
        }
        if let Some(protocol) = &self.protocol {
            request = request.header("mcp-protocol-version", protocol);
        }
        let response = request.send().await.map_err(http_error)?;
        if let Some(session) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
        {
            self.session = Some(session.to_owned());
        }
        if !response.status().is_success() {
            return Err(status_error(response.status()));
        }
        Ok(response)
    }
}

impl Rpc for HttpRpc {
    async fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value, String> {
        let response = self.post(&request_body(id, method, params)).await?;
        let event_stream = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"));
        let result = if event_stream {
            SseReader::new(response).wait_for(id, method).await?
        } else {
            let mut response = response;
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(http_error)? {
                body.extend_from_slice(&chunk);
                if body.len() > MAX_RESPONSE_BYTES {
                    return Err("response too large".into());
                }
            }
            let message: Value = serde_json::from_slice(&body)
                .map_err(|_| format!("{method} returned an invalid JSON response"))?;
            match_response(&message, id, method)
                .ok_or_else(|| format!("{method} response did not match the request"))??
        };
        if method == "initialize" {
            self.protocol = result
                .get("protocolVersion")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        Ok(result)
    }
    async fn notify(&mut self, method: &str) -> Result<(), String> {
        self.post(&json!({"jsonrpc":"2.0","method":method}))
            .await
            .map(drop)
    }
}

/// 旧 HTTP+SSE transport。GET の event stream で `endpoint` を受け、POST の応答を同じ stream で待つ。
struct LegacySseRpc {
    client: reqwest::Client,
    headers: reqwest::header::HeaderMap,
    endpoint: reqwest::Url,
    events: SseReader,
}

impl LegacySseRpc {
    async fn connect(url: &str, headers: &BTreeMap<String, String>) -> Result<Self, String> {
        let client = http_client()?;
        let base = reqwest::Url::parse(url).map_err(|_| "invalid URL".to_owned())?;
        let headers = header_map(headers)?;
        let response = client
            .get(base.clone())
            .headers(headers.clone())
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .send()
            .await
            .map_err(http_error)?;
        if !response.status().is_success() {
            return Err(status_error(response.status()));
        }
        let mut events = SseReader::new(response);
        let endpoint = loop {
            match events.next_event().await? {
                Some((event, data)) if event == "endpoint" => break data,
                Some(_) => continue,
                None => return Err("the stream ended before the endpoint event".into()),
            }
        };
        let endpoint = base
            .join(endpoint.trim())
            .map_err(|_| "the server sent an invalid endpoint".to_owned())?;
        // 認証ヘッダーを別の origin へ送らない。
        if endpoint.origin() != base.origin() {
            return Err("the server sent an endpoint on a different origin".into());
        }
        Ok(Self {
            client,
            headers,
            endpoint,
            events,
        })
    }
    async fn post(&mut self, body: &Value) -> Result<(), String> {
        let response = self
            .client
            .post(self.endpoint.clone())
            .headers(self.headers.clone())
            .json(body)
            .send()
            .await
            .map_err(http_error)?;
        if !response.status().is_success() {
            return Err(status_error(response.status()));
        }
        Ok(())
    }
}

impl Rpc for LegacySseRpc {
    async fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value, String> {
        self.post(&request_body(id, method, params)).await?;
        self.events.wait_for(id, method).await
    }
    async fn notify(&mut self, method: &str) -> Result<(), String> {
        self.post(&json!({"jsonrpc":"2.0","method":method})).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_name_slugs_are_stable() {
        assert_eq!(
            secret_name_base("gh", "Authorization"),
            "mcp-gh-authorization"
        );
        assert_eq!(secret_name_base("gh", "X_API__Key"), "mcp-gh-x-api-key");
        assert_eq!(secret_name_base("gh", "--"), "mcp-gh-value");
        assert!(secret_name_base("gh", &"k".repeat(300)).len() <= 120);
    }

    #[test]
    fn masks_every_direct_header_and_sensitive_env() {
        let mut mcps = BTreeMap::new();
        mcps.insert(
            "remote".to_owned(),
            serde_json::from_value::<McpServer>(json!({"type":"http","url":"https://x.invalid","headers":{"X-Custom":"opaque","Authorization":"secret:gh","Empty":""}})).unwrap(),
        );
        mcps.insert(
            "local".to_owned(),
            serde_json::from_value::<McpServer>(json!({"type":"stdio","command":"x","env":{"API_KEY":"inline","MODE":"visible","REF":"secret:ref"}})).unwrap(),
        );
        let masked = masked_mcps(&mcps);
        assert_eq!(masked["remote"]["headers"]["X-Custom"], MASK);
        assert_eq!(masked["remote"]["headers"]["Authorization"], "secret:gh");
        assert_eq!(masked["remote"]["headers"]["Empty"], "");
        assert_eq!(masked["local"]["env"]["API_KEY"], MASK);
        assert_eq!(masked["local"]["env"]["MODE"], "visible");
        let views = value_views(&mcps);
        assert_eq!(
            views["remote"]["headers"]["X-Custom"],
            json!({"kind":"direct","set":true,"masked":true})
        );
        assert_eq!(
            views["remote"]["headers"]["Authorization"],
            json!({"kind":"secret","secret":"gh","set":true,"masked":false})
        );
        assert_eq!(views["remote"]["headers"]["Empty"]["set"], false);
        assert_eq!(views["local"]["env"]["MODE"]["masked"], false);
        assert!(!views.to_string().contains("opaque"));
        assert!(!views.to_string().contains("inline"));
    }

    #[test]
    fn responses_match_by_id_and_report_errors() {
        let ok = json!({"jsonrpc":"2.0","id":2,"result":{"tools":[]}});
        assert!(match_response(&ok, 1, "x").is_none());
        assert!(match_response(&ok, 2, "x").unwrap().is_ok());
        let batch = json!([{"jsonrpc":"2.0","method":"note"}, ok]);
        assert!(match_response(&batch, 2, "x").unwrap().is_ok());
        let error = json!({"jsonrpc":"2.0","id":1,"error":{"code":1,"message":"denied"}});
        assert_eq!(
            match_response(&error, 1, "initialize")
                .unwrap()
                .unwrap_err(),
            "initialize failed: denied"
        );
    }
}

#[cfg(test)]
mod check_regression_tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn stdio_check_inherits_only_allowed_environment_and_explicit_values() {
        use tokio::io::AsyncReadExt;
        for env in [
            BTreeMap::new(),
            BTreeMap::from([("CARGO_HOME".into(), "explicit".into())]),
        ] {
            let mut rpc = StdioRpc::spawn("env", &[], &env).await.unwrap();
            let mut output = String::new();
            rpc.output.read_to_string(&mut output).await.unwrap();
            let actual: BTreeMap<_, _> = output
                .lines()
                .filter_map(|line| line.split_once('='))
                .collect();
            for name in actual.keys() {
                assert!(
                    ["PATH", "HOME", "LANG", "LC_ALL", "TMPDIR", "TEMP", "TMP"].contains(name)
                        || env.contains_key(*name)
                );
            }
            assert_eq!(
                actual.get("CARGO_HOME").copied(),
                env.get("CARGO_HOME").map(String::as_str)
            );
            if let Ok(home) = std::env::var("HOME") {
                assert_eq!(actual.get("HOME").copied(), Some(home.as_str()));
            }
            rpc.shutdown().await;
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdio_bounds_both_single_lines_and_total_output() {
        for script in [
            "head -c 4194305 /dev/zero",
            "yes not-a-json-response-with-a-bounded-line",
        ] {
            let mut rpc = StdioRpc::spawn("sh", &["-c".into(), script.into()], &BTreeMap::new())
                .await
                .unwrap();
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                rpc.request(1, "initialize", json!({})),
            )
            .await
            .unwrap();
            assert!(result.unwrap_err().contains("MAX_RESPONSE_BYTES"));
            rpc.shutdown().await;
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn stdio_cleanup_kills_descendants_on_finish_and_cancellation() {
        use tokio::io::AsyncBufReadExt;
        for cancel in [false, true] {
            let mut rpc = StdioRpc::spawn(
                "sh",
                &["-c".into(), "sleep 60 & echo $!; wait".into()],
                &BTreeMap::new(),
            )
            .await
            .unwrap();
            let mut pid = String::new();
            rpc.output.read_line(&mut pid).await.unwrap();
            let pid: u32 = pid.trim().parse().unwrap();
            if cancel {
                assert!(
                    tokio::time::timeout(Duration::from_millis(30), async move {
                        let _ = rpc.request(1, "initialize", json!({})).await;
                    })
                    .await
                    .is_err()
                );
            } else {
                rpc.shutdown().await;
            }
            let mut running = true;
            for _ in 0..50 {
                running = std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| {
                    s.split_whitespace()
                        .nth(2)
                        .is_some_and(|state| state != "Z")
                });
                if !running {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!running, "grandchild {pid} survived");
        }
    }

    #[tokio::test]
    async fn sse_preserves_utf8_split_across_chunks() {
        use axum::{Router, body::Body, response::Response, routing::get};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new().route(
            "/",
            get(|| async {
                let text = "event: message\r\ndata: 日本語🍵\r\n\r\n";
                let chunks: Vec<_> = text
                    .as_bytes()
                    .iter()
                    .map(|b| Ok::<_, std::io::Error>(bytes::Bytes::copy_from_slice(&[*b])))
                    .collect();
                Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from_stream(futures_util::stream::iter(chunks)))
                    .unwrap()
            }),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let response = reqwest::get(format!("http://{address}/")).await.unwrap();
        let mut reader = SseReader::new(response);
        assert_eq!(
            reader.next_event().await.unwrap(),
            Some(("message".into(), "日本語🍵".into()))
        );
        server.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn check_masks_short_direct_and_resolved_values() {
        let script = r#"read line; printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"x","version":"ab"},"protocolVersion":"2025"}}'; read line; read line; printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"prefix-tiny"}]}}'"#;
        let server = McpServer::Stdio {
            command: "sh".into(),
            args: vec!["-c".into(), script.into()],
            env: BTreeMap::new(),
        };
        let result = check(&server, &["x".into(), "ab".into(), "tiny".into()]).await;
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(result["server_info"]["name"], "[REDACTED]");
        assert_eq!(result["server_info"]["version"], "[REDACTED]");
        assert_eq!(result["tools"][0], "prefix-[REDACTED]");
    }
}
