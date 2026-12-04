use super::{
    chat_context::{ExecutionContext, extract_prompt_text},
    chat_prepare::{PreparedCandidate, effective_skills_mode, expand_home},
};
use kotoyose_domain::{Driver, Placement, SkillsMode, Surface, approval::TurnApproval};
use kotoyose_runtime::{RuntimeError, TurnStream, skills::SkillTree};
use serde_json::{Value, json};

pub(super) async fn start_candidate(
    execution: &ExecutionContext,
    name: &str,
    prepared: PreparedCandidate,
) -> Result<TurnStream, RuntimeError> {
    let ExecutionContext { state, config, .. } = execution;
    let alias = &config.aliases[name];
    let connection = &config.connections[&alias.connection];
    let PreparedCandidate {
        request: req,
        approval_timeout_seconds,
        system,
        skill_trees,
        capability,
        declaration_sha256,
        ..
    } = prepared;
    match &alias.place {
        Placement::Child(child) => {
            use kotoyose_domain::{AuthConfig, DataPolicy};
            let mut preset = json!({
                "route": alias.connection,
                "on": format!("child:{child}"),
                "approval_timeout_seconds": approval_timeout_seconds,
                "bare": alias.bare, "allow_cwd_override": alias.allow_cwd_override,
                "cwd_allowed_roots": alias.cwd_allowed_roots, "mcp_refs": alias.mcps,
            });
            // preset の alias は規則を Child へ渡す。Child は Deny を自身でも拒否し、Ask は Host へ中継する。
            if let TurnApproval::Policy(policy) = req.approval {
                preset["approval_policy"] = json!(policy);
            }
            let ceiling = req.approval.ceiling();
            if connection.driver != Driver::Claude {
                let surface = if ceiling == Surface::Read {
                    "read"
                } else {
                    "write"
                };
                preset["agent"] = json!({"place": "host", "surface": surface});
            }
            if let Some(timeout) = alias.timeout_seconds {
                preset["timeout_seconds"] = json!(timeout);
            }
            if let Some(effort) = &req.reasoning_effort {
                preset["effort"] = json!(effort);
            }
            if ceiling == Surface::Full {
                preset["allow"] = json!({"full": true});
            }
            let mut route = json!({
                "driver": match connection.driver {
                    Driver::Codex => "codex.app-server", Driver::Claude => "claude.agent-sdk",
                    Driver::Acp => "cli.acp", Driver::Openai => "openai.chat",
                },
                "connection": alias.connection, "model": alias.model,
            });
            let mut child_connection = json!({
                "provider": connection.provider.as_deref().unwrap_or(match connection.driver {
                    Driver::Codex => "codex", Driver::Claude => "claude",
                    Driver::Acp | Driver::Openai => "openai",
                }),
                "kind": match connection.auth {
                    AuthConfig::Subscription { .. } => "subscription",
                    AuthConfig::ApiKey { .. } => "api_key",
                    AuthConfig::LocalLlm { .. } => "local_llm",
                },
                "on": format!("child:{child}"),
                "data_policy": match connection.data_policy {
                    DataPolicy::NoTraining => "no_training",
                    DataPolicy::TrainingAllowed => "trains",
                    DataPolicy::Unknown => "unknown",
                },
            });
            if connection.driver == Driver::Acp
                && let Some(profile) = &connection.provider
            {
                route["profile"] = json!(profile);
                child_connection["profile"] = json!(profile);
            }
            let supports_folders = state.child_hub.child_info(child).is_some_and(|info| {
                info.features
                    .iter()
                    .any(|f| f == kotoyose_protocol::SKILL_FOLDERS_FEATURE)
            });
            let (skills, skill_folders, extra) = child_skills(
                &skill_trees,
                supports_folders,
                effective_skills_mode(connection.driver, alias.skills_mode),
            );
            let start = kotoyose_protocol::TurnStartRequest {
                alias: name.to_owned(),
                conversation_key: Some(req.conversation_key.clone()),
                cwd: req.cwd.clone(),
                prompt: child_prompt(&req.messages),
                preset: Some(preset),
                route: Some(route),
                connection: Some(child_connection),
                prompts: Some(json!(system)),
                skills,
                skill_folders,
                capability,
                declaration_sha256,
                extra,
            };
            state
                .child_hub
                .dispatch_turn_with_approvals(child, start, req.approvals.clone(), req.approval)
                .await
        }
        Placement::Local | Placement::Isolated => {
            if let Some(driver) = state.drivers.get(&alias.connection) {
                state.runtime.run_with_driver(driver.as_ref(), req).await
            } else {
                let mut connection = connection.clone();
                expand_host_auth_paths(&mut connection.auth);
                let declarations = state.declarations.read().await.clone();
                state
                    .runtime
                    .run_turn_with_declarations(&connection, req, &declarations)
                    .await
            }
        }
    }
}
/// 子機へ送る skill。`skill-folders/1` を広告した子機にはツリーと注入方式を送り、子機側で展開させる。
/// それ以外の子機、またはツリーが転送上限を超える場合は、従来どおり `SKILL.md` の本文だけを送る。
pub(super) fn child_skills(
    trees: &[SkillTree],
    supports_folders: bool,
    mode: SkillsMode,
) -> (
    Option<Value>,
    Option<Vec<Value>>,
    serde_json::Map<String, Value>,
) {
    if supports_folders && !trees.is_empty() {
        let folders: Vec<Value> = trees.iter().map(text_only_folder).collect();
        let size = serde_json::to_vec(&folders).map_or(usize::MAX, |v| v.len());
        if size <= kotoyose_protocol::MAX_SKILL_FOLDERS_BYTES {
            let mut extra = serde_json::Map::new();
            extra.insert("skills_mode".into(), json!(mode));
            return (None, Some(folders), extra);
        }
        tracing::warn!(
            size,
            "skill files exceed the child transfer limit; sending SKILL.md text only"
        );
    }
    let skills = trees
        .iter()
        .map(|t| json!({"name": t.name, "text": t.main_text()}))
        .collect();
    (Some(Value::Array(skills)), None, Default::default())
}

/// 従来の子機は `files` の値を文字列としてだけ受け取るため、バイナリのファイルは送らない。
fn text_only_folder(tree: &SkillTree) -> Value {
    let omitted = tree.files.values().filter(|c| c.is_binary()).count();
    if omitted == 0 {
        return json!(tree);
    }
    tracing::warn!(
        skill = %tree.name,
        omitted,
        "binary skill files are not sent to the child over skill_folders"
    );
    let mut text = tree.clone();
    text.files.retain(|_, content| !content.is_binary());
    json!(text)
}

pub(crate) fn expand_host_auth_paths(auth: &mut kotoyose_domain::AuthConfig) {
    if let kotoyose_domain::AuthConfig::Subscription { config_dir, home } = auth {
        config_dir.iter_mut().chain(home).for_each(expand_home);
    }
}

fn child_prompt(messages: &[kotoyose_protocol::ChatMessage]) -> Value {
    use kotoyose_protocol::{ContentPart, MessageContent};
    let target = messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .or_else(|| messages.last());
    if let Some(message) = target
        && let MessageContent::Parts(parts) = &message.content
        && parts
            .iter()
            .any(|p| matches!(p, ContentPart::ImageUrl { .. }))
    {
        return json!({"parts":parts.iter().map(|part| match part {
            ContentPart::Text {text} => json!({"type":"text","text":text}),
            ContentPart::ImageUrl {image_url} => json!({
                "type":"image","url":image_url.url,"detail":image_url.detail
            }),
        }).collect::<Vec<_>>()});
    }
    json!({"text":extract_prompt_text(messages)})
}
