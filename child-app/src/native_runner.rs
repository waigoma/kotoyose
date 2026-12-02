//! mTLS の既存 mux に接続する、プロセスを持たない Rust runner。
mod collect;
pub(crate) mod declarations;
mod instructions;
mod login;
pub(crate) mod official;
#[cfg(any(windows, test))]
mod windows;

use crate::{
    VERSION,
    frame::{Frame, IPC, Operation},
    outbox::Outbox,
    runner::Event,
    state::{self, InstallSource, Policy, Settings},
};
use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use kotoyose_domain::{ApprovalMode, AuthConfig, Surface, TurnEvent};
use kotoyose_protocol::{ProviderDeclaration, StatusOperation, parse_declaration};
use kotoyose_runtime::{
    AcpDriver, AgentDriver, ApprovalRegistry, ClaudeDriver, CodexDriver, OpenAiDriver,
    RuntimeDispatcher, TurnApprovals, TurnRequest, installer, isolation,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinSet,
};

pub(crate) fn is_default() -> bool {
    true
}

/// Native で処理できる機能だけを hello に載せ、Python の存在に依存させない。
pub(crate) fn features(platform: &str, app_update: bool) -> Vec<&'static str> {
    let mut features = vec![
        "codex-turns",
        "login-status",
        "cli-login/1",
        "provider-data/1",
        "provider-data-official/1",
        "workspace-policy/1",
        "session-collect/1",
        "local-llm/1",
        kotoyose_protocol::SKILL_FOLDERS_FEATURE,
    ];
    if platform == "windows-x64" {
        features.push("provider-data-unrestricted/1");
    }
    if app_update {
        features.push(crate::update::FEATURE);
    }
    features
}

async fn emit(sender: &mpsc::Sender<Event>, frame: Frame) -> Result<()> {
    sender
        .send(Event::Read(Ok(Some(frame))))
        .await
        .context("runner receiver closed")
}

/// 既存 runner と同じ ready / terminal / stream_done 順序で応答する。
/// タスク集合の破棄は全ストリームを閉じ、runtime driver の cancel を発火させる。
pub(crate) async fn serve(
    home: PathBuf,
    pipe: Outbox,
    sender: mpsc::Sender<Event>,
    fingerprint: String,
) {
    let registry = Arc::new(ApprovalRegistry::default());
    let runtime = Arc::new(RuntimeDispatcher::default());
    let mut tasks = JoinSet::new();
    let mut cancel = HashMap::<u32, oneshot::Sender<()>>::new();
    let mut login_inputs = HashMap::<u32, mpsc::Sender<String>>::new();
    if emit(
        &sender,
        Frame::new(0, "runner_ready", json!({"ipc": IPC,"version":VERSION})),
    )
    .await
    .is_err()
    {
        return;
    }
    loop {
        tokio::select! {
            Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                if let Ok(id) = result { cancel.remove(&id); login_inputs.remove(&id); }
            }
            frame = pipe.next() => {
                let id = frame.envelope.stream;
                let kind = frame.envelope.kind.as_str();
                if kind == "runner_shutdown" {
                    tasks.abort_all();
                    while tasks.join_next().await.is_some() {}
                    let _ = emit(&sender, Frame::new(0,"runner_stopped",json!({}))).await;
                    return;
                }
                if kind == "runner_init" { continue; }
                if kind == "login_input" {
                    if let Some(input) = login_inputs.get(&id)
                        && let Ok(payload) = frame.payload()
                        && let Some(code) = payload["code"].as_str()
                        && let Ok(code) = kotoyose_runtime::login::validate_login_code(code) {
                        let _ = input.try_send(code);
                    }
                    continue;
                }
                if matches!(kind, "cancel" | "turn_cancel" | "release" | "status_cancel" | "session_collect_cancel" | "login_cancel" | "quota_cancel") {
                    if let Some(stop) = cancel.remove(&id) { let _ = stop.send(()); }
                    continue;
                }
                if kind == "permission_response" {
                    if let Ok(payload) = frame.payload()
                        && let (Some(request), Ok(decision)) = (payload["request_id"].as_str(), serde_json::from_value(payload["decision"].clone())) {
                        registry.decide(&format!("{fingerprint}:{id}"), request, decision);
                    }
                    continue;
                }
                let Some(operation) = Operation::start(kind) else { continue; };
                if cancel.contains_key(&id) { continue; }
                let (stop, stopped) = oneshot::channel();
                cancel.insert(id, stop);
                let (input, inputs) = mpsc::channel(4);
                if operation == Operation::Login { login_inputs.insert(id, input); }
                let home = home.clone();
                let sender = sender.clone();
                let fingerprint = fingerprint.clone();
                let registry = registry.clone();
                let runtime = runtime.clone();
                tasks.spawn_local(async move {
                    let work = execute(&home, &fingerprint, &frame, &sender, registry, runtime, inputs);
                    let result = tokio::select! {
                        _ = stopped => {
                            if operation == Operation::Login {
                                let _ = emit(&sender, Frame::new(id,"login_exit",json!({"returncode":-1,"success":false,"cancelled":true}))).await;
                            }
                            Ok(())
                        },
                        result = work => result,
                    };
                    if let Err(error) = result {
                        let message = if operation == Operation::Login {
                            kotoyose_runtime::login::sanitize_login_error(&error.to_string(), "login failed")
                        } else { kotoyose_storage::importer::redact(&error.to_string()) };
                        let _ = emit(&sender, operation.error(id, &message, "")).await;
                    }
                    let _ = emit(&sender, Frame::new(0,"runner_stream_done",json!({"stream":id}))).await;
                    id
                });
            }
        }
    }
}

