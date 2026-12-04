use super::{
    acp_mcp_tool, cap_tool_input, cap_tool_output, is_reserved_delegation_tool, mounts, permission,
    prompt, text, transport::JsonProcess, usage,
};
use crate::{AgentDriver, RuntimeError, TurnRequest, TurnStream, isolation};
use async_trait::async_trait;
use kotoyose_domain::{AuthConfig, FileDiff, McpServer, ToolOutput, TurnEvent};
use serde_json::{Value, json};

/// ACP v1 CLI。command は managed_command の結果も受理する。
pub struct AcpDriver {
    pub command: Vec<String>,
    /// 接続固有の認証保存先。None はホストの環境を使用する。
    pub auth: Option<AuthConfig>,
    pub home_auth_methods: Vec<String>,
}
impl AcpDriver {
    /// 接続の認証設定と実行コマンドを設定する。
    pub fn with_auth(command: Vec<String>, auth: AuthConfig) -> Self {
        Self {
            auth: Some(auth),
            ..Self::new(command)
        }
    }

    /// 起動コマンド。隔離・認証保存先・ブラウザー抑止の扱いは turn と discovery で共通にする。
    pub(super) fn build_command(
        &self,
        cwd: Option<&str>,
        isolated: bool,
        surface: kotoyose_domain::Surface,
        mounts: &[(&std::path::Path, &std::path::Path)],
    ) -> Result<tokio::process::Command, RuntimeError> {
        let binary = self
            .command
            .first()
            .ok_or_else(|| RuntimeError::ProcessFailed("empty ACP command".into()))?;
        let dir = self.auth.as_ref().and_then(isolation::auth_directory);
        let mut cmd = if isolated {
            isolation::isolated_command_with_mounts(
                binary,
                &self.command[1..],
                cwd,
                surface,
                dir,
                mounts,
            )?
        } else {
            isolation::command(binary, &self.command[1..], cwd)
        };
        if let Some(dir) = dir {
            let path = std::path::Path::new(dir);
            cmd.env("HOME", dir)
                .env("XDG_CONFIG_HOME", path.join(".config"))
                .env("XDG_DATA_HOME", path.join(".local/share"))
                .env("GROK_HOME", dir)
                .env("CURSOR_CONFIG_DIR", dir);
        }
        if self.home_auth_methods.iter().any(|m| m == "cursor_login") {
            cmd.env("NO_OPEN_BROWSER", "1");
        }
        Ok(cmd)
    }

    /// executable と固定引数を受け取る。空の command は実行時に拒否する。
    pub fn new(command: Vec<String>) -> Self {
        Self {
            command,
            auth: None,
            home_auth_methods: vec!["cursor_login".into()],
        }
    }
}
fn acp_mcp_server(
    name: &str,
    server: &McpServer,
    capabilities: &Value,
    bridge: Option<&[String]>,
    isolated: bool,
) -> Result<Value, RuntimeError> {
    let mut value = serde_json::to_value(server)?;
    if let Some(transport @ ("http" | "sse")) = value["type"].as_str()
        && capabilities[transport] != true
    {
        if let McpServer::Http { url, headers } = server
            && !isolated
            && let Some((command, args)) = bridge.and_then(|argv| argv.split_first())
        {
            return Ok(json!({
                "name": name, "command": command, "args": args,
                "env": [
                    {"name": crate::mcp_bridge::URL_ENV, "value": url},
                    {"name": crate::mcp_bridge::HEADERS_ENV, "value": serde_json::to_string(headers)?}
                ]
            }));
        }
        let support = if capabilities["http"] != true && capabilities["sse"] != true {
            "the agent supports only stdio MCP".to_owned()
        } else {
            format!("the agent does not advertise {transport} MCP support")
        };
        let isolation = if isolated && transport == "http" {
            " (the HTTP bridge is unavailable in isolated runs)"
        } else {
            ""
        };
        return Err(RuntimeError::ProtocolError(format!(
            "unsupported MCP transport {transport} for {name}: {support}{isolation}"
        )));
    }

    value["name"] = json!(name);
    for field in ["env", "headers"] {
        if let Some(entries) = value[field].as_object() {
            value[field] = Value::Array(
                entries
                    .iter()
                    .map(|(name, value)| json!({"name": name, "value": value}))
                    .collect(),
            );
        }
    }
    if value["type"] == "stdio" {
        value.as_object_mut().expect("MCP object").remove("type");
    }
    Ok(value)
}

