//! OpenAI Chat Completions のワイヤ型と、`TurnEvent` の SSE 投影。

use std::sync::LazyLock;

use base64::{Engine, engine::general_purpose::STANDARD};
use kotoyose_domain::{TurnEvent, approval::PresetId};
use regex::Regex;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

const MAX_IMAGE_DATA_BYTES: usize = 20 * 1024 * 1024;
const MAX_IMAGES_PER_MESSAGE: usize = 20;

static IMAGE_DATA_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^data:(image/(?:jpeg|png|gif|webp));base64,([A-Za-z0-9+/]+={0,2})$")
        .expect("image data url pattern")
});

fn default_chunk_object() -> String {
    "chat.completion.chunk".to_owned()
}

fn default_completion_object() -> String {
    "chat.completion".to_owned()
}

fn default_stop() -> String {
    "stop".to_owned()
}

fn default_list_object() -> String {
    "list".to_owned()
}

fn default_model_object() -> String {
    "model".to_owned()
}

/// `image_url.detail`。未指定はプロバイダの既定に任せる。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageDetail {
    Auto,
    Low,
    High,
}

/// HTTP(S) URL、または 20 MiB 以下の JPEG / PNG / GIF / WebP data URL。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImageUrl {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<ImageDetail>,
}

impl<'de> Deserialize<'de> for ImageUrl {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            url: String,
            #[serde(default)]
            detail: Option<ImageDetail>,
        }
        let raw = Raw::deserialize(deserializer)?;
        validate_image_url(&raw.url).map_err(D::Error::custom)?;
        Ok(Self {
            url: raw.url,
            detail: raw.detail,
        })
    }
}

/// 画像 URL の受理条件。http(s) はそのまま、data URL は MIME と長さと base64 を見る。
pub fn validate_image_url(url: &str) -> Result<(), String> {
    if url.starts_with("https://") || url.starts_with("http://") {
        return Ok(());
    }
    let Some(captures) = IMAGE_DATA_URL.captures(url) else {
        return Err(
            "image_url.url must be an http(s) URL or a base64 JPEG/PNG/GIF/WebP data URL"
                .to_owned(),
        );
    };
    let encoded = captures.get(2).expect("base64 group").as_str();
    if encoded.len() > 4 * MAX_IMAGE_DATA_BYTES.div_ceil(3) {
        return Err("image_url.url exceeds the 20 MiB image limit".to_owned());
    }
    let decoded = STANDARD
        .decode(encoded)
        .map_err(|_| "image_url.url contains invalid base64 data".to_owned())?;
    if decoded.len() > MAX_IMAGE_DATA_BYTES {
        return Err("image_url.url exceeds the 20 MiB image limit".to_owned());
    }
    Ok(())
}

/// テキストまたは画像。ファイル part は受理しない。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ContentPart {
    #[serde(rename = "text")]
    Text { text: String },
    #[serde(rename = "image_url")]
    ImageUrl { image_url: ImageUrl },
}

/// 文字列 content か、OpenAI の content parts。
///
/// `untagged` のまま失敗させると画像の検証エラーが消えるので、文字列と配列を分けて読む。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum MessageContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

impl<'de> Deserialize<'de> for MessageContent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if let Some(text) = value.as_str() {
            return Ok(Self::Text(text.to_owned()));
        }
        if value.is_array() {
            let parts = Vec::<ContentPart>::deserialize(value).map_err(D::Error::custom)?;
            return Ok(Self::Parts(parts));
        }
        Err(D::Error::custom(
            "content must be a string or a list of content parts",
        ))
    }
}

/// 1 メッセージ。画像は 20 枚まで。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: MessageContent,
}

impl<'de> Deserialize<'de> for ChatMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            role: String,
            content: MessageContent,
        }
        let raw = Raw::deserialize(deserializer)?;
        let images = match &raw.content {
            MessageContent::Text(_) => 0,
            MessageContent::Parts(parts) => parts
                .iter()
                .filter(|part| matches!(part, ContentPart::ImageUrl { .. }))
                .count(),
        };
        if images > MAX_IMAGES_PER_MESSAGE {
            return Err(D::Error::custom("content contains more than 20 images"));
        }
        Ok(Self {
            role: raw.role,
            content: raw.content,
        })
    }
}