fn policy(home: &Path) -> Result<Policy> {
    let policy = Policy::parse(&std::fs::read_to_string(home.join("policy.json"))?)?;
    policy.validate(home)?;
    Ok(policy)
}

fn turn_approvals(
    registry: Arc<ApprovalRegistry>,
    principal: String,
    preset: &Value,
) -> Result<TurnApprovals> {
    let timeout = match preset.get("approval_timeout_seconds") {
        Some(value) => Duration::from_secs(
            value
                .as_u64()
                .filter(|&seconds| seconds > 0)
                .context("approval_timeout_seconds must be a positive integer")?,
        ),
        None => registry.timeout(),
    };
    Ok(TurnApprovals::with_timeout(registry, principal, timeout))
}

async fn execute(
    home: &Path,
    fingerprint: &str,
    frame: &Frame,
    sender: &mpsc::Sender<Event>,
    registry: Arc<ApprovalRegistry>,
    runtime: Arc<RuntimeDispatcher>,
    inputs: mpsc::Receiver<String>,
) -> Result<()> {
    let policy = policy(home)?;
    let payload = frame.payload()?;
    let id = frame.envelope.stream;
    match Operation::start(&frame.envelope.kind) {
        Some(Operation::Login) => {
            login::run(home, fingerprint, &policy, &payload, sender, id, inputs).await
        }
        Some(Operation::Turn) => {
            let (driver, mut request) = resolve_turn(home, fingerprint, &policy, &payload)?;
            if payload["conversation_key"]
                .as_str()
                .is_none_or(str::is_empty)
            {
                request.conversation_key = format!("{fingerprint}:stream:{id}");
                runtime.sessions.remove(&request.conversation_key);
            }
            request.approvals = Some(Arc::new(turn_approvals(
                registry,
                format!("{fingerprint}:{id}"),
                &payload["preset"],
            )?));
            let mut stream = runtime.run_with_driver(driver.as_ref(), request).await?;
            let mut terminal = false;
            let mut text = String::new();
            while let Some(event) = stream.next().await {
                let (kind, body) = event_frame(event, &mut text)?;
                let kind = if kind == "result" && frame.envelope.kind == "turn_start" {
                    "done"
                } else {
                    kind
                };
                terminal = matches!(kind, "result" | "error" | "done");
                emit(sender, Frame::try_new(id, kind, body)?).await?;
                if terminal {
                    break;
                }
            }
            ensure!(terminal, "driver stream ended without completion");
            Ok(())
        }
        Some(Operation::Quota) => {
            let req = resolve_quota(home, fingerprint, &policy, &payload)?;
            let result = kotoyose_runtime::quota::probe_quota(&req).await;
            emit(
                sender,
                Frame::new(id, "quota_result", serde_json::to_value(result)?),
            )
            .await
        }
        Some(Operation::Status) => {
            let (command, spec) = resolve_status(home, fingerprint, &policy, &payload)?;
            let state = status(&command, &spec).await?;
            emit(
                sender,
                Frame::new(id, "status_result", json!({"state":state})),
            )
            .await
        }
        Some(Operation::SessionCollect) => {
            let user_home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from)
                .context("user home unavailable")?;
            collect::run(sender, id, &policy, &payload, &user_home).await
        }
        _ => bail!("operation is unavailable in the native runner"),
    }
}

fn string<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value[name]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("missing request field")
}

fn validate_cwd(path: &Path, roots: &[PathBuf]) -> Result<PathBuf> {
    #[cfg(windows)]
    return windows::validate_cwd(path, roots);
    #[cfg(not(windows))]
    Ok(isolation::validate_cwd(path, roots)?)
}

#[cfg(windows)]
pub(crate) fn launch_acp(args: &[std::ffi::OsString]) -> Result<i32> {
    windows::launch(args)
}

