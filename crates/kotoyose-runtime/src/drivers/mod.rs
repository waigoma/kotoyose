pub mod acp;
pub mod acp_discovery;
pub mod claude;
pub mod codex;
pub mod openai;
mod transport;

use crate::{RuntimeError, TurnApprovals, TurnRequest};
use kotoyose_domain::{
    ApprovalDecision, ApprovalMode, Surface, ToolOutput, TurnEvent,
    approval::{Rule, ToolClass, TurnApproval},
};
use kotoyose_protocol::{ContentPart, MessageContent};
use serde_json::Value;
use std::{future::Future, time::Duration};
use tokio::{sync::mpsc, time::Instant};

/// 承認を待つ時間を除いた実行時間が上限に達したら、その秒数を含む実行期限エラーを返す。
pub async fn run_with_turn_deadline<F: Future>(
    work: F,
    timeout: Duration,
    approvals: Option<&TurnApprovals>,
) -> Result<F::Output, RuntimeError> {
    let limit = RuntimeError::ExecutionLimit {
        limit_seconds: timeout.as_secs(),
    };
    let Some(approvals) = approvals else {
        return tokio::time::timeout(timeout, work).await.map_err(|_| limit);
    };

    let start = Instant::now();
    let deadline = async {
        loop {
            let (waiting, active) = approvals.wait_timing();
            let remaining = timeout.saturating_sub(start.elapsed().saturating_sub(waiting));
            if remaining.is_zero() {
                break;
            }
            // 承認待機中は実行時間が増えないため、待機解除時に期限を再計算する。
            if active.is_some() {
                approvals.resumed().await;
            } else {
                tokio::time::sleep(remaining).await;
            }
        }
    };

    tokio::select! {
        biased;
        output = work => Ok(output),
        _ = deadline => Err(limit),
    }
}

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
/// 承認を要求する応答の宛先。承認チャネルがなければ判断を保留せず拒否する。
async fn ask(
    req: &TurnRequest,
    tx: &mpsc::Sender<TurnEvent>,
    id: &str,
    title: &str,
    kind: &str,
) -> Result<Option<ApprovalDecision>, RuntimeError> {
    let Some(approvals) = &req.approvals else {
        return Ok(None);
    };
    let (event, pending) = approvals.request(id, title, kind)?;
    tx.send(event).await.map_err(|_| RuntimeError::Cancelled)?;
    Ok(Some(pending.wait().await?))
}

/// 旧 alias の種別単位の判定。上限ごとに自動で許可する種別を表で持つ。
const LEGACY_AUTO_ALLOWED: [(Surface, &[&str]); 2] = [
    (Surface::Read, &["read", "search"]),
    (Surface::Write, &["read", "search", "edit", "write"]),
];

fn legacy_auto_allows(surface: Surface, kind: &str) -> bool {
    match surface {
        Surface::Full => true,
        surface => LEGACY_AUTO_ALLOWED
            .iter()
            .any(|(row, kinds)| *row == surface && kinds.contains(&kind)),
    }
}

/// server が注入した予約 MCP のツールか。予約名は利用者が設定できない (検証で拒否)。
pub(crate) fn is_reserved_delegation_tool(req: &TurnRequest, server: &str, tool: &str) -> bool {
    use kotoyose_domain::delegation::{DELEGATION_TOOLS, RESERVED_MCP};
    // 利用者は予約名の MCP を定義できないので、この名前の MCP があればサーバーが足したもの。
    // 道具名は公開している 5 つに完全一致したときだけ許可する。
    server == RESERVED_MCP
        && req.mcps.contains_key(RESERVED_MCP)
        && DELEGATION_TOOLS.contains(&tool)
}

/// Claude のツール名 `mcp__<server>__<tool>` を分解する。
fn claude_mcp_tool(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix("mcp__")?.split_once("__")
}

/// ACP の title `<tool> (<server> MCP Server)` を分解する。
fn acp_mcp_tool(title: &str) -> Option<(&str, &str)> {
    let (tool, rest) = title.split_once(" (")?;
    let server = rest.strip_suffix(" MCP Server)")?;
    Some((server, tool))
}

