//! 要求 payload から driver と TurnRequest を組み立てる (純粋な移設)。
#[cfg(windows)]
use super::windows;
use super::{allowed, declaration, instructions, official, state, string};
use crate::state::{Policy, Settings};
use anyhow::{Context, Result, bail, ensure};
use kotoyose_domain::{
    ApprovalMode, AuthConfig, Surface,
    approval::{ApprovalPolicy, TurnApproval},
};
use kotoyose_runtime::{
    AcpDriver, AgentDriver, ClaudeDriver, CodexDriver, OpenAiDriver, TurnRequest,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(super) fn validate_cwd(path: &Path, roots: &[PathBuf]) -> Result<PathBuf> {
    #[cfg(windows)]
    return windows::validate_cwd(path, roots);
    #[cfg(not(windows))]
    Ok(kotoyose_runtime::isolation::validate_cwd(path, roots)?)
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

/// turn の承認方式。Host が規則を送った場合はそれを使い、旧 Host の要求は従来の種別単位の判定にする。
/// 規則の上限は Child が実際に使う surface を超えない。壊れた規則は既定へ戻さず拒否する。
fn turn_approval(preset: &Value, surface: Surface, approval: ApprovalMode) -> Result<TurnApproval> {
    let Some(rules) = preset.get("approval_policy").filter(|v| !v.is_null()) else {
        return Ok(TurnApproval::Legacy { surface, approval });
    };
    let mut policy: ApprovalPolicy =
        serde_json::from_value(rules.clone()).context("invalid approval_policy")?;
    policy.ceiling = policy.ceiling.min(surface);
    Ok(TurnApproval::Policy(policy))
}

pub(super) fn resolve_turn(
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
    let approval = turn_approval(preset, surface, approval)?;
    let mut mcps = BTreeMap::new();
    if let Some(refs) = preset["mcp_refs"].as_array() {
        for name in refs {
            let name = name.as_str().context("invalid MCP reference")?;
            let key = name.strip_prefix("child:").unwrap_or(name);
            if key == kotoyose_domain::delegation::RESERVED_MCP
                && payload.get("delegation").is_some()
            {
                continue;
            }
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
            approval,
            timeout_seconds: preset["timeout_seconds"]
                .as_u64()
                .unwrap_or(300)
                .clamp(1, 86_400),
            fork_from: payload
                .get("fork_from")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?,
            turn_reference: Default::default(),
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
