use super::transcript::recorded_stream;
use crate::{
    auth::{ApiKeyPrincipal, RequireAdmin},
    error::AppError,
    state::AppState,
};
use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, request::Parts},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use kotoyose_domain::{
    ApprovalDecision, ApprovalMode, ClientPolicy, Driver, Placement, Surface, TurnEvent,
    policy::{authorize_alias, path_within, validate_cwd},
};
use kotoyose_protocol::{ChatCompletionRequest, turn_event_to_sse};
use kotoyose_runtime::{RuntimeError, TurnApprovals, TurnRequest, TurnStream};
use kotoyose_storage::InteractionRecord;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};

pub(crate) fn require_admin_csrf(parts: &Parts) -> Result<(), AppError> {
    crate::auth::enforce_csrf(parts)
        .map_err(|_| AppError::new(StatusCode::FORBIDDEN, "CSRF verification failed"))
}
pub async fn client(
    principal: ApiKeyPrincipal,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ChatCompletionRequest>,
) -> Result<Response, AppError> {
    execute(
        state,
        Some(principal.policy),
        principal.key.name,
        headers,
        body,
    )
    .await
}
pub async fn admin(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<ChatCompletionRequest>,
) -> Result<Response, AppError> {
    require_admin_csrf(&parts)?;
    execute(state, None, "admin".into(), parts.headers, body).await
}
fn flag(headers: &HeaderMap, name: &str) -> bool {
    headers
        .get(name)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}
