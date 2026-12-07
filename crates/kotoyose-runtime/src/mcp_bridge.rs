use std::{
    collections::BTreeMap,
    io::{Error, Result},
    sync::OnceLock,
};

use reqwest::{
    Client, Response, StatusCode, Url,
    header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

pub const URL_ENV: &str = "KOTOYOSE_MCP_BRIDGE_URL";
pub const HEADERS_ENV: &str = "KOTOYOSE_MCP_BRIDGE_HEADERS";

static COMMAND: OnceLock<Vec<String>> = OnceLock::new();

pub fn set_bridge_command(command: Vec<String>) -> std::result::Result<(), Vec<String>> {
    COMMAND.set(command)
}

pub fn bridge_command() -> Option<&'static [String]> {
    COMMAND.get().map(Vec::as_slice)
}

const SESSION_ID: &str = "mcp-session-id";

/// 環境変数で指定された HTTP MCP と標準入出力を中継する。
pub async fn run_from_env() -> Result<()> {
    let url = std::env::var(URL_ENV)
        .map_err(|_| Error::other("missing MCP bridge URL"))?
        .parse::<Url>()
        .map_err(|_| Error::other("invalid MCP bridge URL"))?;
    let headers =
        std::env::var(HEADERS_ENV).map_err(|_| Error::other("missing MCP bridge headers"))?;
    let headers: BTreeMap<String, String> =
        serde_json::from_str(&headers).map_err(|_| Error::other("invalid MCP bridge headers"))?;
    let mut request_headers = HeaderMap::new();
    for (name, value) in headers {
        let name =
            HeaderName::try_from(name).map_err(|_| Error::other("invalid MCP header name"))?;
        let mut value =
            HeaderValue::try_from(value).map_err(|_| Error::other("invalid MCP header value"))?;
        value.set_sensitive(true);
        request_headers.insert(name, value);
    }
    run(
        url,
        request_headers,
        BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
    )
    .await
}

async fn run(
    url: Url,
    mut headers: HeaderMap,
    input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> Result<()> {
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/json, text/event-stream"),
    );
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .map_err(|_| Error::other("could not create MCP bridge HTTP client"))?;
    let mut lines = input.lines();
    while let Some(line) = lines.next_line().await? {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            eprintln!("MCP bridge: invalid JSON input");
            continue;
        };
        let response = client
            .post(url.clone())
            .headers(headers.clone())
            .body(line)
            .send()
            .await;
        let result = match response {
            Ok(response) if response.status().is_success() => {
                if let Some(session) = response.headers().get(SESSION_ID) {
                    let mut session = session.clone();
                    session.set_sensitive(true);
                    headers.insert(SESSION_ID, session);
                }
                relay(response, &mut output).await
            }
            _ => Err(Error::other("MCP HTTP request failed")),
        };
        if result.is_err() {
            if let Some(id) = message.get("id") {
                write_line(
                    &mut output,
                    &json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": {"code": -32603, "message": "MCP bridge HTTP exchange failed"}
                    }),
                )
                .await?;
            } else {
                eprintln!("MCP bridge HTTP exchange failed");
            }
        }
    }
    Ok(())
}

async fn relay(mut response: Response, output: &mut (impl AsyncWrite + Unpin)) -> Result<()> {
    if response.status() == StatusCode::ACCEPTED {
        return Ok(());
    }
    let sse = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream"));
    if sse {
        let mut pending = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(Error::other)? {
            for part in chunk.split_inclusive(|&byte| byte == b'\n') {
                pending.extend_from_slice(part);
                if part.ends_with(b"\n") {
                    relay_data(&pending, output).await?;
                    pending.clear();
                }
            }
        }
        relay_data(&pending, output).await?;
    } else {
        let body = response.bytes().await.map_err(Error::other)?;
        if !body.iter().all(u8::is_ascii_whitespace) {
            write_line(output, &serde_json::from_slice(&body)?).await?;
        }
    }
    Ok(())
}

async fn relay_data(line: &[u8], output: &mut (impl AsyncWrite + Unpin)) -> Result<()> {
    if let Some(data) = line.strip_prefix(b"data:") {
        write_line(output, &serde_json::from_slice(data)?).await?;
    }
    Ok(())
}

async fn write_line(output: &mut (impl AsyncWrite + Unpin), value: &Value) -> std::io::Result<()> {
    let mut line = value.to_string();
    line.push('\n');
    output.write_all(line.as_bytes()).await?;
    output.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, response::IntoResponse, routing::post};

    #[tokio::test]
    async fn forwards_messages_and_session_until_stdin_eof() {
        async fn endpoint(headers: HeaderMap, Json(message): Json<Value>) -> impl IntoResponse {
            assert_eq!(headers["authorization"], "Bearer test-secret");
            assert_eq!(headers[CONTENT_TYPE], "application/json");
            assert_eq!(headers[ACCEPT], "application/json, text/event-stream");
            if message["method"] != "initialize" {
                assert_eq!(headers[SESSION_ID], "test-session");
            }
            match message["method"].as_str().unwrap() {
                "initialize" => (
                    [(SESSION_ID, "test-session")],
                    Json(json!({"jsonrpc": "2.0", "id": 1, "result": {}})),
                ).into_response(),
                "notification" => (StatusCode::ACCEPTED, "ignored").into_response(),
                "empty" => StatusCode::OK.into_response(),
                "stream" => (
                    [(CONTENT_TYPE, "text/event-stream; charset=utf-8")],
                    "event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"progress\"}\r\n\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}\n\n",
                ).into_response(),
                "fail" => (StatusCode::BAD_GATEWAY, "Bearer test-secret").into_response(),
                _ => unreachable!(),
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, Router::new().route("/mcp", post(endpoint)))
                .await
                .unwrap();
        });
        let headers = HeaderMap::from_iter([(
            reqwest::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer test-secret"),
        )]);
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notification\"}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"empty\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"stream\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":\"failed\",\"method\":\"fail\"}"
        );
        let mut output = Vec::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            run(url, headers, input.as_bytes(), &mut output),
        )
        .await
        .unwrap()
        .unwrap();
        server.abort();
        let lines: Vec<Value> = std::str::from_utf8(&output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            lines,
            [
                json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
                json!({"jsonrpc": "2.0", "method": "progress"}),
                json!({"jsonrpc": "2.0", "id": 2, "result": {}}),
                json!({"jsonrpc": "2.0", "id": "failed", "error": {
                    "code": -32603, "message": "MCP bridge HTTP exchange failed"
                }}),
            ]
        );
    }
}