async fn permission(
    req: &TurnRequest,
    tx: &mpsc::Sender<TurnEvent>,
    id: &str,
    title: &str,
    kind: &str,
) -> Result<bool, RuntimeError> {
    match req.approval {
        // 旧 alias は分類へ変換せず、従来の種別単位の判定を保つ。
        TurnApproval::Legacy {
            approval: ApprovalMode::Client,
            ..
        } => Ok(matches!(
            ask(req, tx, id, title, kind).await?,
            Some(ApprovalDecision::AllowOnce | ApprovalDecision::AllowForSession)
        )),
        TurnApproval::Legacy {
            surface,
            approval: ApprovalMode::Auto,
        } => Ok(legacy_auto_allows(surface, kind)),
        TurnApproval::Policy(policy) => {
            let class = ToolClass::of_kind(kind);
            match policy.rule(class) {
                Rule::Allow => Ok(true),
                Rule::Deny => Ok(false),
                Rule::Ask if req.approvals.as_ref().is_some_and(|a| a.granted(class)) => Ok(true),
                Rule::Ask => Ok(match ask(req, tx, id, title, kind).await? {
                    Some(ApprovalDecision::AllowOnce) => true,
                    Some(ApprovalDecision::AllowForSession) => {
                        if let Some(approvals) = &req.approvals {
                            approvals.grant(class);
                        }
                        true
                    }
                    Some(ApprovalDecision::RejectOnce) | None => false,
                }),
            }
        }
    }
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
    let cache_read = v["cache_read_input_tokens"]
        .as_u64()
        .or(v["cachedInputTokens"].as_u64())
        .or(v["prompt_tokens_details"]["cached_tokens"].as_u64());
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
        cache_read_tokens: cache_read.unwrap_or(0),
        cache_read_unknown: cache_read.is_none(),
        input_includes_cache: false,
        cache_write_tokens: v["cache_creation_input_tokens"].as_u64().unwrap_or(0),
        cost_usd: None,
        context_tokens: None,
        context_window: None,
    }
}

pub const TOOL_STRING_MAX_BYTES: usize = 64 * 1024;
const TOOL_DIFFS_MAX_BYTES: usize = 256 * 1024;
pub const TOOL_INPUT_TRUNCATION_MARKER: &str = "…[truncated]";

/// 入力の構造を保ち、上限を超える文字列値に切り詰めマーカーを付ける。
pub fn cap_tool_input(mut v: Value) -> Value {
    cap_input_strings(&mut v);
    if serde_json::to_vec(&v).expect("tool input JSON").len() > TOOL_DIFFS_MAX_BYTES {
        return serde_json::json!({"truncated": true});
    }
    v
}

fn cap_input_strings(value: &mut Value) {
    match value {
        Value::String(text) => {
            if !text
                .strip_suffix(TOOL_INPUT_TRUNCATION_MARKER)
                .is_some_and(|text| {
                    (TOOL_STRING_MAX_BYTES - 3..=TOOL_STRING_MAX_BYTES).contains(&text.len())
                })
                && cap_tool_string(text)
            {
                text.push_str(TOOL_INPUT_TRUNCATION_MARKER);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(cap_input_strings),
        Value::Object(fields) => fields.values_mut().for_each(cap_input_strings),
        _ => {}
    }
}

/// UTF-8 の文字境界で出力を切り詰め、JSON 化した差分配列の上限を超える末尾を省く。
pub fn cap_tool_output(mut o: ToolOutput) -> ToolOutput {
    if let Some(text) = &mut o.text {
        o.truncated |= cap_tool_string(text);
    }

    let mut remaining = TOOL_DIFFS_MAX_BYTES - "[]".len();
    for (index, diff) in o.diffs.iter_mut().enumerate() {
        o.truncated |= cap_tool_string(&mut diff.path);
        for text in [&mut diff.old_text, &mut diff.new_text, &mut diff.unified]
            .into_iter()
            .flatten()
        {
            o.truncated |= cap_tool_string(text);
        }

        // エスケープ後のサイズと、要素間のカンマを予算に含める。
        let size = serde_json::to_vec(diff).expect("file diff JSON").len() + usize::from(index > 0);
        if size > remaining {
            o.diffs.truncate(index);
            o.truncated = true;
            break;
        }
        remaining -= size;
    }
    o
}

fn cap_tool_string(text: &mut String) -> bool {
    if text.len() <= TOOL_STRING_MAX_BYTES {
        return false;
    }
    text.truncate(text.floor_char_boundary(TOOL_STRING_MAX_BYTES));
    true
}

/// ツール詳細を配信上限に収める。
pub fn cap_tool_event(event: &mut TurnEvent) {
    match event {
        TurnEvent::ToolCall { input, .. } => *input = input.take().map(cap_tool_input),
        TurnEvent::ToolResult { output, .. } => *output = output.take().map(cap_tool_output),
        _ => {}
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

#[cfg(test)]
mod legacy_approval_tests;

#[cfg(test)]
mod reserved_tool_tests;