pub(crate) fn candidates(
    config: &kotoyose_domain::ConfigV2,
    model: &str,
) -> Result<Vec<String>, AppError> {
    let mut pending = vec![model.to_owned()];
    let mut visited = BTreeSet::new();
    let mut aliases = Vec::new();
    while let Some(name) = pending.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        if let Some(pool) = config.pools.get(&name) {
            pending.extend(pool.candidates.iter().rev().cloned());
        } else if config.aliases.contains_key(&name) {
            aliases.push(name);
        } else {
            return Err(AppError::new(StatusCode::NOT_FOUND, "model not found"));
        }
    }
    Ok(aliases)
}
pub(crate) async fn execute(
    state: Arc<AppState>,
    policy: Option<ClientPolicy>,
    owner: String,
    headers: HeaderMap,
    body: ChatCompletionRequest,
) -> Result<Response, AppError> {
    // 現行 TurnRequest に token 上限を渡す契約がないため、指定を黙って無視しない。
    if body.max_tokens.is_some() {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "max_tokens is not supported by the current runtime contract",
        ));
    }
    if body.messages.is_empty() {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "messages cannot be empty",
        ));
    }
    let mut config = state.config.read().await.clone();
    expand_host_alias_paths(&mut config);
    if let Some(policy) = &policy
        && config.pools.contains_key(&body.model)
        && !super::health::policy_grants(policy, &body.model, &config)
    {
        return Err(AppError::new(StatusCode::FORBIDDEN, "pool is not allowed"));
    }
    let names = candidates(&config, &body.model)?;
    let requested_conversation = headers
        .get("x-conversation-key")
        .and_then(|h| h.to_str().ok())
        .filter(|s| !s.is_empty());
    let fallback = fallback_conversation(&owner, &body.model, &body.messages);
    let mut selected = None;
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
        if config.pools.contains_key(&body.model)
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
        let conversation = requested_conversation
            .or(alias
                .fixed_conversation_key
                .as_deref()
                .filter(|key| !key.is_empty()))
            .unwrap_or(&fallback)
            .to_owned();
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
        let session_event = if existing.is_some() {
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
            if let (Some(policy), Some(cwd)) = (&policy, &cwd) {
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
            if !body.stream && approval == ApprovalMode::Client {
                return Err(AppError::new(
                    StatusCode::BAD_REQUEST,
                    "interactive approvals require streaming",
                ));
            }
            let mut system = Vec::new();
            for prompt in &alias.prompts {
                system.push(
                    tokio::fs::read_to_string(&config.prompts[prompt].path)
                        .await
                        .map_err(|_| {
                            AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "prompt read failed")
                        })?,
                );
            }
            // 子機へは prompts と skills を分けて送るため、ここで結合するのは Host だけ。
            let mut host_skills = Vec::new();
            if !on_child && !restricted {
                for (skill, text) in resolve_skills(&config, alias).await? {
                    host_skills.push(format!("# Skill: {skill}\n\n{text}"));
                }
            }
            let system_prompt: Vec<_> = system.iter().chain(&host_skills).cloned().collect();
            let resolved_secret = match &connection.auth {
                kotoyose_domain::AuthConfig::ApiKey {
                    secret: Some(key), ..
                } => state
                    .secrets
                    .read()
                    .await
                    .as_ref()
                    .ok_or_else(|| {
                        AppError::new(StatusCode::SERVICE_UNAVAILABLE, "secret store unavailable")
                    })?
                    .get(key)?,
                _ => None,
            };
            let mut output_secrets: Vec<String> = resolved_secret.iter().cloned().collect();
            if let kotoyose_domain::AuthConfig::ApiKey { env: Some(env), .. } = &connection.auth
                && let Ok(value) = std::env::var(env)
            {
                output_secrets.push(value);
            }
            if let Some(store) = state.secrets.read().await.as_ref() {
                for metadata in store.list_metadata()? {
                    if let Some(value) = store.get(&metadata.name)? {
                        output_secrets.push(value);
                    }
                }
            }
            for key in [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "OPENAI_API_KEY",
                "XAI_API_KEY",
                "GROK_API_KEY",
            ] {
                if let Ok(value) = std::env::var(key) {
                    output_secrets.push(value);
                }
            }
            let cooldown_seconds = config
                .pools
                .get(&body.model)
                .and_then(|p| p.cooldown_seconds)
                .unwrap_or(30);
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
                            .and_then(|d| d.interactions.last())
                            .filter(|r| r.model == name)
                            .and_then(|r| r.runtime_session_id.clone())
                    }),
                system_prompt: (!system_prompt.is_empty()).then(|| system_prompt.join("\n\n")),
                mcps: alias
                    .mcps
                    .iter()
                    .filter(|_| !restricted)
                    .map(|n| (n.clone(), config.mcps[n].clone()))
                    .collect(),
                resolved_secret,
                approvals,
                // CLI は組み込みの道具を持つため、制限時は server の作業場所が見えない隔離実行にする。
                isolated: alias.place == Placement::Isolated
                    || (restricted && connection.driver != Driver::Openai),
            };
            Ok::<_, AppError>((
                req,
                system,
                capability,
                declaration_sha256,
                output_secrets,
                cooldown_seconds,
                pool_key,
            ))
        }
        .await;
        let (
            req,
            system,
            capability,
            declaration_sha256,
            output_secrets,
            cooldown_seconds,
            pool_key,
        ) = match prepared {
            Ok(prepared) => prepared,
            Err(error)
                if config.pools.contains_key(&body.model) && error.status.is_server_error() =>
            {
                last_error = Some(error);
                continue;
            }
            Err(error) => return Err(error),
        };
        let connection = &config.connections[&alias.connection];
        let result = match &alias.place {
            Placement::Child(child) => {
                use kotoyose_domain::{AuthConfig, DataPolicy};
                let mut preset = json!({
                    "route": alias.connection, "on": format!("child:{child}"),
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
                let start = kotoyose_protocol::TurnStartRequest {
                    alias: name.clone(),
                    conversation_key: Some(cache_key.clone()),
                    cwd: req.cwd.clone(),
                    prompt: child_prompt(&req.messages),
                    preset: Some(preset),
                    route: Some(route),
                    connection: Some(child_connection),
                    prompts: Some(json!(system)),
                    skills: Some(
                        resolve_skills(&config, alias)
                            .await?
                            .into_iter()
                            .map(|(name, text)| json!({"name":name,"text":text}))
                            .collect(),
                    ),
                    skill_folders: None,
                    capability,
                    declaration_sha256,
                    extra: Default::default(),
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
                    state.runtime.run_turn(connection, req).await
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
                last_error = Some(AppError::new(
                    StatusCode::BAD_GATEWAY,
                    kotoyose_runtime::redact::redact(&e.to_string(), &output_secrets),
                ));
                continue;
            }
            Err(e) => {
                return Err(AppError::new(
                    StatusCode::BAD_GATEWAY,
                    kotoyose_runtime::redact::redact(&e.to_string(), &output_secrets),
                ));
            }
        };
        // 応答ヘッダーを確定する前に確認し、まだ出力がないときだけ再試行する。
        let mut buffered = Vec::new();
        let first = loop {
            let event = tokio::time::timeout(
                std::time::Duration::from_secs(alias.timeout_seconds.unwrap_or(300)),
                stream.next(),
            )
            .await;
            let event = match event {
                Ok(event) => event,
                Err(_) if config.pools.contains_key(&body.model) => {
                    break Some(TurnEvent::Error {
                        code: "timeout".into(),
                        message: "turn timed out".into(),
                        retryable: true,
                    });
                }
                Err(_) => return Err(AppError::new(StatusCode::GATEWAY_TIMEOUT, "turn timed out")),
            };
            match event {
                Some(event @ (TurnEvent::ThinkingDelta { .. } | TurnEvent::Usage { .. })) => {
                    buffered.push(event)
                }
                other => break other,
            }
            if buffered.len() >= 128 {
                break None;
            }
        };
        if let Some(TurnEvent::Error {
            message,
            retryable: true,
            code,
        }) = &first
            && config.pools.contains_key(&body.model)
            && code != "capacity_exhausted"
            && code != "authentication_failed"
        {
            if code == "rate_limited" {
                cooldown(&state, &pool_key, message, cooldown_seconds).await;
            }
            last_error = Some(AppError::new(StatusCode::SERVICE_UNAVAILABLE, message));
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
        selected = Some((name, cache_key, conversation, session_event, combined));
        break;
    }
    let (model, cache_key, conversation, session_event, stream) = selected.ok_or_else(|| {
        last_error.unwrap_or_else(|| {
            AppError::new(StatusCode::SERVICE_UNAVAILABLE, "no available pool members")
        })
    })?;
    let prompt = extract_prompt_text(&body.messages);
    let record = InteractionRecord {
        conversation_key: Some(conversation),
        api_key_name: Some(owner),
        model: model.clone(),
        provider: config.connections[&config.aliases[&model].connection]
            .provider
            .clone()
            .unwrap_or_else(|| {
                format!(
                    "{:?}",
                    config.connections[&config.aliases[&model].connection].driver
                )
                .to_lowercase()
            }),
        prompt,
        streamed: body.stream,
        session_event: Some(session_event.into()),
        metadata: json!({"messages": &body.messages}),
        ..Default::default()
    };
    let id = record.request_id.clone();
    let events = flag(&headers, "x-kotoyose-events") || flag(&headers, "x-kotoyose-approvals");
    let mut stream = recorded_stream(state.clone(), stream, record, cache_key);
    let mut response = if body.stream {
        let chunk_id = format!("chatcmpl-{id}");
        let created = chrono::Utc::now().timestamp() as u64;
        let model = model.clone();
        let include_usage = body
            .stream_options
            .as_ref()
            .is_some_and(|o| o.include_usage);
        let bytes = async_stream::stream! {
            let base = json!({"id":chunk_id,"object":"chat.completion.chunk","created":created,"model":model});
            let mut role = base.clone();
            role["choices"] = json!([{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]);
            yield Ok::<_, std::convert::Infallible>(bytes::Bytes::from(kotoyose_protocol::sse_data_line(&role)));
            let mut usage = json!({"prompt_tokens":0,"completion_tokens":0,"total_tokens":0});
            while let Some(event) = stream.next().await {
                if let TurnEvent::Usage { prompt_tokens, completion_tokens, .. } = &event {
                    usage = json!({"prompt_tokens":prompt_tokens,"completion_tokens":completion_tokens,"total_tokens":prompt_tokens+completion_tokens});
                }
                let standard = matches!(event, TurnEvent::TextDelta {..} | TurnEvent::Done {..} | TurnEvent::Error {..});
                if (standard || events) && let Some(mut frame) = turn_event_to_sse(&chunk_id, created, &model, &event) {
                    if matches!(event, TurnEvent::Done {..}) && include_usage {
                        let mut final_usage = base.clone();
                        final_usage["choices"] = json!([]);
                        final_usage["usage"] = usage.clone();
                        frame = frame.replace("data: [DONE]\n\n", &format!("{}data: [DONE]\n\n", kotoyose_protocol::sse_data_line(&final_usage)));
                    }
                    if !standard { frame = format!("event: kotoyose\n{frame}"); }
                    if matches!(event, TurnEvent::Error {..}) { frame.push_str("data: [DONE]\n\n"); }
                    yield Ok::<_, std::convert::Infallible>(bytes::Bytes::from(frame));
                }
            }
        };
        (
            [
                ("content-type", "text/event-stream"),
                ("cache-control", "no-cache"),
            ],
            Body::from_stream(bytes),
        )
            .into_response()
    } else {
        let mut text = String::new();
        let mut usage = json!({"prompt_tokens":0,"completion_tokens":0,"total_tokens":0});
        let mut finish = "stop".to_owned();
        while let Some(event) = stream.next().await {
            match event {
                TurnEvent::TextDelta { text: t } => text.push_str(&t),
                TurnEvent::Usage {
                    prompt_tokens,
                    completion_tokens,
                    ..
                } => {
                    usage = json!({"prompt_tokens":prompt_tokens,"completion_tokens":completion_tokens,"total_tokens":prompt_tokens+completion_tokens})
                }
                TurnEvent::Done { finish_reason, .. } => finish = finish_reason,
                TurnEvent::Error { message, .. } => {
                    return Err(AppError::new(StatusCode::BAD_GATEWAY, message));
                }
                _ => {}
            }
        }
        let message = json!({"role":"assistant","content":text});
        Json(json!({"id":format!("chatcmpl-{id}"),"object":"chat.completion","created":chrono::Utc::now().timestamp(),"model":model,"choices":[{"index":0,"message":message,"finish_reason":finish}],"usage":usage})).into_response()
    };
    response
        .headers_mut()
        .insert("x-session-event", session_event.parse().unwrap());
    response.headers_mut().insert(
        "x-resolved-model",
        model
            .parse()
            .map_err(|_| AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid model name"))?,
    );
    Ok(response)
}
fn retryable_start_error(error: &RuntimeError) -> bool {
    !matches!(
        error,
        RuntimeError::AuthenticationFailed
            | RuntimeError::CapacityExhausted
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
#[derive(Deserialize)]
pub struct DecisionBody {
    decision: ApprovalDecision,
}
pub async fn client_approval(
    principal: ApiKeyPrincipal,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, AppError> {
    decide(&state, &principal.key.name, &id, body.decision)
}
pub async fn admin_approval(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    parts: Parts,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let owner = state
        .approval_owners
        .lock()
        .expect("approval owners")
        .get(&id)
        .cloned()
        .unwrap_or_else(|| "admin".into());
    decide(&state, &owner, &id, body.decision)
}
fn decide(
    state: &AppState,
    owner: &str,
    id: &str,
    decision: ApprovalDecision,
) -> Result<Json<Value>, AppError> {
    if state.approvals.decide(owner, id, decision) {
        state
            .approval_owners
            .lock()
            .expect("approval owners")
            .remove(id);
        Ok(Json(json!({"status":"resolved"})))
    } else {
        Err(AppError::new(StatusCode::NOT_FOUND, "approval not found"))
    }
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

/// alias が参照する skill を、設定順の (名前, 本文) として読み込む。
async fn resolve_skills(
    config: &kotoyose_domain::ConfigV2,
    alias: &kotoyose_domain::Alias,
) -> Result<Vec<(String, String)>, AppError> {
    let mut skills = Vec::new();
    for name in &alias.skills {
        let definition = config.skills.get(name).ok_or_else(|| {
            AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "skill not configured")
        })?;
        let path = std::path::Path::new(&definition.path);
        let path = if path.is_dir() {
            path.join("SKILL.md")
        } else {
            path.to_owned()
        };
        let text = tokio::fs::read_to_string(path)
            .await
            .map_err(|_| AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "skill read failed"))?;
        skills.push((name.clone(), text));
    }
    Ok(skills)
}

fn guarded_stream(stream: TurnStream, secrets: Vec<String>) -> TurnStream {
    Box::pin(async_stream::stream! {
        let mut stream = stream;
        let mut text = kotoyose_runtime::redact::OutputGuard::new(secrets.clone());
        let mut thinking = kotoyose_runtime::redact::OutputGuard::new(secrets.clone());
        while let Some(event) = stream.next().await {
            match &event {
                TurnEvent::TextDelta { text: delta } => {
                    let ready = text.push(delta);
                    if !ready.is_empty() { yield TurnEvent::TextDelta { text: ready }; }
                    continue;
                }
                TurnEvent::ThinkingDelta { text: delta } => {
                    let ready = thinking.push(delta);
                    if !ready.is_empty() { yield TurnEvent::ThinkingDelta { text: ready }; }
                    continue;
                }
                _ => {}
            }
            if matches!(event, TurnEvent::Done { .. } | TurnEvent::Error { .. }) {
                let ready = thinking.finish();
                if !ready.is_empty() { yield TurnEvent::ThinkingDelta { text: ready }; }
                let ready = text.finish();
                if !ready.is_empty() { yield TurnEvent::TextDelta { text: ready }; }
            }
            let mut value = serde_json::to_value(&event).expect("turn event");
            kotoyose_runtime::redact::redact_value(&mut value, &secrets);
            yield serde_json::from_value(value).expect("redacted turn event");
        }
        let ready = thinking.finish();
        if !ready.is_empty() { yield TurnEvent::ThinkingDelta { text: ready }; }
        let ready = text.finish();
        if !ready.is_empty() { yield TurnEvent::TextDelta { text: ready }; }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotoyose_protocol::{ChatMessage, MessageContent};
    fn message(role: &str, text: &str) -> ChatMessage {
        ChatMessage {
            role: role.into(),
            content: MessageContent::Text(text.into()),
        }
    }
    #[test]
    fn history_keys_are_stable_and_scoped() {
        let mut messages = vec![
            message("user", "first"),
            message("assistant", "answer"),
            message("user", "next"),
        ];
        let key = fallback_conversation("client", "alias", &messages);
        messages.push(message("assistant", "another"));
        assert_eq!(key, fallback_conversation("client", "alias", &messages));
        assert_ne!(key, fallback_conversation("other", "alias", &messages));
        assert_ne!(key, fallback_conversation("client", "other", &messages));
        messages[0] = message("user", "different");
        assert_ne!(key, fallback_conversation("client", "alias", &messages));
        assert_ne!(
            fallback_conversation("client", "alias", &messages[..1]),
            fallback_conversation("client", "alias", &messages[..1])
        );
    }
    #[tokio::test]
    async fn guards_split_output_and_error_before_persistence() {
        let events = vec![
            TurnEvent::TextDelta {
                text: "a private-".into(),
            },
            TurnEvent::TextDelta {
                text: "value sk-ant-token".into(),
            },
            TurnEvent::Error {
                code: "failure".into(),
                message: "private-value".into(),
                retryable: false,
            },
        ];
        let result: Vec<_> = guarded_stream(
            Box::pin(futures_util::stream::iter(events)),
            vec!["private-value".into()],
        )
        .collect()
        .await;
        let encoded = serde_json::to_string(&result).unwrap();
        assert!(!encoded.contains("private-value"));
        assert!(!encoded.contains("sk-ant-token"));
        assert!(encoded.contains("[REDACTED]"));
    }
    #[test]
    fn tilde_expansion_leaves_child_paths_untouched() {
        let mut config = kotoyose_domain::ConfigV2::default();
        for (name, place) in [
            ("host", Placement::Local),
            ("remote", Placement::Child("win".into())),
        ] {
            config.aliases.insert(
                name.into(),
                kotoyose_domain::Alias {
                    place,
                    cwd: Some("~/ws".into()),
                    cwd_allowed_roots: vec!["~".into(), "~other/ws".into()],
                    ..Default::default()
                },
            );
        }
        expand_host_alias_paths(&mut config);
        let home = std::env::var("HOME").unwrap();
        let host = &config.aliases["host"];
        assert_eq!(host.cwd, Some(format!("{}/ws", home.trim_end_matches('/'))));
        assert_eq!(host.cwd_allowed_roots[1], "~other/ws");
        assert_ne!(host.cwd_allowed_roots[0], "~");
        let remote = &config.aliases["remote"];
        assert_eq!(remote.cwd.as_deref(), Some("~/ws"));
        assert_eq!(remote.cwd_allowed_roots[0], "~");
    }
    #[tokio::test]
    async fn skills_include_configured_contents() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "skill instructions").unwrap();
        let mut config = kotoyose_domain::ConfigV2::default();
        config.skills.insert(
            "review".into(),
            kotoyose_domain::SkillDef {
                path: file.path().to_string_lossy().into_owned(),
                ..Default::default()
            },
        );
        let alias = kotoyose_domain::Alias {
            skills: vec!["review".into()],
            ..Default::default()
        };
        assert_eq!(
            resolve_skills(&config, &alias).await.unwrap(),
            vec![("review".to_owned(), "skill instructions".to_owned())]
        );
    }
}
