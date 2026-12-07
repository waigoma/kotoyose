use super::{
    chat_context::ExecutionContext,
    chat_headers::{Delivery, flag},
};
use crate::{
    delegation::GrantSpec,
    error::AppError,
    state::AppState,
    turns::{ContextBreakdown, context_breakdown},
};
use axum::http::StatusCode;
use kotoyose_domain::{
    ClientPolicy, Driver, Placement, SkillsMode, Surface,
    approval::{TurnApproval, alias_approval, alias_ceiling, restricted_approval},
    policy::{path_within, validate_cwd},
};
use kotoyose_runtime::{TurnApprovals, TurnRequest, skills::SkillTree};
use kotoyose_storage::SessionDetail;
use std::sync::Arc;

pub(super) struct PreparedCandidate {
    pub request: TurnRequest,
    pub rewind_history: RewindHistory,
    pub approval_timeout_seconds: u64,
    pub context: ContextBreakdown,
    pub system: Vec<String>,
    pub handoff: Option<String>,
    pub skill_trees: Vec<SkillTree>,
    pub capability: Option<String>,
    pub declaration_sha256: Option<String>,
    pub output_secrets: Vec<String>,
    /// この候補のために発行した委譲の grant。候補が起動に失敗したら失効させる。
    pub grant: Option<std::sync::Arc<crate::delegation::Grant>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RewindHistory {
    None,
    Included,
}

pub(super) async fn prepare_candidate(
    execution: &ExecutionContext,
    name: &str,
    conversation: &str,
    cache_key: &str,
    existing: Option<&SessionDetail>,
    policy: Option<&ClientPolicy>,
    strategy: super::rewind::Strategy,
) -> Result<PreparedCandidate, AppError> {
    let ExecutionContext {
        state,
        config,
        body,
        headers,
        delivery,
        owner,
        session_grants,
        ..
    } = execution;
    let alias = &config.aliases[name];
    let on_child = matches!(alias.place, Placement::Child(_));
    let connection = &config.connections[&alias.connection];
    // Host の実行では、学習利用の恐れがある接続へ workspace・MCP・skill・書込権限を渡さない。
    let restricted = !on_child && !connection.data_policy.allows_capabilities();
    if restricted && body.cwd.is_some() {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            "cwd is not allowed by the connection data policy",
        ));
    }
    // 制限時は個別承認が surface を超える操作を許可できないよう、承認なしの読み取り専用に固定する。
    let approval = if restricted {
        restricted_approval(alias)
    } else {
        alias_approval(alias)
    };
    let surface = approval.ceiling();
    let (declaration_sha256, capability) = if let Placement::Child(child) = &alias.place {
        child_capability(state, child, alias, &config.connections[&alias.connection]).await?
    } else {
        (None, None)
    };
    let verified_child_worktree = matches!(
        (&execution.origin, &alias.place),
        (super::chat_turn::TurnOrigin::DelegatedWorktree { child: Some(child), .. }, Placement::Child(target)) if child == target
    );
    let cwd = if verified_child_worktree {
        body.cwd.clone()
    } else if on_child {
        child_cwd(alias, body.cwd.as_deref(), capability.as_deref())?
    } else if restricted {
        None
    } else {
        let mut requested = body.cwd.clone();
        requested.iter_mut().for_each(expand_home);
        // alias 設定の cwd が無いのは管理側の設定不備なので、権限エラーと区別して返す。
        // リクエスト指定の cwd は許可ルート判定の前に存在を明かさないよう、従来どおり 403 にする。
        if requested.is_none()
            && let Some(cwd) = alias.cwd.as_deref()
            && std::fs::metadata(cwd)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            tracing::warn!(alias = %name, cwd, "alias working directory does not exist");
            return Err(AppError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "alias working directory does not exist",
            ));
        }
        let cwd = validate_cwd(alias, requested.as_deref())?;
        cwd.map(|cwd| {
            let roots: Vec<_> = if alias.cwd_allowed_roots.is_empty() {
                alias.cwd.iter().map(std::path::PathBuf::from).collect()
            } else {
                alias
                    .cwd_allowed_roots
                    .iter()
                    .map(std::path::PathBuf::from)
                    .collect()
            };
            kotoyose_runtime::isolation::validate_cwd(std::path::Path::new(&cwd), &roots)
                .map(|p| p.to_string_lossy().into_owned())
                .map_err(|_| AppError::new(StatusCode::FORBIDDEN, "cwd outside allowed roots"))
        })
        .transpose()?
    };
    // client の workspace_roots はリクエストで指定された cwd だけを制限する (v1 と同じ)。
    // alias 設定の cwd は管理者が決めた値で、client が使える alias は aliases で絞られている。
    if !verified_child_worktree
        && let (Some(policy), Some(cwd), Some(_)) = (policy, &cwd, &body.cwd)
    {
        let mut allowed = false;
        for root in &policy.workspace_roots {
            allowed |= if on_child {
                path_within(cwd, root)?
            } else {
                kotoyose_runtime::isolation::validate_cwd(std::path::Path::new(cwd), &[root.into()])
                    .is_ok()
            };
        }
        if !allowed {
            return Err(AppError::new(
                StatusCode::FORBIDDEN,
                "cwd outside client roots",
            ));
        }
    }
    let approval_timeout = config
        .approval_timeout_seconds()
        .map_err(|error| AppError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .unwrap_or(crate::state::DEFAULT_APPROVAL_TIMEOUT_SECONDS);
    let approvals = (!restricted && flag(headers, "x-kotoyose-approvals")).then(|| {
        let turn = TurnApprovals::with_timeout(
            state.approvals.clone(),
            owner.to_owned(),
            std::time::Duration::from_secs(approval_timeout),
        );
        // 保存済みのセッション許可は分類方式の turn だけが受け取る。
        // 旧 alias は従来の種別単位の判定で、許可が上書きなしに承認を省く経路を作らない。
        Arc::new(match approval {
            TurnApproval::Legacy { .. } => turn.without_session_grants(),
            TurnApproval::Policy(_) => turn.with_grants(session_grants.clone()),
        })
    });
    if matches!(delivery, Delivery::Attached) && !body.stream && approval.has_ask() {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "interactive approvals require streaming",
        ));
    }
    // 管理型は Library ストア、リンク型はファイルから読む。子機にも同じ解決結果を送る。
    let system = crate::library::resolve_prompts(&state.library, config, alias).await?;
    // CLI は組み込みの道具を持つため、制限時は server の作業場所が見えない隔離実行にする。
    let isolated = alias.place == Placement::Isolated
        || connection.on == Placement::Isolated
        || (restricted && connection.driver != Driver::Openai);
    let skill_trees = if restricted {
        Vec::new()
    } else {
        crate::library::resolve_skill_trees(&state.library, config, alias).await?
    };
    // 子機へは prompts と skills を分けて送るため、ここで展開・結合するのは Host だけ。
    let host_skills = if on_child || skill_trees.is_empty() {
        kotoyose_runtime::skills::PreparedSkills::default()
    } else {
        prepare_host_skills(
            state.skill_cache_dir.clone(),
            skill_trees.clone(),
            effective_skills_mode(connection.driver, alias.skills_mode),
            connection.driver != Driver::Openai,
            isolated,
            config.skill_limits(),
        )
        .await?
    };
    let mut system_prompt: Vec<_> = system.iter().chain(&host_skills.blocks).cloned().collect();
    let sandbox =
        (cfg!(target_os = "linux") && isolated && !on_child && connection.driver != Driver::Openai)
            .then(|| {
                kotoyose_runtime::sandbox_prompt::execution_environment(
                    cwd.as_deref(),
                    surface,
                    &host_skills.mounts,
                )
            });
    system_prompt.extend(sandbox.iter().cloned());
    let (resolved_secret, mut output_secrets) =
        super::admin_provider_auth::execution_secrets(state, config, connection, &alias.connection)
            .await?;
    // Host で実行する MCP だけ `secret:NAME` を解決する。子機は自身の policy の MCP を使い、
    // Host からは名前 (mcp_refs) しか送らない。
    let mut mcps: std::collections::BTreeMap<_, _> = alias
        .mcps
        .iter()
        .filter(|_| !restricted)
        .map(|n| (n.clone(), config.mcps[n].clone()))
        .collect();
    if !on_child {
        output_secrets.extend(crate::mcp::resolve_all(state, &mut mcps).await?);
    }
    let mut issued = None;
    // orchestrator には、この turn 1 件に限る grant を持つ `kotoyose` MCP を渡す。
    // token は CLI が設定を表示しても出力に残らないよう、伏せ字の対象にも加える。
    use super::chat_delegation::{OrchestratorSite, orchestrator_site};
    let site = orchestrator_site(
        state,
        alias,
        &execution.origin,
        *delivery,
        !connection.data_policy.allows_capabilities(),
    );
    if let Some(channel) = site.channel()
        && let Some(grant) = execution.grants.issue(
            GrantSpec {
                owner: owner.clone(),
                policy: execution.policy.clone(),
                parent_alias: name.to_owned(),
                parent_conversation_key: conversation.to_owned(),
                approvals: approvals.is_some(),
                parent_compose: super::chat_delegation::parent_compose(execution, name),
                origin: execution.origin.clone(),
            },
            channel,
        )
    {
        if let OrchestratorSite::Host = site
            && let Some(url) = state.self_url()
        {
            let (key, server) = super::chat_delegation::mcp_entry(url, &grant);
            mcps.insert(key, server);
        }
        output_secrets.push(grant.token.clone());
        issued = Some(grant);
    }
    // Child の skill は向こうで展開されるため、Host では展開せずに prompt の大きさだけ見積もる。
    let child_skill_blocks = if on_child && !skill_trees.is_empty() {
        kotoyose_runtime::skills::estimated_blocks(
            &skill_trees,
            effective_skills_mode(connection.driver, alias.skills_mode),
            connection.driver != Driver::Openai,
        )
    } else {
        Vec::new()
    };
    use super::rewind::Input;
    let super::rewind::Prepared {
        block: handoff,
        input,
    } = super::rewind::prepare(
        execution,
        name,
        conversation,
        cwd.as_deref(),
        existing,
        strategy,
    )
    .await?;
    let (fork_from, resume, inherited, rewind_history) = match input {
        Input::None => (None, None, Vec::new(), RewindHistory::None),
        Input::Fork(fork) => (Some(fork), None, Vec::new(), RewindHistory::None),
        Input::Resume(session) => (None, Some(session), Vec::new(), RewindHistory::None),
        Input::History(rows) => (None, None, rows, RewindHistory::Included),
    };
    system_prompt.extend(handoff.iter().cloned());
    let mut context_system = system.clone();
    context_system.extend(handoff.iter().cloned());
    let context = context_breakdown(
        &context_system,
        if on_child {
            &child_skill_blocks
        } else {
            &host_skills.blocks
        },
        sandbox.as_deref(),
        mcps.keys(),
    );
    let req = TurnRequest {
        conversation_key: cache_key.to_owned(),
        alias_name: name.to_owned(),
        model: alias.model.clone(),
        messages: if connection.driver == Driver::Openai && body.messages.len() == 1 {
            let mut messages = Vec::new();
            for row in inherited
                .iter()
                .chain(existing.into_iter().flat_map(|detail| &detail.interactions))
            {
                if row.status != "completed" {
                    continue;
                }
                if let Some(previous) = row
                    .metadata
                    .get("messages")
                    .and_then(|v| {
                        serde_json::from_value::<Vec<kotoyose_protocol::ChatMessage>>(v.clone())
                            .ok()
                    })
                    .or_else(|| {
                        serde_json::from_str::<Vec<kotoyose_protocol::ChatMessage>>(&row.prompt)
                            .ok()
                    })
                {
                    messages.extend(previous);
                } else if !row.prompt.is_empty() {
                    messages.push(kotoyose_protocol::ChatMessage {
                        role: "user".into(),
                        content: kotoyose_protocol::MessageContent::Text(row.prompt.clone()),
                    });
                }
                if let Some(response) = &row.response {
                    messages.push(kotoyose_protocol::ChatMessage {
                        role: "assistant".into(),
                        content: kotoyose_protocol::MessageContent::Text(response.clone()),
                    });
                }
            }
            messages.extend(body.messages.clone());
            messages
        } else {
            body.messages.clone()
        },
        cwd,
        reasoning_effort: body
            .reasoning_effort
            .clone()
            .or_else(|| alias.reasoning_effort.clone()),
        approval,
        timeout_seconds: alias
            .timeout_seconds
            .or(execution.default_timeout_seconds)
            .unwrap_or(300),
        fork_from: fork_from.clone(),
        turn_reference: Default::default(),
        resume_session_id: if fork_from.is_some() {
            None
        } else if resume.is_some() {
            resume
        } else {
            state
                .sessions
                .lookup_session(cache_key, None, Some(name), None)
                .await?
                .or_else(|| {
                    existing
                        .as_ref()
                        .and_then(|detail| detail.interactions.last())
                        .filter(|r| r.model == name)
                        .and_then(|r| r.runtime_session_id.clone())
                })
        },
        system_prompt: (!system_prompt.is_empty()).then(|| system_prompt.join("\n\n")),
        mcps,
        resolved_secret,
        approvals,
        isolated,
        read_only_mounts: host_skills.mounts,
    };
    Ok(PreparedCandidate {
        request: req,
        rewind_history,
        approval_timeout_seconds: approval_timeout,
        context,
        system,
        handoff,
        skill_trees,
        capability,
        declaration_sha256,
        output_secrets,
        grant: issued,
    })
}
/// ファイルを読めない driver (openai) は index の指定に関わらず inline にする。
pub(super) fn effective_skills_mode(driver: Driver, mode: SkillsMode) -> SkillsMode {
    if driver == Driver::Openai {
        SkillsMode::Inline
    } else {
        mode
    }
}

