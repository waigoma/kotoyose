pub mod acp;
pub mod claude;
pub mod codex;
pub mod openai;
mod transport;

use crate::{RuntimeError, TurnRequest};
use kotoyose_domain::{ApprovalDecision, ApprovalMode, Surface, TurnEvent};
use kotoyose_protocol::{ContentPart, MessageContent};
use tokio::sync::mpsc;

/// 隔離実行で追加する読み取り専用 bind (skill の展開先)。
fn mounts(req: &TurnRequest) -> Vec<(&std::path::Path, &std::path::Path)> {
    req.read_only_mounts
        .iter()
        .map(|m| (m.source.as_path(), m.target.as_path()))
        .collect()
}

fn prompt(req: &TurnRequest) -> Result<String, RuntimeError> {
    let mut out = Vec::new();
    for message in &req.messages {
        let text = match &message.content {
            MessageContent::Text(s) => s.clone(),
            MessageContent::Parts(parts) => {
                if parts
                    .iter()
                    .any(|p| matches!(p, ContentPart::ImageUrl { .. }))
                {
                    return Err(RuntimeError::ProtocolError(
                        "CLI text adapter does not accept images".into(),
                    ));
                }
                parts
                    .iter()
                    .map(|p| match p {
                        ContentPart::Text { text } => text.as_str(),
                        _ => "",
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        };
        out.push(format!("{}: {}", message.role, text));
    }
    Ok(out.join("\n\n"))
}
async fn permission(
    req: &TurnRequest,
    tx: &mpsc::Sender<TurnEvent>,
    id: &str,
    title: &str,
    kind: &str,
) -> Result<bool, RuntimeError> {
    if req.approval == ApprovalMode::Client {
        let Some(approvals) = &req.approvals else {
            return Ok(false);
        };
        let (event, pending) = approvals.request(id, title, kind)?;
        tx.send(event).await.map_err(|_| RuntimeError::Cancelled)?;
        return Ok(pending.wait().await? == ApprovalDecision::AllowOnce);
    }
    Ok(match req.surface {
        Surface::Full => true,
        Surface::Write => matches!(kind, "read" | "search" | "edit" | "write"),
        Surface::Read => matches!(kind, "read" | "search"),
    })
}
fn tool_kind(name: &str) -> &'static str {
    match name.to_ascii_lowercase().as_str() {
        "read" | "read_file" | "glob" | "list" | "ls" => "read",
        "grep" | "search" => "search",
        "edit" | "write" | "apply_patch" | "filechange" => "edit",
        "bash" | "shell" | "commandexecution" => "execute",
        _ => "other",
    }
}
fn text(v: &serde_json::Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().into()
}
fn usage(v: &serde_json::Value) -> TurnEvent {
    TurnEvent::Usage {
        prompt_tokens: v["input_tokens"]
            .as_u64()
            .or(v["inputTokens"].as_u64())
            .or(v["prompt_tokens"].as_u64())
            .unwrap_or(0),
        completion_tokens: v["output_tokens"]
            .as_u64()
            .or(v["outputTokens"].as_u64())
            .or(v["completion_tokens"].as_u64())
            .unwrap_or(0),
        cache_read_tokens: v["cache_read_input_tokens"]
            .as_u64()
            .or(v["cachedInputTokens"].as_u64())
            .or(v["prompt_tokens_details"]["cached_tokens"].as_u64())
            .unwrap_or(0),
        cache_write_tokens: v["cache_creation_input_tokens"].as_u64().unwrap_or(0),
        cost_usd: None,
    }
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    #[test]
    fn outbound_web_tools_are_not_reads() {
        assert_eq!(tool_kind("WebFetch"), "other");
        assert_eq!(tool_kind("WebSearch"), "other");
        assert_eq!(tool_kind("Read"), "read");
        assert_eq!(tool_kind("Grep"), "search");
    }
}