fn cwd(policy: &Policy, payload: &Value) -> Result<String> {
    // 未指定でも許可 root を使い、プロセス自身の cwd への暗黙フォールバックを防ぐ。
    let requested = payload["cwd"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| policy.workspace_roots.first().cloned())
        .context("cwd requires an allowed workspace root")?;
    let resolved = validate_cwd(&requested, &policy.workspace_roots)?;
    if let Some(roots) = payload["preset"]["cwd_allowed_roots"]
        .as_array()
        .filter(|r| !r.is_empty())
    {
        let roots = roots
            .iter()
            .map(|v| v.as_str().map(PathBuf::from).context("invalid cwd root"))
            .collect::<Result<Vec<_>>>()?;
        validate_cwd(&resolved, &roots)?;
    }
    Ok(resolved.to_string_lossy().into_owned())
}

fn allowed(policy: &Policy, names: &[&str]) -> Result<()> {
    ensure!(
        policy.adapters.iter().any(|a| names.contains(&a.as_str())),
        "provider or adapter is not allowed"
    );
    Ok(())
}

fn safe_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 48
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "invalid provider ID"
    );
    Ok(())
}

/// 承認ファイルの原文から検証し、要求された SHA・ホスト・OS・能力を照合する。
fn declaration(
    home: &Path,
    fingerprint: &str,
    id: &str,
    sha: Option<&str>,
    capability: &str,
) -> Result<ProviderDeclaration> {
    safe_id(id)?;
    let path = home
        .join("provider-declarations/approved")
        .join(format!("{id}.json"));
    for path in [
        home.join("provider-declarations"),
        home.join("provider-declarations/approved"),
        path.clone(),
    ] {
        ensure!(
            !std::fs::symlink_metadata(path)?.file_type().is_symlink(),
            "unsafe approval path"
        );
    }
    ensure!(
        std::fs::metadata(&path)?.len() <= 24 * 1024,
        "approval too large"
    );
    let approval: Value = state::read_json(&path)?;
    let row = parse_declaration(string(&approval, "document")?.as_bytes())?;
    ensure!(
        row.id == id
            && approval["sha256"] == row.sha256
            && sha.is_none_or(|sha| sha == row.sha256)
            && approval["host_fingerprint"] == fingerprint
            && approval["platform"] == crate::declarations::platform_key(),
        "unapproved or changed provider declaration"
    );
    let approved = approval["capability"].as_str().unwrap_or("");
    let supports = |max: &str| match capability {
        "read" => matches!(max, "read" | "write" | "mcp"),
        "write" => matches!(max, "write" | "mcp"),
        "mcp" => max == "mcp",
        "unrestricted" => max == "unrestricted",
        _ => false,
    };
    ensure!(supports(approved), "provider capability is not approved");
    let platform = row
        .platforms
        .iter()
        .find(|p| {
            p.os == if cfg!(target_os = "macos") {
                "darwin"
            } else {
                std::env::consts::OS
            } && p.arch
                == match std::env::consts::ARCH {
                    "x86_64" => "x64",
                    "aarch64" => "arm64",
                    a => a,
                }
        })
        .context("unsupported provider platform")?;
    let maximum = match platform.max_capability {
        kotoyose_protocol::Capability::Read => "read",
        kotoyose_protocol::Capability::Write => "write",
        kotoyose_protocol::Capability::Mcp => "mcp",
        kotoyose_protocol::Capability::Unrestricted => "unrestricted",
    };
    ensure!(
        supports(maximum),
        "provider capability exceeds platform maximum"
    );
    Ok(row)
}

fn approved_declaration(
    home: &Path,
    fingerprint: &str,
    id: &str,
    sha: Option<&str>,
) -> Result<ProviderDeclaration> {
    safe_id(id)?;
    let path = home
        .join("provider-declarations/approved")
        .join(format!("{id}.json"));
    ensure!(
        std::fs::metadata(&path)?.len() <= 24 * 1024,
        "approval too large"
    );
    let approval: Value = state::read_json(&path)?;
    let capability = string(&approval, "capability")?;
    declaration(home, fingerprint, id, sha, capability)
}

fn artifact_root(home: &Path) -> PathBuf {
    home.join("tools/provider-data-v2")
}

