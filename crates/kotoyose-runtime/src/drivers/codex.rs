use super::{
    cap_tool_input, cap_tool_output, mounts, permission, prompt, text, tool_kind,
    transport::JsonProcess, usage,
};
use crate::{AgentDriver, RuntimeError, TurnRequest, TurnStream, isolation};
use async_trait::async_trait;
use kotoyose_domain::{
    ApprovalMode, AuthConfig, FileDiff, McpServer, Surface, ToolOutput, TurnEvent,
    approval::{Rule, ToolClass, TurnApproval},
};
use serde_json::{Value, json};
use std::collections::HashSet;

/// Codex app-server JSON-RPC 接続。
pub struct CodexDriver {
    pub binary: String,
    pub auth: AuthConfig,
}
impl CodexDriver {
    /// 認証方式と既定の実行コマンドを設定する。秘密の解決は turn 入力を優先する。
    pub fn new(auth: AuthConfig) -> Self {
        Self {
            binary: "codex".into(),
            auth,
        }
    }
}
/// 判断を runtime へ集める範囲。Codex の approvalPolicy を選ぶ行の鍵。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AskScope {
    /// read を含めて確認する。
    IncludesRead,
    /// read 以外の分類に Ask か Deny があり、その要求を runtime が判断する。
    BeyondRead,
    /// すべて Allow で、判断する要求がない。
    Nothing,
}

/// 確認の範囲ごとの Codex approvalPolicy。
const CODEX_APPROVAL_POLICY: [(AskScope, &str); 3] = [
    (AskScope::IncludesRead, "on-request"),
    (AskScope::BeyondRead, "untrusted"),
    (AskScope::Nothing, "never"),
];

fn ask_scope(approval: &TurnApproval) -> AskScope {
    match approval {
        TurnApproval::Legacy {
            approval: ApprovalMode::Client,
            ..
        } => AskScope::IncludesRead,
        TurnApproval::Legacy { .. } => AskScope::Nothing,
        TurnApproval::Policy(policy) if policy.rule(ToolClass::Read) == Rule::Ask => {
            AskScope::IncludesRead
        }
        // Deny も never では Codex が要求を出さず強制できないため、Allow 以外は untrusted にする。
        TurnApproval::Policy(policy)
            if ToolClass::ALL
                .iter()
                .any(|&class| policy.rule(class) != Rule::Allow) =>
        {
            AskScope::BeyondRead
        }
        TurnApproval::Policy(_) => AskScope::Nothing,
    }
}

/// Codex app-server に渡す approvalPolicy。
pub fn codex_approval_policy(approval: &TurnApproval) -> &'static str {
    let scope = ask_scope(approval);
    CODEX_APPROVAL_POLICY
        .iter()
        .find(|(row, _)| *row == scope)
        .map(|(_, policy)| *policy)
        .expect("every ask scope has a policy row")
}

/// Codex の `mcp_servers` 設定。予約 MCP は承認モードを approve にし、確認を出させない。
pub(super) fn codex_mcp_servers(
    req: &TurnRequest,
) -> Result<serde_json::Map<String, Value>, RuntimeError> {
    let mut mcps = serde_json::Map::new();
    for (name, server) in &req.mcps {
        let mut value = match server {
            McpServer::Stdio { command, args, env } => {
                json!({"command":command,"args":args,"env":env})
            }
            McpServer::Http { url, headers } => json!({"url":url,"http_headers":headers}),
            McpServer::Sse { .. } => {
                return Err(RuntimeError::ProtocolError(
                    "Codex does not support legacy SSE MCP transport".into(),
                ));
            }
        };
        if name == kotoyose_domain::delegation::RESERVED_MCP {
            value["default_tools_approval_mode"] = json!("approve");
        }
        mcps.insert(name.clone(), value);
    }
    Ok(mcps)
}