/// ストリーム末尾に OpenAI 形式の使用量を要求するオプション。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamOptions {
    /// true の場合、完了後に choices が空の usage chunk を返す。
    #[serde(default)]
    pub include_usage: bool,
}

/// Chat Completions リクエスト。`stream` の省略は false。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatCompletionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewind: Option<Value>,
    pub model: String,
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub stream: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_options: Option<StreamOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
    /// Console が組み合わせを指定する項目。`/v1` では受け付けず、無視される。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<TurnSelection>,
}

/// Console のターンで選ぶ組み合わせ。model を指定すると place が必要になる。
/// `model` はモデル参照 (`<provider>/<model>`) か combo 名。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnSelection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<PresetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// 実行に使う接続の名前。モデルを受け付け、選んだ place で動くものに限る。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
}

impl From<kotoyose_domain::delegation::ComposeRequest> for TurnSelection {
    fn from(request: kotoyose_domain::delegation::ComposeRequest) -> Self {
        Self {
            model: Some(request.model),
            effort: request.effort,
            toolset: request.toolset,
            place: request.place,
            approval: request.approval,
            project: None,
            connection: None,
        }
    }
}

/// 非ストリームの choice。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatCompletionChoice {
    #[serde(default)]
    pub index: u32,
    pub message: ChatMessage,
    #[serde(default = "default_stop")]
    pub finish_reason: String,
}

/// OpenAI 互換の token 使用量。料金が無いときは `cost_usd` を出さない。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

/// 非ストリームの Chat Completions 応答。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatCompletionResponse {
    pub id: String,
    #[serde(default = "default_completion_object")]
    pub object: String,
    pub created: u64,
    pub model: String,
    pub choices: Vec<ChatCompletionChoice>,
    pub usage: Usage,
}

/// エラー本体。SSE では `code` と `message`、HTTP では `type` と `request_id` を使う。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorDetail {
    pub message: String,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub error_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// ドメインの `TurnEvent::Error` が持つ再試行可否。OpenAI のエラーには無い。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
}

/// `{"error": ...}` 形の失敗。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: ErrorDetail,
}

/// ストリームの delta。空オブジェクトは終端 chunk。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionChunkDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

/// ストリームの 1 choice。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionChunkChoice {
    #[serde(default)]
    pub index: u32,
    pub delta: ChatCompletionChunkDelta,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
}

/// `chat.completion.chunk`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionChunk {
    pub id: String,
    #[serde(default = "default_chunk_object")]
    pub object: String,
    pub created: u64,
    pub model: String,
    pub choices: Vec<ChatCompletionChunkChoice>,
}

/// `/v1/models` の 1 行。未知のフィールドは捨てる。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default = "default_model_object")]
    pub object: String,
    #[serde(default)]
    pub owned_by: String,
}

/// `/v1/models` の一覧。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelListResponse {
    #[serde(default = "default_list_object")]
    pub object: String,
    pub data: Vec<ModelInfo>,
}

/// `data: {json}\n\n`。JSON は空白なし。
pub fn sse_data_line(value: &impl Serialize) -> String {
    let json = serde_json::to_string(value).expect("sse payload must be finite json");
    format!("data: {json}\n\n")
}