/// Host turn の skill をデータ領域へ展開し、プロンプトの段落と隔離実行の bind を作る。
/// 古い展開の GC はここで (1 時間に 1 回まで) 裏で行う。
async fn prepare_host_skills(
    root: std::path::PathBuf,
    trees: Vec<SkillTree>,
    mode: SkillsMode,
    file_access: bool,
    isolated: bool,
    limits: kotoyose_domain::SkillLimits,
) -> Result<kotoyose_runtime::skills::PreparedSkills, AppError> {
    let prepared = tokio::task::spawn_blocking(move || {
        let prepared =
            kotoyose_runtime::skills::prepare(&root, &trees, mode, file_access, isolated, &limits);
        if file_access {
            kotoyose_runtime::skills::gc_if_due(&root);
        }
        prepared
    })
    .await
    .map_err(|_| {
        AppError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "skill preparation failed",
        )
    })?;
    prepared.map_err(|error| {
        tracing::warn!(%error, "skill materialization failed");
        AppError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("skill materialization failed: {error}"),
        )
    })
}

fn child_provider_declaration<'a>(
    declarations: &'a [kotoyose_protocol::ProviderDeclaration],
    provider: &str,
) -> Option<&'a kotoyose_protocol::ProviderDeclaration> {
    use kotoyose_runtime::quota::normalize_provider;
    let normalized = normalize_provider(provider);
    declarations.iter().find(|d| d.id == provider).or_else(|| {
        declarations
            .iter()
            .find(|d| normalize_provider(&d.id) == normalized)
    })
}