#[async_trait]
impl AgentDriver for CodexDriver {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        let input = prompt(&req)?;
        let mcps = codex_mcp_servers(&req)?;
        let auth_dir = match &self.auth {
            AuthConfig::Subscription { home, config_dir } => {
                home.as_deref().or(config_dir.as_deref())
            }
            _ => None,
        };
        let mut cmd = if req.isolated {
            isolation::isolated_command_with_mounts(
                &self.binary,
                &["app-server".into()],
                req.cwd.as_deref(),
                req.approval.ceiling(),
                auth_dir,
                &mounts(&req),
            )?
        } else {
            isolation::command(&self.binary, &["app-server".into()], req.cwd.as_deref())
        };
        match &self.auth {
            AuthConfig::Subscription { home, config_dir } => {
                if let Some(home) = home.as_ref().or(config_dir.as_ref()) {
                    cmd.env("CODEX_HOME", home);
                }
            }
            AuthConfig::ApiKey { env, base_url, .. } => {
                let key = req
                    .resolved_secret
                    .clone()
                    .or_else(|| env.as_ref().and_then(|e| std::env::var(e).ok()))
                    .ok_or(RuntimeError::AuthenticationFailed)?;
                cmd.env("OPENAI_API_KEY", key);
                if let Some(url) = base_url {
                    cmd.env("OPENAI_BASE_URL", url);
                }
            }
            _ => return Err(RuntimeError::AuthenticationFailed),
        }
        let mut process = JsonProcess::spawn(cmd)?;
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            let mut thread_id = String::new();
            let mut turn_id = String::new();
            let work = async {
                process.request("initialize",json!({"clientInfo":{"name":"kotoyose","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}})).await?;
                process
                    .send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}))
                    .await?;
                // 隔離時は作業ディレクトリの権限とネットワークを bwrap に委ねる。
                let sandbox = match (req.isolated, req.approval.ceiling()) {
                    (true, _) | (false, Surface::Full) => "danger-full-access",
                    (false, Surface::Read) => "read-only",
                    (false, Surface::Write) => "workspace-write",
                };
                let mut params = json!({"model":req.model,"cwd":req.cwd,"sandbox":sandbox,"approvalPolicy":codex_approval_policy(&req.approval),"developerInstructions":req.system_prompt});
                if !mcps.is_empty() {
                    params["config"] = json!({"mcp_servers":mcps});
                }
                let method = if let Some(fork) = &req.fork_from {
                    params["threadId"] = json!(fork.session_id);
                    params["lastTurnId"] = json!(fork.at);
                    "thread/fork"
                } else if let Some(id) = &req.resume_session_id {
                    params["threadId"] = json!(id);
                    "thread/resume"
                } else {
                    "thread/start"
                };
                let result = process.request(method, params).await?;
                thread_id = text(&result["thread"], "id");
                if thread_id.is_empty()
                    || req
                        .fork_from
                        .as_ref()
                        .is_some_and(|fork| fork.session_id == thread_id)
                {
                    return Err(RuntimeError::ProtocolError("missing thread id".into()));
                }
                let mut params = json!({"threadId":thread_id,"input":[{"type":"text","text":input}],"cwd":req.cwd});
                if let Some(effort) = &req.reasoning_effort {
                    params["effort"] = json!(effort);
                }
                let start_id = process.start("turn/start", params).await?;
                let mut streamed_items = HashSet::new();
                loop {
                    let v = process.read_rpc().await?;
                    if v["id"] == start_id && v.get("method").is_none() {
                        let r = super::transport::response(&v)?;
                        turn_id = text(&r["turn"], "id");
                        continue;
                    }
                    let p = &v["params"];
                    let method = v["method"].as_str().unwrap_or_default();
                    if p["threadId"].as_str().is_some_and(|id| id != thread_id)
                        || (!turn_id.is_empty()
                            && p["turnId"].as_str().is_some_and(|id| id != turn_id))
                    {
                        if let Some(id) = v.get("id") {
                            process.send(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"Wrong turn"}})).await?;
                        }
                        continue;
                    }
                    if v.get("id").is_some() && !method.is_empty() {
                        let kind = match method {
                            "item/commandExecution/requestApproval" => "execute",
                            "item/fileChange/requestApproval" => "edit",
                            _ => "other",
                        };
                        let result = match method {
                            "item/commandExecution/requestApproval"
                            | "item/fileChange/requestApproval" => {
                                let allow = permission(
                                    &req,
                                    &tx,
                                    &text(p, "itemId"),
                                    &text(p, "reason"),
                                    kind,
                                )
                                .await?;
                                json!({"decision":if allow{"accept"}else{"decline"}})
                            }
                            "execCommandApproval" | "applyPatchApproval" => {
                                let allow = permission(
                                    &req,
                                    &tx,
                                    &text(p, "callId"),
                                    &text(p, "reason"),
                                    if method == "execCommandApproval" {
                                        "execute"
                                    } else {
                                        "edit"
                                    },
                                )
                                .await?;
                                json!({"decision":if allow{"approved"}else{"denied"}})
                            }
                            _ => {
                                process.send(json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":-32601,"message":"Method not found"}})).await?;
                                continue;
                            }
                        };
                        process
                            .send(json!({"jsonrpc":"2.0","id":v["id"],"result":result}))
                            .await?;
                        continue;
                    }
                    let event = match method {
                        "item/agentMessage/delta" => {
                            streamed_items.insert(text(p, "itemId"));
                            Some(TurnEvent::TextDelta {
                                text: text(p, "delta"),
                                block: p["itemId"]
                                    .as_str()
                                    .filter(|id| !id.is_empty())
                                    .map(str::to_owned),
                            })
                        }
                        "item/reasoning/textDelta" | "item/reasoning/summaryTextDelta" => {
                            Some(TurnEvent::ThinkingDelta {
                                text: text(p, "delta"),
                            })
                        }
                        "turn/started" => {
                            turn_id = text(&p["turn"], "id");
                            None
                        }
                        "item/completed" if p["item"]["type"] == "agentMessage" => {
                            if streamed_items.contains(&text(&p["item"], "id"))
                                || streamed_items.contains("")
                            {
                                None
                            } else {
                                Some(TurnEvent::TextDelta {
                                    text: text(&p["item"], "text"),
                                    block: p["item"]["id"]
                                        .as_str()
                                        .filter(|id| !id.is_empty())
                                        .map(str::to_owned),
                                })
                            }
                        }
                        "item/started" => tool_call(&p["item"]),
                        "item/completed" => tool_result(&p["item"]),
                        "thread/tokenUsage/updated" => token_usage(&p["tokenUsage"]),
                        "error" => {
                            return Err(RuntimeError::classify_provider(p));
                        }
                        "turn/completed" => {
                            if p["turn"]["status"] == "failed" {
                                return Err(RuntimeError::classify_provider(&p["turn"]));
                            }
                            if p["turn"]["status"] == "interrupted" {
                                return Err(RuntimeError::Cancelled);
                            }
                            if let Some(reference) = p["turn"]["id"]
                                .as_str()
                                .filter(|id| !id.is_empty())
                                .or_else(|| (!turn_id.is_empty()).then_some(turn_id.as_str()))
                            {
                                let _ = req.turn_reference.set(reference.into());
                            }
                            tx.send(TurnEvent::Done {
                                runtime_session_id: Some(thread_id.clone()),
                                finish_reason: "stop".into(),
                            })
                            .await
                            .map_err(|_| RuntimeError::Cancelled)?;
                            return Ok(());
                        }
                        _ => None,
                    };
                    if let Some(e) = event {
                        tx.send(e).await.map_err(|_| RuntimeError::Cancelled)?;
                    }
                }
            };
            let result = tokio::select! {_=tx.closed()=>Err(RuntimeError::Cancelled),r=super::run_with_turn_deadline(work,std::time::Duration::from_secs(req.timeout_seconds),req.approvals.as_deref())=>r.flatten()};
            if let Err(e) = result {
                let _ = process
                    .start(
                        "turn/interrupt",
                        json!({"threadId":thread_id,"turnId":turn_id}),
                    )
                    .await;
                let _ = tokio::time::timeout(
                    std::time::Duration::from_millis(200),
                    process.guard.0.wait(),
                )
                .await;
                let _ = tx.send(e.event()).await;
            }
            process.close().await;
        });
        Ok(Box::pin(tokio_stream::wrappers::ReceiverStream::new(rx)))
    }
}
fn tool_item_type(item: &Value) -> Option<&str> {
    match item["type"].as_str()? {
        name @ ("commandExecution" | "fileChange" | "mcpToolCall" | "webSearch"
        | "dynamicToolCall") => Some(name),
        _ => None,
    }
}

