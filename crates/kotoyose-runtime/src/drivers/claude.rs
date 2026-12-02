use super::{mounts, permission, prompt, text, tool_kind, transport::JsonProcess, usage};
use crate::{AgentDriver, RuntimeError, TurnRequest, TurnStream, isolation};
use async_trait::async_trait;
use kotoyose_domain::{AuthConfig, TurnEvent};
use serde_json::{Value, json};
use std::collections::HashSet;

/// Claude stream-json CLI。テスト時は binary を差し替えられる。
pub struct ClaudeDriver {
    pub binary: String,
    pub auth: AuthConfig,
}
impl ClaudeDriver {
    /// 認証方式と既定の実行コマンドを設定する。秘密の解決は turn 入力を優先する。
    pub fn new(auth: AuthConfig) -> Self {
        Self {
            binary: "claude".into(),
            auth,
        }
    }
}
#[async_trait]
impl AgentDriver for ClaudeDriver {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        let input = prompt(&req)?;
        let mut args = vec![
            "--output-format".into(),
            "stream-json".into(),
            "--input-format".into(),
            "stream-json".into(),
            "--verbose".into(),
            "--include-partial-messages".into(),
            "--permission-prompt-tool".into(),
            "stdio".into(),
            "--model".into(),
            req.model.clone(),
        ];
        if let Some(id) = &req.resume_session_id {
            args.extend(["--resume".into(), id.clone()]);
        }
        if let Some(effort) = &req.reasoning_effort {
            args.extend(["--effort".into(), effort.clone()]);
        }
        if let Some(system) = &req.system_prompt {
            args.extend(["--system-prompt".into(), system.clone()]);
        }
        let mcp = if !req.mcps.is_empty() {
            let mut file = tempfile::NamedTempFile::new()?;
            serde_json::to_writer(&mut file, &json!({"mcpServers":req.mcps}))?;
            args.extend([
                "--mcp-config".into(),
                if req.isolated {
                    "/run/kotoyose/mcp-config.json".into()
                } else {
                    file.path().to_string_lossy().into()
                },
            ]);
            Some(file)
        } else {
            None
        };
        let mut cmd = if req.isolated {
            isolation::isolated_command_with_mounts(
                &self.binary,
                &args,
                req.cwd.as_deref(),
                req.surface,
                isolation::auth_directory(&self.auth),
                &mcp.as_ref()
                    .map(|file| {
                        (
                            file.path(),
                            std::path::Path::new("/run/kotoyose/mcp-config.json"),
                        )
                    })
                    .into_iter()
                    .chain(mounts(&req))
                    .collect::<Vec<_>>(),
            )?
        } else {
            isolation::command(&self.binary, &args, req.cwd.as_deref())
        };
        match &self.auth {
            AuthConfig::Subscription { config_dir, .. } => {
                if let Some(dir) = config_dir {
                    cmd.env("CLAUDE_CONFIG_DIR", dir);
                } else if let Some(token) = &req.resolved_secret {
                    cmd.env("CLAUDE_CODE_OAUTH_TOKEN", token);
                }
            }
            AuthConfig::ApiKey { env, base_url, .. } => {
                let key = req
                    .resolved_secret
                    .clone()
                    .or_else(|| env.as_ref().and_then(|e| std::env::var(e).ok()))
                    .ok_or(RuntimeError::AuthenticationFailed)?;
                if let Some(url) = base_url {
                    cmd.env("ANTHROPIC_BASE_URL", url)
                        .env("ANTHROPIC_AUTH_TOKEN", key);
                } else {
                    cmd.env("ANTHROPIC_API_KEY", key);
                }
            }
            _ => return Err(RuntimeError::AuthenticationFailed),
        }
        let mut process = JsonProcess::spawn(cmd)?;
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            let _mcp = mcp;
            let work = async {
                process.send(json!({"type":"control_request","request_id":"init","request":{"subtype":"initialize","hooks":{}}})).await?;
                loop {
                    let v = process.read().await?;
                    if v["type"] == "control_response" && v["response"]["request_id"] == "init" {
                        if v["response"]["subtype"] != "success" {
                            return Err(RuntimeError::ProtocolError(
                                "Claude initialize rejected".into(),
                            ));
                        }
                        break;
                    }
                }
                process.send(json!({"type":"user","message":{"role":"user","content":input},"parent_tool_use_id":null,"session_id":req.resume_session_id.clone().unwrap_or_default()})).await?;
                let mut session = req.resume_session_id.clone();
                let mut streamed = false;
                let mut thinking_streamed = false;
                let mut tools = HashSet::new();
                loop {
                    let v = process.read().await?;
                    if let Some(id) = v["session_id"].as_str() {
                        session = Some(id.into());
                    }
                    match v["type"].as_str() {
                        Some("control_request") => {
                            let r = &v["request"];
                            if r["subtype"] != "can_use_tool" {
                                process.send(json!({"type":"control_response","response":{"subtype":"error","request_id":v["request_id"],"error":"Unsupported control request"}})).await?;
                                continue;
                            }
                            let allowed = if r["subtype"] == "can_use_tool" {
                                let name = text(r, "tool_name");
                                permission(
                                    &req,
                                    &tx,
                                    &text(r, "tool_use_id"),
                                    &name,
                                    tool_kind(&name),
                                )
                                .await?
                            } else {
                                false
                            };
                            let result = if allowed {
                                json!({"behavior":"allow","updatedInput":r["input"]})
                            } else {
                                json!({"behavior":"deny","message":"Permission denied"})
                            };
                            process.send(json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":result}})).await?;
                        }
                        Some("stream_event") => {
                            let e = &v["event"];
                            if e["type"] == "content_block_delta" {
                                let delta = &e["delta"];
                                let event = match delta["type"].as_str() {
                                    Some("text_delta") => {
                                        streamed = true;
                                        Some(TurnEvent::TextDelta {
                                            text: text(delta, "text"),
                                        })
                                    }
                                    Some("thinking_delta") => {
                                        thinking_streamed = true;
                                        Some(TurnEvent::ThinkingDelta {
                                            text: text(delta, "thinking"),
                                        })
                                    }
                                    _ => None,
                                };
                                if let Some(e) = event {
                                    tx.send(e).await.map_err(|_| RuntimeError::Cancelled)?;
                                }
                            }
                            if e["type"] == "content_block_start"
                                && e["content_block"]["type"] == "tool_use"
                            {
                                emit_block(
                                    &tx,
                                    &e["content_block"],
                                    streamed,
                                    thinking_streamed,
                                    &mut tools,
                                )
                                .await?;
                            }
                        }
                        Some("assistant" | "user") => {
                            if let Some(blocks) = v["message"]["content"].as_array() {
                                for block in blocks {
                                    emit_block(&tx, block, streamed, thinking_streamed, &mut tools)
                                        .await?;
                                }
                            }
                        }
                        Some("error") => return Err(RuntimeError::classify_provider(&v)),
                        Some("result") => {
                            if v["is_error"] == true {
                                return Err(RuntimeError::classify_provider(&v));
                            }
                            if v["usage"].is_object() {
                                let mut e = usage(&v["usage"]);
                                if let TurnEvent::Usage { cost_usd, .. } = &mut e {
                                    *cost_usd = v["total_cost_usd"].as_f64();
                                }
                                let _ = tx.send(e).await;
                            }
                            tx.send(TurnEvent::Done {
                                runtime_session_id: session,
                                finish_reason: "stop".into(),
                            })
                            .await
                            .map_err(|_| RuntimeError::Cancelled)?;
                            return Ok(());
                        }
                        _ => {}
                    }
                }
            };
            let result = tokio::select! {_=tx.closed()=>Err(RuntimeError::Cancelled),r=super::run_with_turn_deadline(work,std::time::Duration::from_secs(req.timeout_seconds),req.approvals.as_deref())=>r.flatten()};
            if let Err(e) = result {
                let _=process.send(json!({"type":"control_request","request_id":"cancel","request":{"subtype":"interrupt"}})).await;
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
async fn emit_block(
    tx: &tokio::sync::mpsc::Sender<TurnEvent>,
    b: &Value,
    streamed: bool,
    thinking_streamed: bool,
    tools: &mut HashSet<String>,
) -> Result<(), RuntimeError> {
    let e = match b["type"].as_str() {
        Some("text") if !streamed => Some(TurnEvent::TextDelta {
            text: text(b, "text"),
        }),
        Some("thinking") if !thinking_streamed => Some(TurnEvent::ThinkingDelta {
            text: text(b, "thinking"),
        }),
        Some("tool_use") if tools.insert(text(b, "id")) => {
            let name = text(b, "name");
            Some(TurnEvent::ToolCall {
                id: text(b, "id"),
                kind: tool_kind(&name).into(),
                title: name.clone(),
                name,
                status: "in_progress".into(),
                input: None,
            })
        }
        Some("tool_result") => Some(TurnEvent::ToolResult {
            id: text(b, "tool_use_id"),
            is_error: b["is_error"] == true,
            summary: if let Some(s) = b["content"].as_str() {
                s.into()
            } else {
                b["content"].to_string()
            },
            output: None,
        }),
        _ => None,
    };
    if let Some(e) = e {
        tx.send(e).await.map_err(|_| RuntimeError::Cancelled)?;
    }
    Ok(())
}