fn resolve_turn(
    home: &Path,
    fingerprint: &str,
    policy: &Policy,
    payload: &Value,
) -> Result<(Box<dyn AgentDriver>, TurnRequest)> {
    let route = &payload["route"];
    let preset = &payload["preset"];
    let driver = string(route, "driver")?;
    let model = route["model"]
        .as_str()
        .or(preset["model"].as_str())
        .or(payload["model"].as_str())
        .context("missing model")?
        .to_owned();
    let cwd = if matches!(driver, "openai" | "openai.chat")
        && payload["cwd"].as_str().is_none_or(str::is_empty)
        && policy.workspace_roots.is_empty()
    {
        None
    } else {
        Some(cwd(policy, payload)?)
    };
    let surface: Surface = serde_json::from_value(
        preset["agent"]["surface"]
            .as_str()
            .map(|s| json!(s))
            .unwrap_or(json!("read")),
    )?;
    let approval: ApprovalMode = serde_json::from_value(
        preset["approval"]
            .as_str()
            .map(|s| json!(s))
            .unwrap_or(json!("client")),
    )?;
    let mut mcps = BTreeMap::new();
    if let Some(refs) = preset["mcp_refs"].as_array() {
        for name in refs {
            let name = name.as_str().context("invalid MCP reference")?;
            let key = name.strip_prefix("child:").unwrap_or(name);
            let spec = policy
                .mcp
                .get(key)
                .context("MCP is not allowed by child policy")?;
            mcps.insert(key.to_owned(), serde_json::from_value(spec.clone())?);
        }
    }
    ensure!(
        payload.get("host_mcps").is_none(),
        "host MCP relay is unavailable in native runner"
    );
    let auth = AuthConfig::Subscription {
        config_dir: None,
        home: None,
    };
    let resolved: Box<dyn AgentDriver> = match driver {
        "claude" | "claude.agent" | "claude.agent-sdk" => {
            allowed(policy, &["claude", "claude.agent", "claude.agent-sdk"])?;
            ensure!(
                payload.get("declaration_sha256").is_none(),
                "unexpected declaration"
            );
            let mut driver = ClaudeDriver::new(auth);
            driver.binary = official::resolve_native_cli(home, "claude", "claude")
                .to_string_lossy()
                .into_owned();
            Box::new(driver)
        }
        "codex" | "codex.app_server" | "codex.app-server" => {
            allowed(policy, &["codex", "codex.app_server", "codex.app-server"])?;
            ensure!(
                payload.get("declaration_sha256").is_none(),
                "unexpected declaration"
            );
            ensure!(
                surface != Surface::Full
                    || matches!(
                        policy.codex_sandbox_max,
                        state::CodexSandbox::DangerFullAccess
                    ),
                "surface exceeds child sandbox policy"
            );
            ensure!(
                surface == Surface::Read
                    || !matches!(policy.codex_sandbox_max, state::CodexSandbox::ReadOnly),
                "surface exceeds child sandbox policy"
            );
            let mut driver = CodexDriver::new(auth);
            driver.binary = official::resolve_native_cli(home, "codex", "codex")
                .to_string_lossy()
                .into_owned();
            Box::new(driver)
        }
        "acp" | "cli.acp" => {
            let id = route["provider"]
                .as_str()
                .or(route["profile"].as_str())
                .or(payload["connection"]["provider"].as_str())
                .context("missing provider")?;
            let sha = string(payload, "declaration_sha256")?;
            ensure!(
                surface != Surface::Read || mcps.is_empty(),
                "data provider MCP requires write surface"
            );
            let capability = if payload["capability"] == "unrestricted" || surface == Surface::Full
            {
                ensure!(
                    preset["allow"]["full"] == true
                        && matches!(surface, Surface::Write | Surface::Full),
                    "unrestricted requires explicit full approval and write surface"
                );
                ensure!(
                    preset.get("tools").is_none()
                        && preset["deny"].as_array().is_none_or(Vec::is_empty),
                    "unrestricted cannot enforce tools or deny"
                );
                "unrestricted"
            } else if !mcps.is_empty() {
                "mcp"
            } else if surface == Surface::Write {
                "write"
            } else {
                "read"
            };
            ensure!(
                payload["capability"]
                    .as_str()
                    .is_none_or(|c| c == capability),
                "capability does not match surface"
            );
            let row = declaration(home, fingerprint, id, Some(sha), capability)?;
            let mut names = vec![row.id.as_str(), row.profile_id.as_str()];
            names.extend(row.aliases.iter().map(String::as_str));
            allowed(policy, &names)?;
            // runtime ACP は宣言の private-home / Landlock を強制できないため、安全側で拒否する。
            ensure!(
                row.isolation.is_none() || (cfg!(windows) && capability == "unrestricted"),
                "provider isolation is not supported by the native ACP driver"
            );
            let acp = row.acp.as_ref().context("provider is not ACP")?;
            let args = match if capability == "unrestricted" {
                Surface::Full
            } else {
                surface
            } {
                Surface::Read => &acp.read_argv,
                Surface::Write => &acp.write_argv,
                Surface::Full => &acp.unrestricted_argv,
            }
            .as_ref()
            .context("surface has no declared ACP arguments")?;
            let settings = Settings::load(home).unwrap_or_default();
            let mut command = official::resolve_declaration_command(home, &row, &settings)?.argv;
            command.extend(args.iter().map(|a| a.replace("{model}", &model)));
            #[cfg(windows)]
            let command = windows::wrap(command)?;
            let mut driver = AcpDriver::new(command);
            driver.home_auth_methods = acp.home_auth_methods.clone();
            Box::new(driver)
        }
        "openai" | "openai.chat" => {
            let name = payload["connection"]["local_llm"]
                .as_str()
                .or(payload["connection"]["id"].as_str())
                .or(payload["connection"]["name"].as_str())
                .or(preset["connection"].as_str())
                .context("missing local_llm connection ID")?;
            let entry = policy
                .local_llm
                .get(name)
                .context("local_llm connection is not allowed")?;
            ensure!(
                entry.models.contains(&model),
                "local_llm model is not allowed"
            );
            ensure!(
                mcps.is_empty() && surface == Surface::Read,
                "local_llm requires read surface without MCP"
            );
            Box::new(OpenAiDriver::new(AuthConfig::LocalLlm {
                base_url: entry.url.clone(),
            }))
        }
        _ => bail!("unsupported native driver"),
    };
    let messages = if let Some(messages) = payload
        .get("messages")
        .or(payload["prompt"].get("messages"))
    {
        serde_json::from_value(messages.clone())?
    } else if let Some(parts) = payload["prompt"]["parts"].as_array() {
        let content = parts.iter().map(|part| match part["type"].as_str() {
            Some("image") => json!({"type":"image_url","image_url":{"url":part["url"],"detail":part["detail"]}}),
            _ => json!({"type":"text","text":part["text"]}),
        }).collect::<Vec<_>>();
        serde_json::from_value(json!([{"role":"user","content":content}]))?
    } else {
        let text = payload["prompt"]["text"]
            .as_str()
            .or(payload["prompt"].as_str())
            .or(payload["text"].as_str())
            .context("missing prompt")?;
        serde_json::from_value(json!([{"role":"user","content":text}]))?
    };
    Ok((
        resolved,
        TurnRequest {
            conversation_key: format!(
                "{fingerprint}:{driver}:{}:{}:{}:{}",
                payload["alias"].as_str().unwrap_or(""),
                cwd.as_deref().unwrap_or(""),
                route["profile"].as_str().unwrap_or(""),
                payload["conversation_key"].as_str().unwrap_or("")
            ),
            alias_name: payload["alias"].as_str().unwrap_or("").into(),
            model,
            messages,
            cwd,
            reasoning_effort: preset["effort"]
                .as_str()
                .or(preset["reasoning_effort"].as_str())
                .map(str::to_owned),
            surface,
            approval,
            timeout_seconds: preset["timeout_seconds"]
                .as_u64()
                .unwrap_or(300)
                .clamp(1, 3600),
            resume_session_id: payload["resume_session_id"].as_str().map(str::to_owned),
            system_prompt: instructions::system_prompt(
                home,
                payload,
                !matches!(driver, "openai" | "openai.chat"),
            )?,
            mcps,
            resolved_secret: None,
            approvals: None,
            isolated: false,
            read_only_mounts: Vec::new(),
        },
    ))
}

