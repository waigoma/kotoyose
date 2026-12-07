use super::{
    chat_delegation::TurnGrants, chat_headers::Delivery, chat_selection::Composition,
    chat_turn::TurnOrigin,
};
use crate::state::AppState;
use axum::http::HeaderMap;
use kotoyose_domain::{ClientPolicy, ConfigV2, approval::ToolClass};
use kotoyose_protocol::ChatCompletionRequest;
use std::{collections::BTreeSet, sync::Arc};

pub(super) struct ExecutionContext {
    pub default_timeout_seconds: Option<u64>,
    pub received_at: chrono::DateTime<chrono::Utc>,
    pub state: Arc<AppState>,
    pub policy: Option<ClientPolicy>,
    pub owner: String,
    pub headers: HeaderMap,
    pub body: ChatCompletionRequest,
    pub delivery: Delivery,
    pub config: ConfigV2,
    pub names: Vec<String>,
    /// combo を指す alias を展開した計画。combo でなければ無い。
    pub combo: Option<super::chat_combo::ComboRun>,
    pub composition: Composition,
    /// 呼び出し側が決めた会話キー (ヘッダー、無ければ設定上の先頭候補の固定キー)。turn ごとに 1 度だけ決め、
    /// 許可の読み込み・会話の登録・許可の保存のすべてがこの値を使う。無いときは履歴から導く。
    pub configured_conversation: Option<String>,
    /// この会話で許可済みの分類。管理 API の turn だけが保存済みの値を持つ。
    pub session_grants: BTreeSet<ToolClass>,
    /// 直接の turn か、他の agent から委譲された子 turn か。
    pub origin: TurnOrigin,
    /// この実行が発行した委譲の grant。実行が捨てられたら、親に結び付いていないものを失効させる。
    pub grants: Arc<TurnGrants>,
    pub handoff_attempt: super::handoff::Attempt,
}

/// 呼び出し側が会話キーを決めているときのキー。ヘッダーを優先し、無ければ alias の固定キー。
/// 履歴から導く会話キーは turn の実行時にしか決まらないため、ここでは返さない。
pub(super) fn configured_conversation(
    headers: &HeaderMap,
    config: &ConfigV2,
    alias: Option<&str>,
) -> Option<String> {
    headers
        .get("x-conversation-key")
        .and_then(|header| header.to_str().ok())
        .filter(|key| !key.is_empty())
        .or_else(|| {
            alias
                .and_then(|name| config.aliases.get(name))
                .and_then(|alias| alias.fixed_conversation_key.as_deref())
                .filter(|key| !key.is_empty())
        })
        .map(str::to_owned)
}

/// 会話に保存されたセッション許可を読む。
/// 未知の分類名は許可として扱わない (読み込みを安全側に狭める)。
/// 会話に保存した許可を読む。この turn が保存済みと違う承認プリセットを
/// 選んでいるときは、変更前の許可を使わない (保存の時点で消える)。
pub(super) async fn load_session_grants(
    state: &AppState,
    conversation: &str,
    requested_approval: Option<kotoyose_domain::approval::PresetId>,
) -> Result<BTreeSet<ToolClass>, crate::error::AppError> {
    let settings = state.sessions.get_session_settings(conversation).await?;
    if let Some(requested) = requested_approval
        && settings.approval.as_deref()
            != Some(super::chat_settings::preset_name(requested).as_str())
    {
        return Ok(BTreeSet::new());
    }
    Ok(settings
        .approval_grants
        .iter()
        .filter_map(|name| ToolClass::from_name(name))
        .collect())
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
