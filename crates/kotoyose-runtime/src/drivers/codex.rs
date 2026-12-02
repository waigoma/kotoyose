use super::{mounts, permission, prompt, text, tool_kind, transport::JsonProcess, usage};
use crate::{AgentDriver, RuntimeError, TurnRequest, TurnStream, isolation};
use async_trait::async_trait;
use kotoyose_domain::{ApprovalMode, AuthConfig, McpServer, Surface, TurnEvent};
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
#[async_trait]
impl AgentDriver for CodexDriver {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        let input = prompt(&req)?;
        let mut mcps = serde_json::Map::new();
        for (name, server) in &req.mcps {
            let value = match server {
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
            mcps.insert(name.clone(), value);
        }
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
                req.surface,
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
                let sandbox = match (req.isolated, req.surface) {
                    (true, _) | (false, Surface::Full) => "danger-full-access",
                    (false, Surface::Read) => "read-only",
                    (false, Surface::Write) => "workspace-write",
                };
                let mut params = json!({"model":req.model,"cwd":req.cwd,"sandbox":sandbox,"approvalPolicy":if req.approval==ApprovalMode::Client {"on-request"}else{"never"},"developerInstructions":req.system_prompt});
                if !mcps.is_empty() {
                    params["config"] = json!({"mcp_servers":mcps});
                }
                let method = if let Some(id) = &req.resume_session_id {
                    params["threadId"] = json!(id);
                    "thread/resume"
                } else {
                    "thread/start"
                };
                let result = process.request(method, params).await?;
                thread_id = text(&result["thread"], "id");
                if thread_id.is_empty() {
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
                                })
                            }
                        }
                        "item/started" | "item/completed" => {
                            item_event(&p["item"], method == "item/completed")
                        }
                        "thread/tokenUsage/updated" => Some(usage(
                            p["tokenUsage"]
                                .get("total")
                                .filter(|v| v.is_object())
                                .unwrap_or(&p["tokenUsage"]["last"]),
                        )),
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
fn item_event(item: &Value, completed: bool) -> Option<TurnEvent> {
    let name = text(item, "type");
    if !matches!(
        name.as_str(),
        "commandExecution" | "fileChange" | "mcpToolCall" | "webSearch" | "dynamicToolCall"
    ) {
        return None;
    }
    if completed {
        Some(TurnEvent::ToolResult {
            id: text(item, "id"),
            is_error: item["status"] == "failed",
            summary: item["aggregatedOutput"].as_str().unwrap_or_default().into(),
            output: None,
        })
    } else {
        Some(TurnEvent::ToolCall {
            id: text(item, "id"),
            kind: tool_kind(&name).into(),
            title: item["command"].as_str().unwrap_or(&name).into(),
            name,
            status: "in_progress".into(),
            input: None,
        })
    }
}