fn event_frame(event: TurnEvent, text: &mut String) -> Result<(&'static str, Value)> {
    let body = serde_json::to_value(&event)?;
    Ok(match event {
        TurnEvent::TextDelta { text: delta } => {
            ensure!(
                text.len() + delta.len() <= crate::frame::MAX_RECORD / 2,
                "turn text exceeds result capacity"
            );
            text.push_str(&delta);
            ("delta", json!({"text":delta}))
        }
        TurnEvent::ToolCall { .. } => ("tool_call", body),
        TurnEvent::PermissionRequest { .. } => ("permission_request", body),
        TurnEvent::Done {
            runtime_session_id,
            finish_reason,
        } => (
            "result",
            json!({"text":text,"runtime_session_id":runtime_session_id,"finish_reason":finish_reason}),
        ),
        TurnEvent::Error { .. } => ("error", body),
        _ => ("turn_event", body),
    })
}

/// PATH と Windows の既定保存先を探す。未検出時は元のコマンド名を返す。
pub(crate) fn cli_binary(name: &str) -> PathBuf {
    if let Some(path) = state::path_executable(name) {
        return path;
    }
    #[cfg(windows)]
    if let Some(path) = windows::cli_candidates(name, |key| std::env::var_os(key))
        .into_iter()
        .find(|path| path.is_file())
    {
        return path;
    }
    name.into()
}