fn tool_call(item: &Value) -> Option<TurnEvent> {
    let name = tool_item_type(item)?;
    let input = match name {
        "commandExecution" => {
            let fields: serde_json::Map<String, Value> = ["command", "cwd"]
                .into_iter()
                .filter_map(|key| {
                    Some((
                        key.to_owned(),
                        Value::String(item[key].as_str()?.to_owned()),
                    ))
                })
                .collect();
            (!fields.is_empty()).then_some(Value::Object(fields))
        }
        "mcpToolCall" => item.get("arguments").cloned(),
        _ => None,
    };
    Some(TurnEvent::ToolCall {
        id: text(item, "id"),
        kind: tool_kind(name).into(),
        title: item["command"].as_str().unwrap_or(name).into(),
        name: name.into(),
        status: "in_progress".into(),
        input: input.map(cap_tool_input),
    })
}

fn tool_result(item: &Value) -> Option<TurnEvent> {
    let name = tool_item_type(item)?;
    let status = item["status"].as_str();
    let aggregated_output = item["aggregatedOutput"].as_str();
    let output = match name {
        "commandExecution" | "fileChange" => ToolOutput {
            text: aggregated_output.map(str::to_owned),
            exit_code: item["exitCode"].as_i64(),
            diffs: match (name, status) {
                // 適用が確認できた変更だけを表示する。
                ("fileChange", Some("completed")) => file_diffs(item),
                _ => Vec::new(),
            },
            ..Default::default()
        },
        "mcpToolCall" => ToolOutput {
            text: match &item["result"] {
                Value::Null => None,
                Value::String(result) => Some(result.clone()),
                result => Some(result.to_string()),
            },
            ..Default::default()
        },
        _ => ToolOutput::default(),
    };
    let output = (output != ToolOutput::default()).then(|| cap_tool_output(output));
    Some(TurnEvent::ToolResult {
        id: text(item, "id"),
        is_error: status == Some("failed"),
        summary: aggregated_output.unwrap_or_default().into(),
        output,
    })
}

fn file_diffs(item: &Value) -> Vec<FileDiff> {
    item["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|change| {
            Some(FileDiff {
                path: change["path"].as_str()?.to_owned(),
                unified: Some(change["diff"].as_str()?.to_owned()),
                ..Default::default()
            })
        })
        .collect()
}

fn token_usage(token_usage: &Value) -> Option<TurnEvent> {
    let last = &token_usage["last"];
    let totals = token_usage
        .get("total")
        .filter(|total| total.is_object())
        .unwrap_or(last);
    totals["inputTokens"].as_u64()?;
    totals["outputTokens"].as_u64()?;

    let mut event = usage(totals);
    if let TurnEvent::Usage {
        input_includes_cache,
        context_tokens,
        context_window,
        ..
    } = &mut event
    {
        // inputTokens はキャッシュ済みの入力トークンを含む。
        *input_includes_cache = true;
        *context_tokens = last["inputTokens"].as_u64();
        *context_window = token_usage["modelContextWindow"].as_u64();
    }
    Some(event)
}