/// `TurnEvent` を 1 つ以上の SSE レコードにする。
///
/// テキストは OpenAI chunk、道具と許可と子エージェントは `kotoyose.event`。
/// `Done` は finish chunk のあとに `data: [DONE]` を続ける。
pub fn turn_event_to_sse(
    chunk_id: &str,
    created: u64,
    model: &str,
    event: &TurnEvent,
) -> Option<String> {
    let payload = match event {
        TurnEvent::TextDelta { text, .. } => {
            return Some(sse_data_line(&chunk(
                chunk_id,
                created,
                model,
                Some(text),
                None,
            )));
        }
        TurnEvent::ThinkingDelta { text } => json!({
            "object": "kotoyose.event",
            "kind": "thinking_delta",
            "text": text,
        }),
        TurnEvent::ToolCall {
            id,
            name,
            kind,
            title,
            status,
            input,
        } => {
            let mut frame = json!({
                "object": "kotoyose.event",
                "kind": "tool_call",
                "id": id,
                "name": name,
                "tool_kind": kind,
                "title": title,
                "status": status,
            });
            if let Some(input) = input {
                frame["input"] = json!(input);
            }
            frame
        }
        TurnEvent::ToolResult {
            id,
            is_error,
            summary,
            output,
        } => {
            let mut frame = json!({
                "object": "kotoyose.event",
                "kind": "tool_call_update",
                "id": id,
                "is_error": is_error,
                "summary": summary,
            });
            if let Some(output) = output {
                frame["output"] = json!(output);
            }
            frame
        }
        TurnEvent::PermissionRequest {
            request_id,
            tool_call_id,
            title,
            tool_kind,
        } => json!({
            "object": "kotoyose.event",
            "kind": "permission_request",
            "request_id": request_id,
            "tool_call_id": tool_call_id,
            "title": title,
            "tool_kind": tool_kind,
            "options": ["allow_once", "reject_once"],
        }),
        TurnEvent::SubagentProgress {
            id,
            alias,
            status,
            summary,
            conversation_key,
            compose,
            mode,
        } => {
            let mut frame = json!({
                "object": "kotoyose.event",
                "kind": "subagent_progress",
                "id": id,
                "alias": alias,
                "status": status,
                "summary": summary,
            });
            // 付かない進捗は従来のフレームのまま出す。
            if let Some(mode) = mode {
                frame["mode"] = json!(mode);
            }
            if let Some(key) = conversation_key {
                frame["conversation_key"] = json!(key);
            }
            if let Some(compose) = compose {
                frame["compose"] = json!(compose);
            }
            frame
        }
        TurnEvent::RunTarget {
            model_ref,
            connection,
            combo,
        } => json!({
            "object": "kotoyose.event",
            "kind": "run_target",
            "model_ref": model_ref,
            "connection": connection,
            "combo": combo,
        }),
        TurnEvent::Usage {
            prompt_tokens,
            completion_tokens,
            cache_read_tokens,
            input_includes_cache,
            cache_read_unknown,
            cache_write_tokens,
            cost_usd,
            context_tokens,
            context_window,
        } => {
            let mut frame = json!({
                "object": "kotoyose.event",
                "kind": "usage",
                "prompt_tokens": prompt_tokens,
                "completion_tokens": completion_tokens,
                "cache_read_tokens": cache_read_tokens,
                "cache_write_tokens": cache_write_tokens,
                "cost_usd": cost_usd,
            });
            if *cache_read_unknown {
                frame["cache_read_unknown"] = json!(true);
            }
            if *input_includes_cache {
                frame["input_includes_cache"] = json!(true);
            }
            if let Some(context_tokens) = context_tokens {
                frame["context_tokens"] = json!(context_tokens);
            }
            if let Some(context_window) = context_window {
                frame["context_window"] = json!(context_window);
            }
            frame
        }
        TurnEvent::Done { finish_reason, .. } => {
            let finish = sse_data_line(&chunk(chunk_id, created, model, None, Some(finish_reason)));
            return Some(format!("{finish}data: [DONE]\n\n"));
        }
        TurnEvent::Error {
            code,
            message,
            retryable,
        } => {
            return Some(sse_data_line(&ErrorResponse {
                error: ErrorDetail {
                    message: message.clone(),
                    error_type: None,
                    code: Some(code.clone()),
                    request_id: None,
                    retryable: Some(*retryable),
                },
            }));
        }
    };
    Some(sse_data_line(&payload))
}

fn chunk(
    id: &str,
    created: u64,
    model: &str,
    content: Option<&str>,
    finish_reason: Option<&str>,
) -> ChatCompletionChunk {
    ChatCompletionChunk {
        id: id.to_owned(),
        object: default_chunk_object(),
        created,
        model: model.to_owned(),
        choices: vec![ChatCompletionChunkChoice {
            index: 0,
            delta: ChatCompletionChunkDelta {
                role: None,
                content: content.map(str::to_owned),
            },
            finish_reason: finish_reason.map(str::to_owned),
        }],
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatHandoff {
    pub source_session: String,
    pub source_provider: Option<String>,
    pub source_runtime_session_id: Option<String>,
}