fn provider_command(
    home: &Path,
    fingerprint: &str,
    policy: &Policy,
    payload: &Value,
    provider: &str,
) -> Result<Vec<String>> {
    match provider {
        "claude" => allowed(policy, &["claude", "claude.agent", "claude.agent-sdk"])?,
        "codex" => allowed(policy, &["codex", "codex.app_server", "codex.app-server"])?,
        _ => {
            let id = provider_declaration_id(home, payload, provider);
            allowed(policy, &[id, provider, "cli.acp", "acp"])?;
        }
    }
    provider_binary(home, fingerprint, payload, provider)
}

fn provider_binary(
    home: &Path,
    fingerprint: &str,
    payload: &Value,
    provider: &str,
) -> Result<Vec<String>> {
    if matches!(provider, "claude" | "codex") {
        return Ok(vec![
            official::resolve_native_cli(home, provider, provider)
                .to_string_lossy()
                .into_owned(),
        ]);
    }
    let id = provider_declaration_id(home, payload, provider);
    safe_id(id)?;
    if home
        .join("provider-declarations/approved")
        .join(format!("{id}.json"))
        .exists()
    {
        let row = approved_declaration(
            home,
            fingerprint,
            id,
            payload["declaration_sha256"].as_str(),
        )?;
        let settings = Settings::load(home).unwrap_or_default();
        return Ok(official::resolve_declaration_command(home, &row, &settings)?.argv);
    }
    let binary = match provider {
        "antigravity" => "agy",
        "cursor" => "agent",
        p => p,
    };
    Ok(vec![cli_binary(binary).to_string_lossy().into_owned()])
}

fn provider_declaration_id<'a>(home: &Path, payload: &'a Value, provider: &'a str) -> &'a str {
    if let Some(profile) = payload["profile"].as_str() {
        return profile;
    }
    let id = match provider {
        "antigravity" => "agy-cli",
        "cursor" => "cursor-cli",
        "grok" => "grok-build",
        _ => return provider,
    };
    if crate::declarations::has_approval_file(home, id) {
        id
    } else {
        provider
    }
}

fn probe_env() -> BTreeMap<String, String> {
    let mut env = isolation::safe_env()
        .into_iter()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    for key in [
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "GROK_HOME",
        "CURSOR_CONFIG_DIR",
    ] {
        if let Ok(value) = std::env::var(key) {
            env.insert(key.into(), value);
        }
    }
    #[cfg(windows)]
    if let Ok(value) = std::env::var("USERPROFILE") {
        env.insert("HOME".into(), value);
    }
    env
}

fn resolve_quota(
    home: &Path,
    fingerprint: &str,
    policy: &Policy,
    payload: &Value,
) -> Result<kotoyose_runtime::quota::QuotaProbeRequest> {
    use kotoyose_runtime::quota::{QuotaProbeRequest, normalize_provider, pinned_quota_command};
    let provider = normalize_provider(string(payload, "provider")?);
    let pinned = pinned_quota_command(&provider).context("unsupported quota provider")?;
    ensure!(
        payload.get("command") == Some(&json!(pinned)),
        "quota command does not match pinned command"
    );
    let command = provider_command(home, fingerprint, policy, payload, &provider)?;
    let env = probe_env();
    let auth_file = if provider == "codex" {
        env.get("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                    .map(|p| PathBuf::from(p).join(".codex"))
            })
            .map(|p| p.join("auth.json"))
    } else {
        None
    };
    Ok(QuotaProbeRequest {
        timeout: Duration::from_secs(if matches!(provider.as_str(), "claude" | "antigravity") {
            35
        } else {
            20
        }),
        provider,
        binary: command[0].clone().into(),
        prefix_args: command[1..].to_vec(),
        env,
        auth_file,
        fetch_quota: true,
    })
}