#[async_trait]
impl AgentDriver for AcpDriver {
    async fn discover(
        &self,
        isolated: bool,
    ) -> Result<super::acp_discovery::AgentCatalog, RuntimeError> {
        AcpDriver::discover(self, isolated).await
    }
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        let input = match &req.system_prompt {
            Some(system) => format!("system: {system}\n\n{}", prompt(&req)?),
            None => prompt(&req)?,
        };
        let cmd = self.build_command(
            req.cwd.as_deref(),
            req.isolated,
            req.approval.ceiling(),
            &mounts(&req),
        )?;
        let mut process = JsonProcess::spawn(cmd)?;
        let methods = self.home_auth_methods.clone();
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            let mut session = String::new();
            let work = async {
                let init=process.request("initialize",json!({"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}})).await?;
                if init["protocolVersion"] != 1 {
                    return Err(RuntimeError::ProtocolError(
                        "unsupported ACP version".into(),
                    ));
                }
                if (!init["authMethods"].is_null() && !init["authMethods"].is_array())
                    || (!init["agentCapabilities"].is_null()
                        && !init["agentCapabilities"].is_object())
                {
                    return Err(RuntimeError::ProtocolError(
                        "invalid ACP capabilities".into(),
                    ));
                }
                let auth = methods.iter().find(|m| {
                    init["authMethods"].as_array().is_some_and(|a| {
                        a.iter().any(|v| {
                            v["id"] == m.as_str() && (v["type"].is_null() || v["type"] == "agent")
                        })
                    })
                });
                let resumed = req.resume_session_id.is_some()
                    && init["agentCapabilities"]["loadSession"] == true;
                let cwd = req.cwd.clone().unwrap_or(if req.isolated {
                    "/tmp".into()
                } else {
                    std::env::current_dir()?.to_string_lossy().into()
                });
                if !std::path::Path::new(&cwd).is_absolute() {
                    return Err(RuntimeError::IsolationError(
                        "ACP cwd must be absolute".into(),
                    ));
                }
                let bridge = if req.isolated {
                    None
                } else {
                    crate::mcp_bridge::bridge_command()
                };
                let capabilities = &init["agentCapabilities"]["mcpCapabilities"];
                let mcps = req
                    .mcps
                    .iter()
                    .map(|(name, server)| {
                        acp_mcp_server(name, server, capabilities, bridge, req.isolated)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut params = json!({"cwd":cwd,"mcpServers":mcps});
                if resumed {
                    params["sessionId"] = json!(req.resume_session_id);
                }
                let method = if resumed {
                    "session/load"
                } else {
                    "session/new"
                };
                let result = match process.request(method, params.clone()).await {
                    Err(RuntimeError::AuthenticationFailed) => {
                        let auth = auth.ok_or(RuntimeError::AuthenticationFailed)?;
                        process
                            .request("authenticate", json!({"methodId":auth}))
                            .await?;
                        process.request(method, params).await?
                    }
                    r => r?,
                };
                session = if resumed {
                    req.resume_session_id.clone().unwrap()
                } else {
                    text(&result, "sessionId")
                };
                if session.is_empty() {
                    return Err(RuntimeError::ProtocolError("missing ACP session id".into()));
                }
                if !resumed
                    || result.get("models").is_some()
                    || result.get("configOptions").is_some()
                {
                    select_model(&mut process, &result, &session, &req.model).await?;
                    if let Some(effort) = req.reasoning_effort.as_deref() {
                        select_thought_level(&mut process, &result, &session, &req.model, effort)
                            .await?;
                    }
                }
                let prompt_id = process
                    .start(
                        "session/prompt",
                        json!({"sessionId":session,"prompt":[{"type":"text","text":input}]}),
                    )
                    .await?;
                let mut context_usage = ContextUsage::default();
                loop {
                    let v = process.read_rpc().await?;
                    if v["id"] == prompt_id && v.get("method").is_none() {
                        let r = super::transport::response(&v)?;
                        if let Some(event) = token_usage(&r["usage"], context_usage) {
                            tx.send(event).await.map_err(|_| RuntimeError::Cancelled)?;
                        }
                        tx.send(TurnEvent::Done {
                            runtime_session_id: Some(session.clone()),
                            finish_reason: text(&r, "stopReason"),
                        })
                        .await
                        .map_err(|_| RuntimeError::Cancelled)?;
                        return Ok(());
                    }
                    let p = &v["params"];
                    let matches = p["sessionId"] == session;
                    if v.get("id").is_some() && v.get("method").is_some() {
                        if v["method"] == "session/request_permission" {
                            let tool = &p["toolCall"];
                            let allow = matches && acp_permission(&req, &tx, tool).await?;
                            let kind = if allow { "allow_once" } else { "reject_once" };
                            let option = p["options"]
                                .as_array()
                                .and_then(|a| a.iter().find(|v| v["kind"] == kind))
                                .and_then(|v| v["optionId"].as_str());
                            let outcome = if let Some(id) = option {
                                json!({"outcome":"selected","optionId":id})
                            } else {
                                json!({"outcome":"cancelled"})
                            };
                            process.send(json!({"jsonrpc":"2.0","id":v["id"],"result":{"outcome":outcome}})).await?;
                        } else {
                            process.send(json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":-32601,"message":"Method not found"}})).await?;
                        }
                    } else if v["method"] == "session/update" && matches {
                        let payload = &p["update"];
                        if payload["sessionUpdate"] == "usage_update" {
                            context_usage = ContextUsage::from(payload);
                        } else if let Some(event) = update(payload) {
                            tx.send(event).await.map_err(|_| RuntimeError::Cancelled)?;
                        }
                    }
                }
            };
            let result = tokio::select! {_=tx.closed()=>Err(RuntimeError::Cancelled),r=super::run_with_turn_deadline(work,std::time::Duration::from_secs(req.timeout_seconds),req.approvals.as_deref())=>r.flatten()};
            if let Err(e) = result {
                let _=process.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}})).await;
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
fn update(u: &Value) -> Option<TurnEvent> {
    match u["sessionUpdate"].as_str()? {
        "agent_message_chunk" => Some(TurnEvent::TextDelta {
            text: text(&u["content"], "text"),
            block: None,
        }),
        "agent_thought_chunk" => Some(TurnEvent::ThinkingDelta {
            text: text(&u["content"], "text"),
        }),
        "tool_call" => Some(tool_call(u)),
        "tool_call_update" => tool_result(u),
        _ => None,
    }
}

fn tool_call(update: &Value) -> TurnEvent {
    TurnEvent::ToolCall {
        id: text(update, "toolCallId"),
        name: text(update, "title"),
        kind: text(update, "kind"),
        title: text(update, "title"),
        status: text(update, "status"),
        input: update
            .get("rawInput")
            .filter(|input| !input.is_null())
            .cloned()
            .map(cap_tool_input),
    }
}

#[derive(PartialEq, Eq)]
enum ToolStatus {
    Completed,
    Failed,
}

fn tool_result(update: &Value) -> Option<TurnEvent> {
    let status = match update["status"].as_str()? {
        "completed" => ToolStatus::Completed,
        "failed" => ToolStatus::Failed,
        _ => return None,
    };
    let content = update["content"].as_array().map_or(&[][..], Vec::as_slice);
    let output = ToolOutput {
        text: output_text(content, &update["rawOutput"]),
        diffs: match status {
            ToolStatus::Completed => content.iter().filter_map(file_diff).collect(),
            ToolStatus::Failed => Vec::new(),
        },
        ..Default::default()
    };
    let output = (output != ToolOutput::default()).then(|| cap_tool_output(output));
    Some(TurnEvent::ToolResult {
        id: text(update, "toolCallId"),
        is_error: status == ToolStatus::Failed,
        summary: output
            .as_ref()
            .and_then(|output| output.text.clone())
            .unwrap_or_default(),
        output,
    })
}

fn output_text(content: &[Value], raw_output: &Value) -> Option<String> {
    let chunks: Vec<_> = content
        .iter()
        .filter_map(|item| {
            let block = &item["content"];
            if item["type"] == "content" && block["type"] == "text" {
                block["text"].as_str()
            } else {
                None
            }
        })
        .collect();
    if !chunks.is_empty() {
        return Some(chunks.join("\n"));
    }
    match raw_output {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        value => Some(value.to_string()),
    }
}

fn file_diff(item: &Value) -> Option<FileDiff> {
    if item["type"] != "diff" {
        return None;
    }
    Some(FileDiff {
        path: item["path"].as_str()?.to_owned(),
        old_text: item["oldText"].as_str().map(str::to_owned),
        new_text: item["newText"].as_str().map(str::to_owned),
        ..Default::default()
    })
}

#[derive(Default)]
struct ContextUsage {
    used: Option<u64>,
    size: Option<u64>,
}

impl From<&Value> for ContextUsage {
    fn from(update: &Value) -> Self {
        Self {
            used: update["used"].as_u64(),
            size: update["size"].as_u64(),
        }
    }
}

fn token_usage(totals: &Value, context: ContextUsage) -> Option<TurnEvent> {
    // 必須のターン合計が揃う場合だけ、コンテキスト使用量も送る。
    totals["inputTokens"]
        .as_u64()
        .or_else(|| totals["input_tokens"].as_u64())
        .or_else(|| totals["prompt_tokens"].as_u64())?;
    totals["outputTokens"]
        .as_u64()
        .or_else(|| totals["output_tokens"].as_u64())
        .or_else(|| totals["completion_tokens"].as_u64())?;
    let mut event = usage(totals);
    if let TurnEvent::Usage {
        context_tokens,
        context_window,
        ..
    } = &mut event
    {
        *context_tokens = context.used;
        *context_window = context.size;
    }
    Some(event)
}

pub(super) fn choices<'a>(options: &'a Value, out: &mut Vec<(&'a str, &'a str)>, key: &str) {
    if let Some(a) = options.as_array() {
        for v in a {
            if v.get("group").is_some() {
                choices(&v["options"], out, key);
            } else if let Some(id) = v[key].as_str() {
                out.push((id, v["name"].as_str().unwrap_or_default()));
            }
        }
    }
}
async fn select_model(
    p: &mut JsonProcess,
    result: &Value,
    sid: &str,
    model: &str,
) -> Result<(), RuntimeError> {
    let mut advertised = Vec::new();
    choices(
        &result["models"]["availableModels"],
        &mut advertised,
        "modelId",
    );
    let config = result["configOptions"].as_array().and_then(|a| {
        a.iter()
            .find(|v| v["type"] == "select" && (v["category"] == "model" || v["id"] == "model"))
    });
    let mut configured = Vec::new();
    if let Some(c) = config {
        choices(&c["options"], &mut configured, "value");
    }
    let exact = advertised
        .iter()
        .chain(&configured)
        .any(|(id, _)| *id == model);
    let mut ids: Vec<&str> = advertised
        .iter()
        .chain(&configured)
        .filter(|(id, name)| {
            if exact {
                *id == model
            } else {
                name.eq_ignore_ascii_case(model)
            }
        })
        .map(|(id, _)| *id)
        .collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        if let Some((base, level)) = model.rsplit_once('-')
            && configured.iter().any(|(id, _)| *id == base)
            && let Some(options) = result["configOptions"].as_array()
            && let Some(thought) = options.iter().find(|option| {
                let mut values = Vec::new();
                choices(&option["options"], &mut values, "value");
                option["type"] == "select"
                    && option["category"] == "thought_level"
                    && values.iter().any(|(id, _)| *id == level)
            })
        {
            let model_option = config.ok_or(RuntimeError::UnsupportedModel)?;
            let after_model = set_config(p, sid, options, &model_option["id"], base).await?;
            let confirmed = after_model
                .as_array()
                .ok_or(RuntimeError::UnsupportedModel)?;
            let after_thought = set_config(p, sid, confirmed, &thought["id"], level).await?;
            if after_thought.as_array().is_some_and(|a| {
                a.iter()
                    .any(|v| v["id"] == model_option["id"] && v["currentValue"] == base)
            }) {
                return Ok(());
            }
        }
        return Err(RuntimeError::UnsupportedModel);
    }
    if ids.len() != 1 {
        return Err(RuntimeError::UnsupportedModel);
    }
    let id = ids[0];
    if advertised.iter().any(|(i, _)| *i == id) {
        if result["models"]["currentModelId"] == id {
            return Ok(());
        }
        match p
            .request("session/set_model", json!({"sessionId":sid,"modelId":id}))
            .await
        {
            Ok(_) => return Ok(()),
            Err(RuntimeError::ProtocolError(ref s)) if s == "method unavailable" => {}
            Err(e) => return Err(e),
        }
    }
    if configured.iter().any(|(i, _)| *i == id) {
        let c = config.unwrap();
        if c["currentValue"] == id {
            return Ok(());
        }
        let r = p
            .request(
                "session/set_config_option",
                json!({"sessionId":sid,"configId":c["id"],"value":id}),
            )
            .await?;
        if r["configOptions"].as_array().is_some_and(|a| {
            a.iter()
                .any(|v| v["id"] == c["id"] && v["currentValue"] == id)
        }) {
            return Ok(());
        }
    }
    Err(RuntimeError::UnsupportedModel)
}

/// effort を `thought_level` の select に当てる。best-effort で、select が無い・値が無い・model ID が
/// すでに `-<effort>` を含むときは何もしない (旧来の挙動)。Console の組み合わせの厳密な検証は turn の前に済んでいる。
async fn select_thought_level(
    p: &mut JsonProcess,
    result: &Value,
    sid: &str,
    model: &str,
    effort: &str,
) -> Result<(), RuntimeError> {
    if model.ends_with(&format!("-{effort}")) {
        return Ok(());
    }
    let option = result["configOptions"].as_array().and_then(|a| {
        a.iter()
            .find(|v| v["type"] == "select" && v["category"] == "thought_level")
    });
    let Some(option) = option else {
        tracing::debug!("agent reports no thought_level option; effort ignored");
        return Ok(());
    };
    let mut values = Vec::new();
    choices(&option["options"], &mut values, "value");
    if !values.iter().any(|(id, _)| *id == effort) {
        tracing::debug!("effort is not a thought_level value of the agent; ignored");
        return Ok(());
    }
    // model の切り替え後は現在値が変わりうるため、古い currentValue を根拠に省略しない。
    let mut stale = option.clone();
    if let Some(object) = stale.as_object_mut() {
        object.remove("currentValue");
    }
    let options = [stale];
    set_config(p, sid, &options, &option["id"], effort)
        .await
        .map(|_| ())
}

async fn set_config(
    p: &mut JsonProcess,
    sid: &str,
    options: &[Value],
    id: &Value,
    value: &str,
) -> Result<Value, RuntimeError> {
    if options
        .iter()
        .any(|v| v["id"] == *id && v["currentValue"] == value)
    {
        return Ok(json!(options));
    }
    let result = p
        .request(
            "session/set_config_option",
            json!({"sessionId":sid,"configId":id,"value":value}),
        )
        .await?;
    if result["configOptions"].as_array().is_some_and(|a| {
        a.iter()
            .any(|v| v["id"] == *id && v["currentValue"] == value)
    }) {
        Ok(result["configOptions"].clone())
    } else {
        Err(RuntimeError::UnsupportedModel)
    }
}

/// 予約 MCP のツールは preset を見ずに許可し、それ以外は共通の判定に任せる。
pub(super) async fn acp_permission(
    req: &TurnRequest,
    tx: &tokio::sync::mpsc::Sender<TurnEvent>,
    tool: &Value,
) -> Result<bool, RuntimeError> {
    let title = text(tool, "title");
    let kind = text(tool, "kind");
    // ACP は MCP の出所を title でしか示さない。title は表示用なので、名前の完全一致に加え、
    // 実行・編集などの分類を持つ道具は対象にしない (偽の title で承認を省かせない)。
    if matches!(kind.as_str(), "" | "other")
        && acp_mcp_tool(&title)
            .is_some_and(|(server, name)| is_reserved_delegation_tool(req, server, name))
    {
        return Ok(true);
    }
    permission(req, tx, &text(tool, "toolCallId"), &title, &kind).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_raw_tool_data() {
        let oversized = "x".repeat(64 * 1024 + 1);
        let TurnEvent::ToolCall {
            input: Some(input), ..
        } = tool_call(&json!({"rawInput":{"value":oversized}}))
        else {
            panic!("expected raw tool input");
        };
        assert_eq!(
            input["value"],
            format!("{}…[truncated]", "x".repeat(64 * 1024))
        );
        let Some(TurnEvent::ToolResult {
            output: Some(output),
            ..
        }) = tool_result(&json!({"status":"completed","rawOutput":oversized}))
        else {
            panic!("expected raw tool output");
        };
        assert!(output.truncated);
        assert_eq!(output.text.unwrap().len(), 64 * 1024);
    }

    #[test]
    fn usage_requires_both_totals_and_tolerates_missing_context() {
        let context = ContextUsage::from(&json!({"size":"invalid"}));
        assert!(matches!(
            token_usage(&json!({"inputTokens":0,"outputTokens":2}), context),
            Some(TurnEvent::Usage {
                prompt_tokens: 0,
                completion_tokens: 2,
                context_tokens: None,
                context_window: None,
                ..
            })
        ));
        assert!(
            token_usage(
                &json!({"inputTokens":12}),
                ContextUsage::from(&json!({"used":42,"size":100})),
            )
            .is_none()
        );
    }
}

#[cfg(test)]
mod mcp_transport_tests {
    use super::*;

    #[test]
    fn http_bridge_is_used_only_as_a_host_fallback() {
        let url = "http://127.0.0.1:12345/v1/mcp";
        let headers = [("Authorization".into(), "Bearer test-secret".into())].into();
        let server = McpServer::Http {
            url: url.into(),
            headers,
        };
        let argv = ["/test/kotoyose-server".into(), "mcp-bridge".into()];
        let stdio = acp_mcp_server("kotoyose", &server, &Value::Null, Some(&argv), false).unwrap();
        assert_eq!(
            stdio,
            json!({
                "name": "kotoyose", "command": "/test/kotoyose-server", "args": ["mcp-bridge"],
                "env": [
                    {"name": "KOTOYOSE_MCP_BRIDGE_URL", "value": url},
                    {"name": "KOTOYOSE_MCP_BRIDGE_HEADERS", "value": "{\"Authorization\":\"Bearer test-secret\"}"}
                ]
            })
        );

        let http = acp_mcp_server(
            "kotoyose",
            &server,
            &json!({"http": true}),
            Some(&argv),
            true,
        )
        .unwrap();
        assert_eq!(
            http,
            json!({
                "type": "http", "name": "kotoyose", "url": url,
                "headers": [{"name": "Authorization", "value": "Bearer test-secret"}]
            })
        );
        for (bridge, isolated, reason) in [
            (None, false, "supports only stdio MCP"),
            (Some(argv.as_slice()), true, "unavailable in isolated runs"),
        ] {
            let error = acp_mcp_server(
                "kotoyose",
                &server,
                &json!({"http": false}),
                bridge,
                isolated,
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("kotoyose") && error.contains(reason));
            assert!(!error.contains("test-secret"));
        }
    }

    #[test]
    fn sse_requires_native_support_even_with_a_bridge_command() {
        let server = McpServer::Sse {
            url: "http://localhost/sse".into(),
            headers: Default::default(),
        };
        let argv = ["kotoyose-server".into(), "mcp-bridge".into()];
        assert!(acp_mcp_server("feed", &server, &Value::Null, Some(&argv), false).is_err());
        let sse =
            acp_mcp_server("feed", &server, &json!({"sse": true}), Some(&argv), false).unwrap();
        assert_eq!(sse["type"], "sse");
    }
}