async fn child_capability(
    state: &AppState,
    child: &str,
    alias: &kotoyose_domain::Alias,
    connection: &kotoyose_domain::Connection,
) -> Result<(Option<String>, Option<String>), AppError> {
    use kotoyose_protocol::Capability;
    if connection.driver != Driver::Acp {
        return Ok((None, None));
    }
    let ceiling = alias_ceiling(alias);
    let declarations = state.declarations.read().await;
    let Some(decl) = connection
        .provider
        .as_deref()
        .and_then(|provider| child_provider_declaration(&declarations, provider))
    else {
        return if ceiling == Surface::Full {
            Err(AppError::new(
                StatusCode::FORBIDDEN,
                "child has not approved unrestricted capability",
            ))
        } else {
            Ok((None, None))
        };
    };
    let info = state.child_hub.child_info(child);
    let unrestricted_only = info
        .as_ref()
        .and_then(|info| info.platform.as_deref())
        .is_some_and(|platform| {
            decl.platforms.iter().any(|pin| {
                format!("{}-{}", pin.os, pin.arch) == platform
                    && pin.max_capability == Capability::Unrestricted
            })
        });
    if ceiling != Surface::Full && unrestricted_only {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            format!(
                "{} on child {child} runs only with full access; set the chat permission to Full",
                decl.id
            ),
        ));
    }
    let unrestricted = info.is_some_and(|info| {
        info.providers.iter().any(|row| {
            row["sha256"] == decl.sha256
                && row["capability"] == "unrestricted"
                && row["provider"] == decl.id
        }) || (unrestricted_only
            && info
                .features
                .iter()
                .any(|f| f == "provider-data-unrestricted/1"))
    });
    let capability = if ceiling == Surface::Full {
        if !unrestricted {
            return Err(AppError::new(
                StatusCode::FORBIDDEN,
                "child has not approved unrestricted capability",
            ));
        }
        "unrestricted"
    } else if ceiling == Surface::Write {
        if alias.mcps.is_empty() {
            "write"
        } else {
            "mcp"
        }
    } else {
        "read"
    };
    Ok((Some(decl.sha256.clone()), Some(capability.into())))
}