pub(crate) fn declaration_login_status(
    home: &Path,
    id: &str,
) -> Result<(Vec<String>, StatusOperation, String)> {
    let fingerprint = state::Host::load(home)?.fingerprint;
    let row = approved_declaration(home, &fingerprint, id, None)?;
    ensure!(!row.status.argv.is_empty(), "empty status command");
    let mut argv = official::resolve_declaration_command(
        home,
        &row,
        &Settings::load(home).unwrap_or_default(),
    )?
    .argv;
    let login = argv
        .iter()
        .chain(&row.login.argv)
        .map(|arg| terminal_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let login = if cfg!(windows) && login.starts_with('\'') {
        format!("& {login}")
    } else {
        login
    };
    argv.extend(row.status.argv.iter().cloned());
    Ok((argv, row.status, login))
}

fn terminal_arg(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/_-.=:".contains(&byte))
    {
        return arg.to_owned();
    }
    let escaped = if cfg!(windows) {
        arg.replace('\'', "''")
    } else {
        arg.replace('\'', "'\\''")
    };
    format!("'{escaped}'")
}

pub(crate) fn builtin_status(provider: &str) -> Option<StatusOperation> {
    let (argv, field): (&[&str], Option<&str>) = match provider {
        "claude" => (&["auth", "status", "--json"], Some("loggedIn")),
        "codex" => (&["login", "status"], None),
        "cursor" => (&["status", "--format", "json"], Some("isAuthenticated")),
        "grok" => (&["models"], None),
        "antigravity" => (&["auth", "status"], None),
        _ => return None,
    };
    Some(StatusOperation {
        argv: argv.iter().map(|s| (*s).into()).collect(),
        timeout_seconds: 15,
        signed_out_pattern: Some("(?i)not logged in|not authenticated".into()),
        success_json_field: field.map(str::to_owned),
        success_json_value: field.map(|_| json!(true)),
    })
}

pub(crate) fn supports_login_status(spec: &StatusOperation) -> bool {
    spec.success_json_field.is_some() || spec.argv == ["login", "status"]
}

fn resolve_status(
    home: &Path,
    fingerprint: &str,
    policy: &Policy,
    payload: &Value,
) -> Result<(Vec<String>, StatusOperation)> {
    let normalized = kotoyose_runtime::quota::normalize_provider(string(payload, "provider")?);
    let provider = normalized.as_str();
    let (mut command, spec) = if let Some(spec) = builtin_status(provider) {
        let command = provider_command(home, fingerprint, policy, payload, provider)?;
        (command, spec)
    } else {
        let id = payload["profile"].as_str().unwrap_or(provider);
        let row = approved_declaration(
            home,
            fingerprint,
            id,
            payload["declaration_sha256"].as_str(),
        )?;
        allowed(policy, &[provider, &row.id, &row.profile_id])?;
        (
            official::resolve_declaration_command(
                home,
                &row,
                &Settings::load(home).unwrap_or_default(),
            )?
            .argv,
            row.status,
        )
    };
    if let Some(requested) = payload.get("command") {
        ensure!(
            *requested == json!(spec.argv),
            "status command does not match declaration"
        );
    }
    command.extend(spec.argv.iter().cloned());
    #[cfg(windows)]
    let command = windows::wrap(command)?;
    Ok((command, spec))
}

#[derive(Clone, Copy)]
enum StatusMode {
    Runner,
    LoginCheck,
}

pub(crate) async fn login_status(
    command: &[String],
    spec: &StatusOperation,
) -> Result<&'static str> {
    ensure!(
        supports_login_status(spec),
        "status does not establish login state"
    );
    probe_status(command, spec, StatusMode::LoginCheck).await
}

async fn status(command: &[String], spec: &StatusOperation) -> Result<&'static str> {
    probe_status(command, spec, StatusMode::Runner).await
}

async fn probe_status(
    command: &[String],
    spec: &StatusOperation,
    mode: StatusMode,
) -> Result<&'static str> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    let mut cmd = tokio::process::Command::new(command.first().context("empty status command")?);
    cmd.args(&command[1..])
        .env_clear()
        .envs(probe_env())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd.spawn()?;
    let mut stdout = child.stdout.take().context("status stdout")?;
    let mut stderr = child.stderr.take().context("status stderr")?;
    let work = async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut stdout = (&mut stdout).take(65537);
        let mut stderr = (&mut stderr).take(65537);
        let (a, b, c) = tokio::join!(
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut err),
            child.wait()
        );
        a?;
        b?;
        let exit = c?;
        if matches!(mode, StatusMode::LoginCheck) {
            ensure!(
                exit.code().is_some(),
                "status command terminated without an exit code"
            );
        }
        ensure!(
            out.len() <= 65536 && err.len() <= 65536,
            "status output too large"
        );
        classify_status(exit.success(), &out, &err, spec, mode)
    };
    tokio::time::timeout(Duration::from_secs(u64::from(spec.timeout_seconds)), work)
        .await
        .context("status timed out")?
}

fn classify_status(
    success: bool,
    stdout: &[u8],
    stderr: &[u8],
    spec: &StatusOperation,
    mode: StatusMode,
) -> Result<&'static str> {
    if let Some(pattern) = &spec.signed_out_pattern {
        let pattern = regex::Regex::new(pattern)?;
        if pattern.is_match(&String::from_utf8_lossy(stdout))
            || pattern.is_match(&String::from_utf8_lossy(stderr))
        {
            return Ok("logged_out");
        }
    }
    if let Some(field) = &spec.success_json_field {
        let value: Value = serde_json::from_slice(stdout).context("invalid status JSON")?;
        let actual = value.get(field);
        let expected = spec.success_json_value.as_ref();
        if success && actual.is_some() && actual == expected {
            return Ok("logged_in");
        }
        if matches!(mode, StatusMode::LoginCheck) {
            ensure!(
                expected == Some(&Value::Bool(true)) && actual == Some(&Value::Bool(false)),
                "status JSON does not establish login state"
            );
        }
        return Ok("logged_out");
    }
    Ok(if success { "logged_in" } else { "logged_out" })
}

