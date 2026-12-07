use crate::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use async_trait::async_trait;
use futures_util::StreamExt;
use kotoyose_domain::{AuthConfig, TurnEvent};
use serde_json::{Value, json};

/// OpenAI 互換 Chat Completions SSE 接続。
pub struct OpenAiDriver {
    auth: AuthConfig,
    client: reqwest::Client,
}
impl OpenAiDriver {
    /// 認証方式と既定の実行コマンドを設定する。秘密の解決は turn 入力を優先する。
    pub fn new(auth: AuthConfig) -> Self {
        Self {
            auth,
            client: reqwest::Client::new(),
        }
    }
}
#[async_trait]
impl AgentDriver for OpenAiDriver {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        let (base, key) = match &self.auth {
            AuthConfig::ApiKey { base_url, env, .. } => (
                base_url.as_deref().unwrap_or("https://api.openai.com/v1"),
                req.resolved_secret
                    .clone()
                    .or_else(|| env.as_ref().and_then(|e| std::env::var(e).ok())),
            ),
            AuthConfig::LocalLlm { base_url } => (base_url.as_str(), None),
            _ => return Err(RuntimeError::AuthenticationFailed),
        };
        if matches!(self.auth, AuthConfig::ApiKey { .. }) && key.is_none() {
            return Err(RuntimeError::AuthenticationFailed);
        }
        let mut messages = serde_json::to_value(&req.messages)?;
        if let Some(system) = req.system_prompt {
            messages
                .as_array_mut()
                .expect("messages array")
                .insert(0, json!({"role":"system","content":system}));
        }
        let mut body = json!({"model":req.model,"messages":messages,"stream":true,"stream_options":{"include_usage":true}});
        if let Some(effort) = req.reasoning_effort {
            body["reasoning_effort"] = json!(effort);
        }
        let limit = move || RuntimeError::ExecutionLimit {
            limit_seconds: req.timeout_seconds,
        };
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_secs(req.timeout_seconds);
        let mut request = self
            .client
            .post(format!("{}/chat/completions", base.trim_end_matches('/')))
            .json(&body);
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        let response = tokio::time::timeout_at(deadline, request.send())
            .await
            .map_err(|_| limit())?
            .map_err(http_error)?;
        match response.status().as_u16() {
            200..=299 => {}
            401 | 403 => return Err(RuntimeError::AuthenticationFailed),
            429 => {
                return Err(RuntimeError::RateLimited {
                    message: "HTTP 429".into(),
                    retry_after_secs: response
                        .headers()
                        .get("retry-after")
                        .and_then(|h| h.to_str().ok())
                        .and_then(|s| s.parse().ok()),
                });
            }
            code => return Err(RuntimeError::ProviderError(format!("HTTP {code}"))),
        }
        Ok(Box::pin(async_stream::stream! {
            let mut chunks = response.bytes_stream();
            let mut buffer = Vec::new();
            let mut finish = "stop".to_owned();
            let mut done = false;
            loop {
                let chunk = match tokio::time::timeout_at(deadline, chunks.next()).await {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => break,
                    Err(_) => { yield limit().event(); return; }
                };
                let bytes = match chunk {
                    Ok(bytes) => bytes,
                    Err(error) => { yield http_error(error).event(); return; }
                };
                buffer.extend_from_slice(&bytes);
                if buffer.len() > 4 * 1024 * 1024 {
                    yield RuntimeError::ProtocolError("SSE line too large".into()).event();
                    return;
                }
                while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                    let line: Vec<_> = buffer.drain(..=pos).collect();
                    let line = match std::str::from_utf8(&line) {
                        Ok(line) => line.trim_end_matches(['\r', '\n']),
                        Err(_) => {
                            yield RuntimeError::ProtocolError("invalid SSE UTF-8".into()).event();
                            return;
                        }
                    };
                    let Some(data) = line.strip_prefix("data:") else { continue; };
                    let data = data.trim_start();
                    if data == "[DONE]" { done = true; break; }
                    let value: Value = match serde_json::from_str(data) {
                        Ok(value) => value,
                        Err(_) => {
                            yield RuntimeError::ProtocolError("invalid SSE JSON".into()).event();
                            return;
                        }
                    };
                    if value.get("error").is_some() {
                        yield RuntimeError::classify_provider(&value["error"]).event();
                        return;
                    }
                    if let Some(choices) = value["choices"].as_array() {
                        for choice in choices {
                            if let Some(text) = choice["delta"]["content"].as_str() {
                                yield TurnEvent::TextDelta { text: text.into(), block: None };
                            }
                            if let Some(reason) = choice["finish_reason"].as_str() {
                                finish = reason.into();
                            }
                        }
                    }
                    if value["usage"].is_object() {
                        let mut usage = super::usage(&value["usage"]);
                        if let TurnEvent::Usage { input_includes_cache, .. } = &mut usage {
                            *input_includes_cache = true;
                        }
                        yield usage;
                    }
                }
                if done { break; }
            }
            if done {
                yield TurnEvent::Done { runtime_session_id: None, finish_reason: finish };
            } else {
                yield RuntimeError::ProtocolError("missing SSE completion".into()).event();
            }
        }))
    }
}
fn http_error(error: reqwest::Error) -> RuntimeError {
    if error.is_timeout() {
        RuntimeError::Timeout
    } else {
        RuntimeError::ProviderError("HTTP transport failed".into())
    }
}
