use super::{
    cap_tool_input, cap_tool_output, claude_mcp_tool, is_reserved_delegation_tool, mounts,
    permission, prompt, text, tool_kind, transport::JsonProcess, usage,
};
use crate::{AgentDriver, RuntimeError, TurnRequest, TurnStream, isolation};
use async_trait::async_trait;
use kotoyose_domain::{AuthConfig, FileDiff, ToolOutput, TurnEvent};
use serde_json::{Value, json};
use std::collections::HashMap;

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
        if let Some(fork) = &req.fork_from {
            args.extend([
                "--resume".into(),
                fork.session_id.clone(),
                "--resume-session-at".into(),
                fork.at.clone(),
                "--fork-session".into(),
            ]);
        } else if let Some(id) = &req.resume_session_id {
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
                req.approval.ceiling(),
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
                let mut text_streams = ClaudeTextStreams::default();
                let mut thinking_streamed = false;
                let mut tools = HashMap::new();
                let mut latest_context_tokens = None;
                let mut turn_reference = None;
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
                                claude_permission(&req, &tx, &text(r, "tool_use_id"), &name).await?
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
                            let parent = v["parent_tool_use_id"].as_str();
                            if e["type"] == "message_start" {
                                text_streams.start(parent, e["message"]["id"].as_str());
                            } else if e["type"] == "message_stop" {
                                text_streams.stop(parent);
                            } else if e["type"] == "content_block_start" {
                                text_streams.block_start(
                                    parent,
                                    e["index"].as_u64(),
                                    &e["content_block"],
                                );
                            } else if e["type"] == "content_block_delta" {
                                let delta = &e["delta"];
                                let event = match delta["type"].as_str() {
                                    Some("text_delta") => Some(TurnEvent::TextDelta {
                                        text: text(delta, "text"),
                                        block: text_streams.delta(parent, e["index"].as_u64()),
                                    }),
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
                        }
                        Some("assistant" | "user") => {
                            if v["type"] == "assistant"
                                && let Some(error) = assistant_auth_error(&v)
                            {
                                return Err(error);
                            }
                            if v["type"] == "assistant" && v["parent_tool_use_id"].is_null() {
                                turn_reference = v["uuid"].as_str().map(str::to_owned);
                            }
                            if let Some(tokens) = assistant_context_tokens(&v) {
                                latest_context_tokens = Some(tokens);
                            }
                            if let Some(blocks) = v["message"]["content"].as_array() {
                                let is_assistant = v["type"] == "assistant";
                                let message =
                                    is_assistant.then(|| v["message"]["id"].as_str()).flatten();
                                let parent = v["parent_tool_use_id"].as_str();
                                for (index, block) in blocks.iter().enumerate() {
                                    let block_id = if block["type"] == "text" {
                                        if !is_assistant {
                                            continue;
                                        }
                                        match text_streams.summary(
                                            parent,
                                            message,
                                            (blocks.len() > 1).then_some(index as u64),
                                        ) {
                                            TextSummary::Streamed => continue,
                                            TextSummary::Fallback(id) => id,
                                        }
                                    } else {
                                        None
                                    };
                                    emit_block(&tx, block, block_id, thinking_streamed, &mut tools)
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
                                if let TurnEvent::Usage {
                                    cost_usd,
                                    context_tokens,
                                    context_window,
                                    ..
                                } = &mut e
                                {
                                    *cost_usd = v["total_cost_usd"].as_f64();
                                    *context_tokens = latest_context_tokens;
                                    *context_window = result_context_window(&v, &req.model);
                                }
                                let _ = tx.send(e).await;
                            }
                            if let Some(fork) = &req.fork_from
                                && session.as_ref().is_none_or(|id| id == &fork.session_id)
                            {
                                return Err(RuntimeError::ProtocolError(
                                    "missing forked session id".into(),
                                ));
                            }
                            if let Some(reference) = turn_reference {
                                let _ = req.turn_reference.set(reference);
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
#[derive(Default)]
struct ClaudeTextStreams(HashMap<Option<String>, MessageText>);

#[derive(Default)]
struct MessageText {
    id: Option<String>,
    stopped: bool,
    last_block: Option<u64>,
    blocks: HashMap<u64, TextBlock>,
    streamed_without_index: bool,
}

#[derive(Clone, Copy)]
enum TextBlock {
    Started,
    Streamed,
}

enum TextSummary {
    Streamed,
    Fallback(Option<String>),
}

impl ClaudeTextStreams {
    fn start(&mut self, parent: Option<&str>, message: Option<&str>) {
        self.0.insert(
            parent.map(str::to_owned),
            MessageText {
                id: message.filter(|id| !id.is_empty()).map(str::to_owned),
                ..Default::default()
            },
        );
    }

    fn stop(&mut self, parent: Option<&str>) {
        if let Some(message) = self.0.get_mut(&parent.map(str::to_owned)) {
            // message_stop の後に届く要約も重複するため、次の message_start まで履歴を保持する。
            message.stopped = true;
        }
    }

    fn block_start(&mut self, parent: Option<&str>, index: Option<u64>, block: &Value) {
        let message = self.0.entry(parent.map(str::to_owned)).or_default();
        message.last_block = index;
        if let Some(index) = index
            && block["type"] == "text"
        {
            message.blocks.entry(index).or_insert(TextBlock::Started);
        }
    }

    fn delta(&mut self, parent: Option<&str>, index: Option<u64>) -> Option<String> {
        let message = self.0.entry(parent.map(str::to_owned)).or_default();
        if message.stopped {
            *message = MessageText::default();
        }
        message.last_block = index;
        if let Some(index) = index {
            message.blocks.insert(index, TextBlock::Streamed);
        } else {
            message.streamed_without_index = true;
        }
        text_block_id(message.id.as_deref(), index)
    }

    fn summary(
        &mut self,
        parent: Option<&str>,
        id: Option<&str>,
        aggregate_index: Option<u64>,
    ) -> TextSummary {
        let Some(message) = self
            .0
            .get_mut(&parent.map(str::to_owned))
            .filter(|message| message.id.is_none() || message.id.as_deref() == id)
        else {
            return TextSummary::Fallback(None);
        };
        // 分割 assistant フレームの配列位置は実 index ではない。
        let index = aggregate_index.or(message.last_block);
        match index.and_then(|index| message.blocks.get(&index)) {
            Some(TextBlock::Streamed) => {
                if message.id.is_none() {
                    message.blocks.clear();
                }
                TextSummary::Streamed
            }
            Some(TextBlock::Started) => {
                TextSummary::Fallback(text_block_id(message.id.as_deref(), index))
            }
            None if std::mem::take(&mut message.streamed_without_index) => TextSummary::Streamed,
            None => TextSummary::Fallback(None),
        }
    }
}

fn text_block_id(message: Option<&str>, index: Option<u64>) -> Option<String> {
    Some(format!(
        "{}:{}",
        message.filter(|id| !id.is_empty())?,
        index?
    ))
}

async fn emit_block(
    tx: &tokio::sync::mpsc::Sender<TurnEvent>,
    b: &Value,
    block: Option<String>,
    thinking_streamed: bool,
    tools: &mut HashMap<String, (String, Value)>,
) -> Result<(), RuntimeError> {
    let e = match b["type"].as_str() {
        Some("text") => Some(TurnEvent::TextDelta {
            text: text(b, "text"),
            block,
        }),
        Some("thinking") if !thinking_streamed => Some(TurnEvent::ThinkingDelta {
            text: text(b, "thinking"),
        }),
        Some("tool_use") => tool_call(b, tools),
        Some("tool_result") => Some(tool_result(b, tools)),
        _ => None,
    };
    if let Some(e) = e {
        tx.send(e).await.map_err(|_| RuntimeError::Cancelled)?;
    }
    Ok(())
}

/// CLI の result が `modelUsage` に載せるコンテキスト上限を返す。
/// 選んだモデルの項目を優先し、無ければ項目が 1 つだけのときにその値を使う。
fn result_context_window(result: &Value, model: &str) -> Option<u64> {
    let usage = result["modelUsage"].as_object()?;
    let window = |entry: &Value| entry["contextWindow"].as_u64().filter(|w| *w > 0);
    usage
        .iter()
        .find(|(key, entry)| *key == model || entry["canonicalModel"] == model)
        .and_then(|(_, entry)| window(entry))
        .or_else(|| match usage.values().collect::<Vec<_>>().as_slice() {
            [only] => window(only),
            _ => None,
        })
}

fn assistant_context_tokens(message: &Value) -> Option<u64> {
    if message["type"] != "assistant" || !message["parent_tool_use_id"].is_null() {
        return None;
    }
    let usage_fields = &message["message"]["usage"];
    usage_fields["input_tokens"]
        .as_u64()?
        .checked_add(usage_fields["cache_read_input_tokens"].as_u64()?)?
        .checked_add(usage_fields["cache_creation_input_tokens"].as_u64()?)
}

fn tool_call(block: &Value, tools: &mut HashMap<String, (String, Value)>) -> Option<TurnEvent> {
    let id = block["id"].as_str()?.to_owned();
    let name = block["name"].as_str()?.to_owned();
    let std::collections::hash_map::Entry::Vacant(entry) = tools.entry(id.clone()) else {
        return None;
    };
    entry.insert((name.clone(), block["input"].clone()));
    Some(TurnEvent::ToolCall {
        id,
        kind: tool_kind(&name).into(),
        title: name.clone(),
        name,
        status: "in_progress".into(),
        input: block.get("input").cloned().map(cap_tool_input),
    })
}

fn tool_result(block: &Value, tools: &mut HashMap<String, (String, Value)>) -> TurnEvent {
    let id = text(block, "tool_use_id");
    let content = &block["content"];
    let is_error = block["is_error"] == true;
    let mut output = ToolOutput {
        text: tool_result_text(content),
        ..Default::default()
    };
    if let Some((name, input)) = tools.remove(&id) {
        match name.as_str() {
            "Bash" => output.exit_code = block["exit_code"].as_i64(),
            _ if !is_error => output.diffs = tool_diffs(&name, &input),
            _ => {}
        }
    }
    TurnEvent::ToolResult {
        id,
        is_error,
        summary: content
            .as_str()
            .map_or_else(|| content.to_string(), str::to_owned),
        output: Some(cap_tool_output(output)),
    }
}

fn tool_result_text(content: &Value) -> Option<String> {
    match content {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let mut texts = blocks
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str());
            let mut text = texts.next()?.to_owned();
            for part in texts {
                text.push_str(part);
            }
            Some(text)
        }
        _ => None,
    }
}

fn tool_diffs(name: &str, input: &Value) -> Vec<FileDiff> {
    let Some(path) = input["file_path"].as_str() else {
        return Vec::new();
    };
    match name {
        "Edit" => edit_diff(path, input).into_iter().collect(),
        "MultiEdit" => input["edits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|edit| edit_diff(path, edit))
            .collect(),
        "Write" => input["content"]
            .as_str()
            .map(|content| FileDiff {
                path: path.into(),
                new_text: Some(content.into()),
                ..Default::default()
            })
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

fn edit_diff(path: &str, input: &Value) -> Option<FileDiff> {
    Some(FileDiff {
        path: path.into(),
        old_text: Some(input["old_string"].as_str()?.into()),
        new_text: Some(input["new_string"].as_str()?.into()),
        ..Default::default()
    })
}

/// 予約 MCP のツールは preset を見ずに許可し、それ以外は共通の判定に任せる。
pub(super) async fn claude_permission(
    req: &TurnRequest,
    tx: &tokio::sync::mpsc::Sender<TurnEvent>,
    id: &str,
    name: &str,
) -> Result<bool, RuntimeError> {
    if claude_mcp_tool(name)
        .is_some_and(|(server, tool)| is_reserved_delegation_tool(req, server, tool))
    {
        return Ok(true);
    }
    permission(req, tx, id, name, tool_kind(name)).await
}

fn assistant_auth_error(value: &serde_json::Value) -> Option<RuntimeError> {
    let marked_error = !value["error"].is_null() || !value["message"]["error"].is_null();
    let auth_text = value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .any(|text| {
            (marked_error
                || text.starts_with("Failed to authenticate.")
                || text.starts_with("API Error:"))
                && crate::quota::login_required(text)
        });
    if !marked_error && !auth_text {
        return None;
    }
    match RuntimeError::classify_provider(value) {
        error @ (RuntimeError::RateLimited { .. } | RuntimeError::AuthenticationFailed) => {
            Some(error)
        }
        _ if auth_text => Some(RuntimeError::AuthenticationFailed),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_subagent_messages_keep_their_own_content_indices() {
        let mut streams = ClaudeTextStreams::default();
        streams.start(None, Some("main"));
        streams.start(Some("tool"), Some("nested"));
        assert_eq!(streams.delta(None, Some(0)).as_deref(), Some("main:0"));
        assert_eq!(
            streams.delta(Some("tool"), Some(0)).as_deref(),
            Some("nested:0")
        );
        assert!(matches!(
            streams.summary(Some("tool"), Some("nested"), None),
            TextSummary::Streamed
        ));
        assert_eq!(streams.delta(None, Some(2)).as_deref(), Some("main:2"));
        assert!(matches!(
            streams.summary(None, Some("main"), None),
            TextSummary::Streamed
        ));
        assert_eq!(streams.delta(None, Some(3)).as_deref(), Some("main:3"));
        streams.stop(None);
        assert!(matches!(
            streams.summary(None, Some("main"), None),
            TextSummary::Streamed
        ));
        assert_eq!(streams.delta(None, Some(0)), None);
    }

    #[test]
    fn paired_results_map_multiedit_write_and_bash() {
        let mut tools = HashMap::new();
        for (id, name, input) in [
            (
                "multi",
                "MultiEdit",
                json!({"file_path":"x","edits":[
                    {"old_string":"a","new_string":"b"},
                    {"old_string":"c","new_string":"d"}
                ]}),
            ),
            (
                "write",
                "Write",
                json!({"file_path":"y","content":"z".repeat(65537)}),
            ),
            ("bash", "Bash", json!({"command":"false"})),
            ("unknown", "Bash", json!({"command":"true"})),
        ] {
            let block = json!({"id":id,"name":name,"input":input});
            let Some(TurnEvent::ToolCall {
                input: Some(forwarded),
                ..
            }) = tool_call(&block, &mut tools)
            else {
                panic!("missing tool input");
            };
            if id == "write" {
                assert!(
                    forwarded["content"]
                        .as_str()
                        .unwrap()
                        .ends_with("…[truncated]")
                );
            }
            assert!(tool_call(&block, &mut tools).is_none());
        }

        let mut result = |id, extra: Value| {
            let mut block = extra;
            block["tool_use_id"] = json!(id);
            let TurnEvent::ToolResult {
                output: Some(output),
                ..
            } = tool_result(&block, &mut tools)
            else {
                panic!("missing tool output");
            };
            output
        };
        let bash = result("bash", json!({"content":"error","exit_code":1}));
        assert_eq!(bash.exit_code, Some(1));
        assert_eq!(bash.text.as_deref(), Some("error"));
        assert_eq!(result("unknown", json!({"content":"ok"})).exit_code, None);

        let write = result("write", json!({}));
        assert!(write.truncated);
        assert_eq!(write.diffs[0].path, "y");
        assert_eq!(write.diffs[0].old_text, None);
        assert_eq!(write.diffs[0].new_text.as_ref().unwrap().len(), 65536);

        let multi = result("multi", json!({}));
        assert_eq!(multi.diffs.len(), 2);
        for (diff, (old, new)) in multi.diffs.iter().zip([("a", "b"), ("c", "d")]) {
            assert_eq!(diff.path, "x");
            assert_eq!(diff.old_text.as_deref(), Some(old));
            assert_eq!(diff.new_text.as_deref(), Some(new));
        }
        assert!(tools.is_empty());
    }

    #[test]
    fn failed_edits_do_not_carry_diffs() {
        for (name, input) in [
            (
                "Edit",
                json!({"file_path":"x","old_string":"a","new_string":"b"}),
            ),
            (
                "MultiEdit",
                json!({"file_path":"x","edits":[{"old_string":"a","new_string":"b"}]}),
            ),
            ("Write", json!({"file_path":"x","content":"b"})),
        ] {
            let mut tools = HashMap::new();
            assert!(
                tool_call(
                    &json!({"id":"failed","name":name,"input":input}),
                    &mut tools
                )
                .is_some()
            );
            let event = tool_result(
                &json!({"tool_use_id":"failed","is_error":true,"content":"failed"}),
                &mut tools,
            );
            let TurnEvent::ToolResult {
                is_error: true,
                output: Some(output),
                ..
            } = event
            else {
                panic!("missing failed tool output");
            };
            assert!(output.diffs.is_empty(), "{name}");
            assert_eq!(output.text.as_deref(), Some("failed"));
            assert!(tools.is_empty());
        }
    }

    #[test]
    fn result_context_window_reads_the_chosen_model() {
        let result = json!({"modelUsage":{
            "claude-haiku-5-5":{"contextWindow":200000},
            "claude-opus-5-5":{"contextWindow":1000000}
        }});
        assert_eq!(
            result_context_window(&result, "claude-opus-5-5"),
            Some(1_000_000)
        );
        let alias = json!({"modelUsage":{"claude-opus-5-5[1m]":{"contextWindow":1000000,"canonicalModel":"opus"}}});
        assert_eq!(result_context_window(&alias, "opus"), Some(1_000_000));
        let single = json!({"modelUsage":{"claude-sonnet-5-5":{"contextWindow":1000000}}});
        assert_eq!(result_context_window(&single, "sonnet"), Some(1_000_000));
        assert_eq!(result_context_window(&result, "sonnet"), None);
        assert_eq!(result_context_window(&json!({}), "sonnet"), None);
        let zero = json!({"modelUsage":{"x":{"contextWindow":0}}});
        assert_eq!(result_context_window(&zero, "x"), None);
    }

    #[test]
    fn subagent_request_usage_stays_absent() {
        assert_eq!(
            assistant_context_tokens(&json!({
                "type":"assistant", "parent_tool_use_id":"agent",
                "message":{"usage":{
                    "input_tokens":10, "cache_read_input_tokens":90, "cache_creation_input_tokens":0
                }}
            })),
            None
        );
    }

    #[test]
    fn incomplete_request_usage_stays_absent() {
        assert!(
            assistant_context_tokens(&json!({
                "type":"assistant", "message":{"usage":{"input_tokens":10}}
            }))
            .is_none()
        );
    }
}

#[cfg(test)]
#[test]
fn claude_assistant_classifies_authentication_error_text() {
    let expired = "Failed to authenticate. API Error: 401 OAuth access token has expired. Re-authenticate to continue.";
    let assistant = |text: &str| {
        json!({
            "type":"assistant",
            "message":{"id":"message-401-a","content":[{"type":"text","text":text}]}
        })
    };
    assert!(matches!(
        assistant_auth_error(&assistant(expired)),
        Some(RuntimeError::AuthenticationFailed)
    ));
    assert!(assistant_auth_error(&assistant("The page mentions HTTP 401.")).is_none());
}