/// Host の alias の `~` は server の HOME を指す。子機の `~` は子機側の意味を保つため展開しない。
pub(crate) fn expand_host_alias_paths(config: &mut kotoyose_domain::ConfigV2) {
    for alias in config.aliases.values_mut() {
        if !matches!(alias.place, Placement::Child(_)) {
            alias
                .cwd
                .iter_mut()
                .chain(&mut alias.cwd_allowed_roots)
                .for_each(expand_home);
        }
    }
}

/// 実行場所に合わせた client policy。Host では workspace root の `~` も展開する。
pub(crate) fn policy_for_place(policy: &ClientPolicy, place: &Placement) -> ClientPolicy {
    let mut policy = policy.clone();
    if !matches!(place, Placement::Child(_)) {
        policy.workspace_roots.iter_mut().for_each(expand_home);
    }
    policy
}

/// 先頭の `~` を HOME に置き換える。HOME が無い場合は元の値を残す。
pub(crate) fn expand_home(path: &mut String) {
    if let Some(rest) = path.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
        && let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        *path = format!("{}{rest}", home.trim_end_matches('/'));
    }
}

fn child_cwd(
    alias: &kotoyose_domain::Alias,
    requested: Option<&str>,
    capability: Option<&str>,
) -> Result<Option<String>, AppError> {
    let within = |path: &str| -> Result<bool, AppError> {
        for root in &alias.cwd_allowed_roots {
            if path_within(path, root)? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    if let Some(path) = requested {
        if !alias.allow_cwd_override && alias.cwd.as_deref() != Some(path) {
            return Err(AppError::new(
                StatusCode::FORBIDDEN,
                "cwd override disabled",
            ));
        }
        if !within(path)? {
            return Err(AppError::new(
                StatusCode::FORBIDDEN,
                "cwd outside allowed roots",
            ));
        }
        return Ok(Some(path.into()));
    }
    if let Some(path) = &alias.cwd
        && within(path)?
    {
        return Ok(Some(path.clone()));
    }
    if matches!(capability, Some("unrestricted" | "write" | "mcp")) {
        return Ok(alias.cwd_allowed_roots.first().cloned());
    }
    Ok(None)
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;

/// 委譲の一時設定に親の flat place を反映する。
pub(super) fn apply_delegated_place(
    config: &mut kotoyose_domain::ConfigV2,
    origin: &super::chat_turn::TurnOrigin,
    body: &kotoyose_protocol::ChatCompletionRequest,
) {
    if let Some(from) = origin.delegated_from() {
        crate::delegation::add_parent_place(
            config,
            &from.parent_alias,
            body.selection
                .as_ref()
                .and_then(|selection| selection.place.as_deref()),
        );
    }
}

#[cfg(test)]
#[tokio::test]
async fn child_capability_accepts_canonical_and_declaration_provider_ids() {
    use serde_json::json;
    let state = AppState::new(
        Default::default(),
        None,
        kotoyose_storage::StoragePool::memory(),
        crate::AdminAuthConfig::new("admin", None),
        None,
    );
    let decl = kotoyose_protocol::bundled_declarations()
        .into_iter()
        .find(|d| d.id == "agy-cli")
        .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    state.child_hub.register_child_with_info(
        "desktop",
        tx,
        Some(crate::child_hub::ChildHelloInfo {
            providers: vec![
                json!({"provider": decl.id, "sha256": decl.sha256, "capability": "unrestricted"}),
            ],
            ..Default::default()
        }),
    );
    let expected = (Some(decl.sha256.clone()), Some("unrestricted".to_owned()));
    *state.declarations.write().await = vec![decl];
    let alias = kotoyose_domain::Alias {
        surface: Surface::Full,
        ..Default::default()
    };
    for provider in ["agy-cli", "antigravity"] {
        let conn = serde_json::from_value(json!({
            "driver": "acp", "provider": provider, "auth": {"kind": "subscription"}
        }))
        .unwrap();
        assert_eq!(
            child_capability(&state, "desktop", &alias, &conn)
                .await
                .unwrap(),
            expected,
        );
    }
}

#[cfg(test)]
#[tokio::test]
async fn child_capability_matches_the_child_platform_pin() {
    use kotoyose_protocol::Capability;
    use serde_json::json;

    let state = AppState::new(
        Default::default(),
        None,
        kotoyose_storage::StoragePool::memory(),
        crate::AdminAuthConfig::new("admin", None),
        None,
    );
    let mut decl = kotoyose_protocol::bundled_declarations()
        .into_iter()
        .find(|d| d.id == "agy-cli")
        .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    state.child_hub.register_child_with_info(
        "desktop",
        tx,
        Some(crate::child_hub::ChildHelloInfo {
            platform: Some("windows-x64".into()),
            providers: vec![
                json!({"provider": decl.id, "sha256": decl.sha256, "capability": "unrestricted"}),
            ],
            ..Default::default()
        }),
    );
    let conn = serde_json::from_value(json!({
        "driver": "acp", "provider": decl.id, "auth": {"kind": "subscription"}
    }))
    .unwrap();
    for (pin_capability, surface, expected) in [
        (Capability::Unrestricted, Surface::Read, None),
        (Capability::Unrestricted, Surface::Write, None),
        (
            Capability::Unrestricted,
            Surface::Full,
            Some("unrestricted"),
        ),
        (Capability::Read, Surface::Read, Some("read")),
    ] {
        decl.platforms
            .iter_mut()
            .find(|pin| pin.os == "windows" && pin.arch == "x64")
            .unwrap()
            .max_capability = pin_capability;
        *state.declarations.write().await = vec![decl.clone()];
        let alias = kotoyose_domain::Alias {
            surface,
            ..Default::default()
        };
        let result = child_capability(&state, "desktop", &alias, &conn).await;
        if let Some(capability) = expected {
            assert_eq!(
                result.unwrap(),
                (Some(decl.sha256.clone()), Some(capability.into()))
            );
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.status, StatusCode::FORBIDDEN);
            assert_eq!(
                error.detail,
                "agy-cli on child desktop runs only with full access; set the chat permission to Full"
            );
        }
    }
}