/// 承認された pin を使って、展開前後と固定引数のファイルを検証する。
pub(crate) fn install_artifact(
    home: &Path,
    fingerprint: &str,
    id: &str,
    sha: &str,
    bytes: &[u8],
) -> Result<PathBuf> {
    let row = approved_declaration(home, fingerprint, id, Some(sha))?;
    let root = artifact_root(home);
    // Windows の継承不備は展開や改名を失敗させるため、親の tools から順に修復する。
    for directory in [home.join("tools"), root.clone()] {
        state::ensure_private_dir(&directory).context("cannot secure provider artifact store")?;
    }
    Ok(installer::install_bytes(&row, bytes, &root)?)
}

fn hash(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn default_install_mode(
    platform: &kotoyose_protocol::PlatformPin,
    source: Option<InstallSource>,
) -> &'static str {
    if platform.official_installer.is_some()
        && !(source == Some(InstallSource::Pinned) && platform.install.is_some())
    {
        "official"
    } else {
        "pinned"
    }
}

/// ローカル UI から選択した方式で承認済み CLI をインストールする。
pub(crate) async fn install(home: &Path, id: &str, sha: &str, mode: Option<&str>) -> Result<Value> {
    ensure!(
        matches!(mode, None | Some("official" | "pinned")),
        "unknown install mode"
    );
    let fingerprint = state::Host::load(home)?.fingerprint;
    let row = approved_declaration(home, &fingerprint, id, Some(sha))?;
    let platform = declarations::platform(&row).context("unsupported platform")?;
    let mode = match mode {
        Some(mode) => mode,
        None => {
            let settings = Settings::load(home).unwrap_or_default();
            let source = official::install_config(&settings, &row.id, &row.profile_id)
                .map(|config| config.source);
            default_install_mode(platform, source)
        }
    };
    if mode == "official" {
        let official_installer = platform
            .official_installer
            .as_ref()
            .context("no official installer for this platform")?;
        let result = official::run_official_installer(official_installer).await;
        official::invalidate_version_cache(None);
        let result = result?;
        let (resolved_path, version) = official::installed_version(home, &row).await?;
        let view = local_declaration_preview(home).await?;
        return Ok(json!({
            "ok": result.ok, "mode": "official", "output": result.output, "exit_code": result.exit_code,
            "installed": resolved_path.is_some(), "resolved_path": resolved_path, "version": version,
            "offers": view["offers"],
        }));
    }
    let url = platform
        .install
        .as_ref()
        .context("no pinned install for this platform")?
        .urls
        .first()
        .context("missing artifact URL")?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(90))
        .build()?;
    let response = client.get(url).send().await?.error_for_status()?;
    ensure!(
        response
            .content_length()
            .is_none_or(|n| n <= 512 * 1024 * 1024),
        "artifact too large"
    );
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        ensure!(
            bytes.len() + chunk.len() <= 512 * 1024 * 1024,
            "artifact too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    let home = home.to_owned();
    let id = id.to_owned();
    let sha = sha.to_owned();
    tokio::task::spawn_blocking(move || install_artifact(&home, &fingerprint, &id, &sha, &bytes))
        .await??;
    official::invalidate_version_cache(None);
    Ok(json!({"installed":true, "ok":true, "mode":"pinned"}))
}

/// 承認された宣言と SHA を照合し、Child のローカル操作から CLI を更新する。
pub(crate) async fn update_declaration(home: &Path, id: &str, sha: &str) -> Result<Value> {
    let fingerprint = state::Host::load(home)?.fingerprint;
    let row = approved_declaration(home, &fingerprint, id, Some(sha))?;
    let result = official::run_local_update(home, &row).await?;
    let view = local_declaration_preview(home).await?;
    Ok(json!({
        "ok": result.ok, "output": result.output, "previous_version": result.previous_version,
        "version": result.version, "resolved_path": result.resolved_path, "offers": view["offers"],
    }))
}

async fn local_declaration_preview(home: &Path) -> Result<Value> {
    let home = home.to_owned();
    tokio::task::spawn_blocking(move || declarations::preview(&home)).await?
}

#[cfg(test)]
mod tests;

pub(crate) fn installed_providers(home: &Path) -> Vec<Value> {
    declarations::advertised(home)
}
