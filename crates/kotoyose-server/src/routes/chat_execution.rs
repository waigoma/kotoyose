use super::{
    chat_candidates::{Selection, preflight},
    chat_guard::guarded_stream,
    transcript::recorded_stream,
    turns::{Delivery, EventFrames, context_breakdown, flag},
};
use crate::{
    error::AppError,
    state::AppState,
    turns::{ContextBreakdown, ConversationLease},
};
use axum::{
    http::{HeaderMap, StatusCode},
    response::Response,
};
use futures_util::{Stream, StreamExt};
use kotoyose_domain::{
    ApprovalMode, ClientPolicy, ConfigV2, Driver, Placement, SkillsMode, Surface, TurnEvent,
    policy::{authorize_alias, path_within, validate_cwd},
};
use kotoyose_protocol::ChatCompletionRequest;
use kotoyose_runtime::{RuntimeError, TurnApprovals, TurnRequest, TurnStream, skills::SkillTree};
use kotoyose_storage::InteractionRecord;
use serde_json::{Value, json};
use std::{pin::Pin, sync::Arc};

pub(super) struct Admission {
    pub record: InteractionRecord,
    pub context: ContextBreakdown,
    pub lease: ConversationLease,
    pub cache_key: String,
    pub session_event: &'static str,
    pub resolved_alias: Option<String>,
}

pub(super) struct Selected {
    pub record: InteractionRecord,
    pub cache_key: String,
    pub session_event: &'static str,
    pub stream: TurnStream,
}

enum Execution {
    Admission(Admission),
    Busy,
    Failed(TurnEvent),
    Selected(Selected),
}

type CandidateExecution = Pin<Box<dyn Stream<Item = Result<Execution, AppError>> + Send>>;

#[allow(clippy::too_many_arguments)]
pub(super) async fn run(
    state: Arc<AppState>,
    policy: Option<ClientPolicy>,
    owner: String,
    headers: HeaderMap,
    body: ChatCompletionRequest,
    delivery: Delivery,
    config: ConfigV2,
    names: Vec<String>,
) -> Result<Response, AppError> {
    let body = Arc::new(body);
    let events = EventFrames::from_headers(&headers);
    let mut execution = execute_candidates(
        state.clone(),
        policy.clone(),
        owner,
        headers,
        body.clone(),
        delivery,
        config,
        names,
    );
    match next_step(&mut execution).await? {
        Execution::Busy => Ok(super::turns::busy()),
        Execution::Failed(_) => unreachable!("failure events require admission"),
        Execution::Admission(admission) => {
            super::turns::save_console_settings(&state, policy.as_ref(), &admission.record, &body)
                .await?;
            super::turns::launch(
                state,
                admission,
                async move {
                    match next_step(&mut execution)
                        .await
                        .map_err(super::turns::preflight_error)?
                    {
                        Execution::Selected(selected) => Ok(selected),
                        Execution::Failed(event) => Err(event),
                        _ => unreachable!("turn admitted once"),
                    }
                },
                events,
            )
            .await
        }
        Execution::Selected(selected) => {
            let Selected {
                record,
                cache_key,
                session_event,
                stream,
            } = selected;
            super::turns::save_console_settings(&state, policy.as_ref(), &record, &body).await?;
            let id = record.request_id.clone();
            let model = record.model.clone();
            let stream = recorded_stream(state, stream, record, cache_key);
            let mut response =
                super::chat_response::attached(&body, &id, &model, events, stream).await?;
            response
                .headers_mut()
                .insert("x-session-event", session_event.parse().unwrap());
            response.headers_mut().insert(
                "x-resolved-model",
                model.parse().map_err(|_| {
                    AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid model name")
                })?,
            );
            Ok(response)
        }
    }
}

async fn next_step(execution: &mut CandidateExecution) -> Result<Execution, AppError> {
    execution.next().await.expect("candidate execution outcome")
}

