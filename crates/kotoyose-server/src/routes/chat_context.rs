use super::{chat_headers::Delivery, chat_selection::Composition};
use crate::state::AppState;
use axum::http::HeaderMap;
use kotoyose_domain::{ClientPolicy, ConfigV2};
use kotoyose_protocol::ChatCompletionRequest;
use std::sync::Arc;

pub(super) struct ExecutionContext {
    pub state: Arc<AppState>,
    pub policy: Option<ClientPolicy>,
    pub owner: String,
    pub headers: HeaderMap,
    pub body: ChatCompletionRequest,
    pub delivery: Delivery,
    pub config: ConfigV2,
    pub names: Vec<String>,
    pub composition: Composition,
}

pub(super) fn extract_prompt_text(messages: &[kotoyose_protocol::ChatMessage]) -> String {
    let target = messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .or_else(|| messages.last());
    let Some(message) = target else {
        return String::new();
    };
    match &message.content {
        kotoyose_protocol::MessageContent::Text(text) => text.clone(),
        kotoyose_protocol::MessageContent::Parts(parts) => parts
            .iter()
            .filter_map(|part| match part {
                kotoyose_protocol::ContentPart::Text { text } => Some(text.as_str()),
                kotoyose_protocol::ContentPart::ImageUrl { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

pub(super) fn fallback_conversation(
    owner: &str,
    alias: &str,
    messages: &[kotoyose_protocol::ChatMessage],
) -> String {
    use sha2::{Digest, Sha256};
    if messages.len() >= 3
        && let Some(first) = messages.iter().find(|m| m.role == "user")
    {
        let text = extract_prompt_text(std::slice::from_ref(first));
        let input = serde_json::to_vec(&(owner, alias, text)).expect("conversation tuple");
        return format!("history-{}", &hex::encode(Sha256::digest(input))[..32]);
    }
    uuid::Uuid::new_v4().to_string()
}