#[allow(clippy::too_many_arguments)]
fn execute_candidates(
    state: Arc<AppState>,
    policy: Option<ClientPolicy>,
    owner: String,
    headers: HeaderMap,
    body: Arc<ChatCompletionRequest>,
    delivery: Delivery,
    config: ConfigV2,
    names: Vec<String>,
) -> CandidateExecution {
    Box::pin(async_stream::try_stream! {
    let selection = Selection::for_model(&config, &body.model);
    let requested_conversation = headers
        .get("x-conversation-key")
        .and_then(|h| h.to_str().ok())
        .filter(|s| !s.is_empty());
    let fallback = fallback_conversation(&owner, &body.model, &body.messages);
    let mut registered_conversation = None;
    let mut last_error = None;
    for name in names {
        let alias = &config.aliases[&name];
        let on_child = matches!(alias.place, Placement::Child(_));
        let policy = policy
            .as_ref()
            .map(|policy| policy_for_place(policy, &alias.place));
        if let Some(policy) = &policy {
            authorize_alias(policy, &name, &config)?;
        }
        let pool_key = format!("{}/{name}", body.model);
        if matches!(delivery, Delivery::Attached) && selection == Selection::Pool
            && state
                .pool_state
                .read()
                .await
                .get(&pool_key)
                .and_then(|s| s.cooldown_until)
                .is_some_and(|t| t > chrono::Utc::now())
        {
            continue;
        }
        // 優先順位はリクエストの指定、alias の固定キー、自動生成の順。
        let conversation = registered_conversation.as_deref().or(requested_conversation)
            .or(alias
                .fixed_conversation_key
                .as_deref()
                .filter(|key| !key.is_empty()))
            .unwrap_or(&fallback)
            .to_owned();
        let lease = if matches!(delivery, Delivery::Detached) && registered_conversation.is_none() {
            let Ok(lease) = state.turns.reserve(&owner, &conversation) else {
                yield Execution::Busy;
                return;
            };
            Some(lease)
        } else {
            None
        };
        // 呼び出し元を含め、同じ会話キーでも所有者間で runtime の再開 ID を共有しない。
        let cache_key = format!(
            "{}:{owner}:{conversation}:{}:{name}",
            owner.len(),
            name.len()
        );
        let existing = state
            .sessions
            .get_session_detail(&conversation, None, None, Some(&owner))
            .await?;
        let session_event = if registered_conversation.is_some() || existing.is_some() {
            "resumed"
        } else {
            "created"
        };
        let prepared = async {
            let connection = &config.connections[&alias.connection];
            // Host の実行では、学習利用の恐れがある接続へ workspace・MCP・skill・書込権限を渡さない。
            let restricted = !on_child && !connection.data_policy.allows_capabilities();
            if restricted && body.cwd.is_some() {
                return Err(AppError::new(
                    StatusCode::FORBIDDEN,
                    "cwd is not allowed by the connection data policy",
                ));
            }
            let (surface, approval) = if restricted {
                // 個別承認は surface を超える操作を許可できるため、自動判定に固定する。
                (Surface::Read, ApprovalMode::Auto)
            } else {
                (alias.surface, alias.approval)
            };
            let (declaration_sha256, capability) = if let Placement::Child(child) = &alias.place {
                child_capability(&state, child, alias, &config.connections[&alias.connection])
                    .await?
            } else {
                (None, None)
            };
            let cwd = if on_child {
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
                        .map_err(|_| {
                            AppError::new(StatusCode::FORBIDDEN, "cwd outside allowed roots")
                        })
                })
                .transpose()?
            };
            // client の workspace_roots はリクエストで指定された cwd だけを制限する (v1 と同じ)。
            // alias 設定の cwd は管理者が決めた値で、client が使える alias は aliases で絞られている。
            if let (Some(policy), Some(cwd), Some(_)) = (&policy, &cwd, &body.cwd) {
                let mut allowed = false;
                for root in &policy.workspace_roots {
                    allowed |= if on_child {
                        path_within(cwd, root)?
                    } else {
                        kotoyose_runtime::isolation::validate_cwd(
                            std::path::Path::new(cwd),
                            &[root.into()],
                        )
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
            let approvals = (!restricted && flag(&headers, "x-kotoyose-approvals"))
                .then(|| Arc::new(TurnApprovals::new(state.approvals.clone(), owner.clone())));
            if matches!(delivery, Delivery::Attached)
                && !body.stream
                && approval == ApprovalMode::Client
            {
                return Err(AppError::new(
                    StatusCode::BAD_REQUEST,
                    "interactive approvals require streaming",
                ));
            }
            // 管理型は Library ストア、リンク型はファイルから読む。子機にも同じ解決結果を送る。
            let system = crate::library::resolve_prompts(&state.library, &config, alias).await?;
            // CLI は組み込みの道具を持つため、制限時は server の作業場所が見えない隔離実行にする。
            let isolated = alias.place == Placement::Isolated
                || connection.on == Placement::Isolated
                || (restricted && connection.driver != Driver::Openai);
            let skill_trees = if restricted {
                Vec::new()
            } else {
                crate::library::resolve_skill_trees(&state.library, &config, alias).await?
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
                )
                .await?
            };
            let mut system_prompt: Vec<_> =
                system.iter().chain(&host_skills.blocks).cloned().collect();
            let sandbox = (cfg!(target_os = "linux")
                && isolated
                && !on_child
                && connection.driver != Driver::Openai)
                .then(|| {
                    kotoyose_runtime::sandbox_prompt::execution_environment(
                        cwd.as_deref(),
                        surface,
                        &host_skills.mounts,
                    )
                });
            system_prompt.extend(sandbox.iter().cloned());
            let (resolved_secret, mut output_secrets) =
                super::admin_provider_auth::execution_secrets(
                    &state,
                    &config,
                    connection,
                    &alias.connection,
                )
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
                output_secrets.extend(crate::mcp::resolve_all(&state, &mut mcps).await?);
            }
            let cooldown_seconds = config
                .pools
                .get(&body.model)
                .and_then(|p| p.cooldown_seconds)
                .unwrap_or(30);
            let context = match delivery {
                Delivery::Attached => ContextBreakdown::default(),
                Delivery::Detached => context_breakdown(
                    &system,
                    &host_skills.blocks,
                    sandbox.as_deref(),
                    mcps.keys(),
                ),
            };
            let req = TurnRequest {
                conversation_key: cache_key.clone(),
                alias_name: name.clone(),
                model: alias.model.clone(),
                messages: if connection.driver == Driver::Openai && body.messages.len() == 1 {
                    let mut messages = Vec::new();
                    if let Some(detail) = &existing {
                        for row in &detail.interactions {
                            if row.status != "completed" {
                                continue;
                            }
                            if let Some(previous) = row
                                .metadata
                                .get("messages")
                                .and_then(|v| {
                                    serde_json::from_value::<Vec<kotoyose_protocol::ChatMessage>>(
                                        v.clone(),
                                    )
                                    .ok()
                                })
                                .or_else(|| {
                                    serde_json::from_str::<Vec<kotoyose_protocol::ChatMessage>>(
                                        &row.prompt,
                                    )
                                    .ok()
                                })
                            {
                                messages.extend(previous);
                            } else if !row.prompt.is_empty() {
                                messages.push(kotoyose_protocol::ChatMessage {
                                    role: "user".into(),
                                    content: kotoyose_protocol::MessageContent::Text(
                                        row.prompt.clone(),
                                    ),
                                });
                            }
                            if let Some(response) = &row.response {
                                messages.push(kotoyose_protocol::ChatMessage {
                                    role: "assistant".into(),
                                    content: kotoyose_protocol::MessageContent::Text(
                                        response.clone(),
                                    ),
                                });
                            }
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
                surface,
                approval,
                timeout_seconds: alias.timeout_seconds.unwrap_or(300),
                resume_session_id: state
                    .sessions
                    .lookup_session(&cache_key, None, Some(&name), None)
                    .await?
                    .or_else(|| {
                        existing
                            .as_ref()
                            .and_then(|d| {
                                d.interactions.iter().rev().find(|row| {
                                    registered_conversation.is_none() || row.status != "in_progress"
                                })
                            })
                            .filter(|r| r.model == name)
                            .and_then(|r| r.runtime_session_id.clone())
                    }),
                system_prompt: (!system_prompt.is_empty()).then(|| system_prompt.join("\n\n")),
                mcps,
                resolved_secret,
                approvals,
                isolated,
                read_only_mounts: host_skills.mounts,
            };
            Ok::<_, AppError>((
                req,
                context,
                system,
                skill_trees,
                capability,
                declaration_sha256,
                output_secrets,
                cooldown_seconds,
            ))
        }
        .await;
        if let Some(lease) = lease {
            let context = match &prepared {
                Ok((_, context, ..)) => context.clone(),
                Err(error) if error.status.is_server_error() => ContextBreakdown::default(),
                Err(_) => {
                    prepared?;
                    unreachable!("preparation error already matched");
                }
            };
            registered_conversation = Some(conversation.clone());
            let initial_model = if selection == Selection::Pool { &body.model } else { &name };
            let record = record(&config, &body, &owner, initial_model, &name, conversation.clone(), session_event, delivery);
            yield Execution::Admission(Admission {record, context, lease, cache_key: cache_key.clone(), session_event, resolved_alias: (selection == Selection::Alias).then(|| name.clone())});
        }
        if matches!(delivery, Delivery::Detached) && selection == Selection::Pool
            && state
                .pool_state
                .read()
                .await
                .get(&pool_key)
                .and_then(|s| s.cooldown_until)
                .is_some_and(|t| t > chrono::Utc::now())
        {
            continue;
        }
        let (
            req,
            _context,
            system,
            skill_trees,
            capability,
            declaration_sha256,
            output_secrets,
            cooldown_seconds,
        ) = match prepared {
            Ok(prepared) => prepared,
            Err(error)
                if config.pools.contains_key(&body.model) && error.status.is_server_error() =>
            {
                last_error = Some((error, None));
                continue;
            }
            Err(error) => Err(error)?,
        };
        let connection = &config.connections[&alias.connection];
        let result = match &alias.place {
            Placement::Child(child) => {
                use kotoyose_domain::{AuthConfig, DataPolicy};
                let mut preset = json!({
                    "route": alias.connection, "on": format!("child:{child}"), "approval_timeout_seconds": state.approvals.timeout().as_secs(),
                    "bare": alias.bare, "allow_cwd_override": alias.allow_cwd_override,
                    "cwd_allowed_roots": alias.cwd_allowed_roots, "mcp_refs": alias.mcps,
                });
                if connection.driver != Driver::Claude {
                    preset["agent"] = json!({"place": "host", "surface": if alias.surface == Surface::Read { "read" } else { "write" }});
                }
                if let Some(timeout) = alias.timeout_seconds {
                    preset["timeout_seconds"] = json!(timeout);
                }
                if let Some(effort) = &req.reasoning_effort {
                    preset["effort"] = json!(effort);
                }
                if alias.surface == Surface::Full {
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
                        AuthConfig::ApiKey { .. } => "api_key", AuthConfig::LocalLlm { .. } => "local_llm",
                    },
                    "on": format!("child:{child}"),
                    "data_policy": match connection.data_policy {
                        DataPolicy::NoTraining => "no_training", DataPolicy::TrainingAllowed => "trains",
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
                    alias: name.clone(),
                    conversation_key: Some(cache_key.clone()),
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
                    .dispatch_turn_with_approvals(child, start, req.approvals.clone())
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
        };
        let result = result.map(|stream| guarded_stream(stream, output_secrets.clone()));
        let mut stream = match result {
            Ok(s) => s,
            Err(e) if retryable_start_error(&e) && config.pools.contains_key(&body.model) => {
                let seconds = match &e {
                    RuntimeError::RateLimited {
                        retry_after_secs: Some(seconds),
                        ..
                    } => *seconds,
                    _ => cooldown_seconds,
                };
                if matches!(e, RuntimeError::RateLimited { .. }) {
                    cooldown(
                        &state,
                        &pool_key,
                        &kotoyose_runtime::redact::redact(&e.to_string(), &output_secrets),
                        seconds,
                    )
                    .await;
                }
                let message = kotoyose_runtime::redact::redact(&e.to_string(), &output_secrets);
                last_error = Some((AppError::new(StatusCode::BAD_GATEWAY, &message), Some(e.event_with_message(message))));
                continue;
            }
            Err(e) => {
                let status = if matches!(e, RuntimeError::ChildUnavailable(_)) {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::BAD_GATEWAY
                };
                let message = kotoyose_runtime::redact::redact(&e.to_string(), &output_secrets);
                if registered_conversation.is_some() {
                    yield Execution::Failed(e.event_with_message(message));
                    return;
                }
                Err(AppError::new(status, message))?;
                unreachable!();
            }
        };
        let (buffered, first) = preflight(
            &mut stream,
            std::time::Duration::from_secs(alias.timeout_seconds.unwrap_or(300)),
            selection,
        )
        .await?;
        if let Some(TurnEvent::Error {
            message,
            retryable: true,
            code,
        }) = &first
            && config.pools.contains_key(&body.model)
            && code != "capacity_exhausted"
            && code != "child_unavailable"
            && code != "authentication_failed"
        {
            if code == "rate_limited" {
                cooldown(&state, &pool_key, message, cooldown_seconds).await;
            }
            last_error = Some((AppError::new(StatusCode::SERVICE_UNAVAILABLE, message), first));
            continue;
        }
        state
            .pool_state
            .write()
            .await
            .entry(pool_key)
            .or_default()
            .last_used = Some(chrono::Utc::now());
        let combined: TurnStream =
            Box::pin(futures_util::stream::iter(buffered.into_iter().chain(first)).chain(stream));
        let record = record(&config, &body, &owner, &name, &name, conversation, session_event, delivery);
        yield Execution::Selected(Selected { record, cache_key, session_event, stream: combined });
        return;
    }
    match last_error {
        Some((_, Some(event))) if registered_conversation.is_some() => yield Execution::Failed(event),
        Some((error, _)) => Err(error)?,
        None => Err(AppError::new(StatusCode::SERVICE_UNAVAILABLE, "no available pool members"))?,
    }

    })
}

#[allow(clippy::too_many_arguments)]
fn record(
    config: &ConfigV2,
    body: &ChatCompletionRequest,
    owner: &str,
    model: &str,
    alias: &str,
    conversation: String,
    session_event: &str,
    delivery: Delivery,
) -> InteractionRecord {
    let connection = &config.connections[&config.aliases[alias].connection];
    InteractionRecord {
        conversation_key: Some(conversation),
        api_key_name: Some(owner.into()),
        model: model.into(),
        provider: connection
            .provider
            .clone()
            .unwrap_or_else(|| format!("{:?}", connection.driver).to_lowercase()),
        prompt: extract_prompt_text(&body.messages),
        streamed: body.stream || matches!(delivery, Delivery::Detached),
        session_event: Some(session_event.into()),
        metadata: json!({"messages": &body.messages}),
        ..Default::default()
    }
}
/// ファイルを読めない driver (openai) は index の指定に関わらず inline にする。
fn effective_skills_mode(driver: Driver, mode: SkillsMode) -> SkillsMode {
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
) -> Result<kotoyose_runtime::skills::PreparedSkills, AppError> {
    let prepared = tokio::task::spawn_blocking(move || {
        let prepared =
            kotoyose_runtime::skills::prepare(&root, &trees, mode, file_access, isolated);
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

/// 子機へ送る skill。`skill-folders/1` を広告した子機にはツリーと注入方式を送り、子機側で展開させる。
/// それ以外の子機、またはツリーが転送上限を超える場合は、従来どおり `SKILL.md` の本文だけを送る。
fn child_skills(
    trees: &[SkillTree],
    supports_folders: bool,
    mode: SkillsMode,
) -> (
    Option<Value>,
    Option<Vec<Value>>,
    serde_json::Map<String, Value>,
) {
    if supports_folders && !trees.is_empty() {
        let folders: Vec<Value> = trees.iter().map(|t| json!(t)).collect();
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

fn retryable_start_error(error: &RuntimeError) -> bool {
    !matches!(
        error,
        RuntimeError::AuthenticationFailed
            | RuntimeError::CapacityExhausted
            | RuntimeError::ChildUnavailable(_)
            | RuntimeError::Cancelled
    )
}

async fn cooldown(state: &AppState, key: &str, message: &str, seconds: u64) {
    let mut states = state.pool_state.write().await;
    let entry = states.entry(key.into()).or_default();
    entry.cooldown_until = Some(
        chrono::Duration::try_seconds(i64::try_from(seconds).unwrap_or(i64::MAX))
            .and_then(|duration| chrono::Utc::now().checked_add_signed(duration))
            .unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC),
    );
    entry.last_error = Some(message.into());
}
fn extract_prompt_text(messages: &[kotoyose_protocol::ChatMessage]) -> String {
    let target = messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .or_else(|| messages.last());
    let Some(message) = target else {
        return String::new();
    };
    match &message.content {
        kotoyose_protocol::MessageContent::Text(text) => text.clone(),
        kotoyose_protocol::MessageContent::Parts(parts) => parts
            .iter()
            .filter_map(|part| match part {
                kotoyose_protocol::ContentPart::Text { text } => Some(text.as_str()),
                kotoyose_protocol::ContentPart::ImageUrl { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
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
    let declarations = state.declarations.read().await;
    let Some(decl) = declarations
        .iter()
        .find(|d| Some(&d.id) == connection.provider.as_ref())
    else {
        return if alias.surface == Surface::Full {
            Err(AppError::new(
                StatusCode::FORBIDDEN,
                "child has not approved unrestricted capability",
            ))
        } else {
            Ok((None, None))
        };
    };
    let unrestricted = state.child_hub.child_info(child).is_some_and(|info| {
        info.providers.iter().any(|row| {
            row["sha256"] == decl.sha256
                && row["capability"] == "unrestricted"
                && row["provider"] == decl.id
        }) || info.platform.as_deref().is_some_and(|p| {
            info.features
                .iter()
                .any(|f| f == "provider-data-unrestricted/1")
                && decl.platforms.iter().any(|pin| {
                    format!("{}-{}", pin.os, pin.arch) == p
                        && pin.max_capability == Capability::Unrestricted
                })
        })
    });
    let capability = if alias.surface == Surface::Full {
        if !unrestricted {
            return Err(AppError::new(
                StatusCode::FORBIDDEN,
                "child has not approved unrestricted capability",
            ));
        }
        "unrestricted"
    } else if alias.surface == Surface::Write {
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

fn expand_host_auth_paths(auth: &mut kotoyose_domain::AuthConfig) {
    if let kotoyose_domain::AuthConfig::Subscription { config_dir, home } = auth {
        config_dir.iter_mut().chain(home).for_each(expand_home);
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
fn expand_home(path: &mut String) {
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
            ContentPart::ImageUrl {image_url} => json!({"type":"image","url":image_url.url,"detail":image_url.detail}),
        }).collect::<Vec<_>>()});
    }
    json!({"text":extract_prompt_text(messages)})
}

fn fallback_conversation(
    owner: &str,
    alias: &str,
    messages: &[kotoyose_protocol::ChatMessage],
) -> String {
    use sha2::{Digest, Sha256};
    if messages.len() >= 3
        && let Some(first) = messages.iter().find(|m| m.role == "user")
    {
        let text = extract_prompt_text(std::slice::from_ref(first));
        let input = serde_json::to_vec(&(owner, alias, text)).expect("conversation tuple");
        return format!("history-{}", &hex::encode(Sha256::digest(input))[..32]);
    }
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
