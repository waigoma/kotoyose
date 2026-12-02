use super::{
    chat_candidates::{Selection, preflight},
    chat_guard::guarded_cancellable_stream,
    chat_prepare::{PreparedCandidate, policy_for_place, prepare_candidate},
    chat_start::start_candidate,
    transcript::recorded_stream,
    turns::{Admission, Delivery, EventFrames, Selected},
};
use crate::{error::AppError, state::AppState};
use axum::{
    http::{HeaderMap, StatusCode},
    response::Response,
};
use futures_util::StreamExt;
use kotoyose_domain::{ClientPolicy, ConfigV2, TurnEvent, policy::authorize_alias};
use kotoyose_protocol::ChatCompletionRequest;
use kotoyose_runtime::{RuntimeError, TurnStream};
use kotoyose_storage::{InteractionRecord, SessionDetail};
use serde_json::json;
use std::sync::Arc;

pub(super) struct ExecutionContext {
    pub state: Arc<AppState>,
    pub policy: Option<ClientPolicy>,
    pub owner: String,
    pub headers: HeaderMap,
    pub body: ChatCompletionRequest,
    pub delivery: Delivery,
    pub config: ConfigV2,
    pub names: Vec<String>,
}

struct Candidates {
    names: std::vec::IntoIter<String>,
    selection: Selection,
    fixed_conversation: Option<String>,
    admitted_interaction: Option<i64>,
    /// デタッチ実行時のキャンセル通知。ガードが保留テキストを流してから終了するために渡す。
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
}

struct Candidate {
    name: String,
    pool_key: String,
    policy: Option<ClientPolicy>,
}

struct CandidateSession {
    conversation: String,
    cache_key: String,
    existing: Option<SessionDetail>,
}

impl CandidateSession {
    fn event(&self) -> &'static str {
        if self.existing.is_some() {
            "resumed"
        } else {
            "created"
        }
    }
}

struct CandidateFailure {
    http: AppError,
    event: Option<Box<TurnEvent>>,
}

impl From<AppError> for CandidateFailure {
    fn from(http: AppError) -> Self {
        Self { http, event: None }
    }
}

pub(super) async fn run(mut execution: ExecutionContext) -> Result<Response, AppError> {
    let events = EventFrames::from_headers(&execution.headers);
    let mut candidates = Candidates {
        names: std::mem::take(&mut execution.names).into_iter(),
        selection: Selection::for_model(&execution.config, &execution.body.model),
        fixed_conversation: None,
        admitted_interaction: None,
        cancel: None,
    };
    match execution.delivery {
        Delivery::Attached => {
            let Selected {
                record,
                cache_key,
                session_event,
                stream,
            } = candidates
                .select(&execution, None)
                .await
                .map_err(|failure| failure.http)?;
            super::turns::save_console_settings(
                &execution.state,
                execution.policy.as_ref(),
                &record,
                &execution.body,
            )
            .await?;
            let id = record.request_id.clone();
            let model = record.model.clone();
            let stream = recorded_stream(execution.state, stream, record, cache_key);
            let mut response =
                super::chat_response::attached(&execution.body, &id, &model, events, stream)
                    .await?;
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
        Delivery::Detached => admit(execution, candidates, events).await,
    }
}

async fn admit(
    execution: ExecutionContext,
    mut candidates: Candidates,
    events: EventFrames,
) -> Result<Response, AppError> {
    let first_configured = candidates.names.as_slice().first().cloned();
    let first = candidates.next(&execution).await?;
    let conversation = execution.conversation(
        first
            .as_ref()
            .filter(|candidate| Some(&candidate.name) == first_configured.as_ref())
            .map(|candidate| candidate.name.as_str()),
    );
    let Ok(lease) = execution
        .state
        .turns
        .reserve(&execution.owner, &conversation)
    else {
        return Ok(super::turns::busy());
    };
    let session = execution.session(&conversation, first.as_ref()).await?;
    let session_event = session.event();
    let pending = if let Some(candidate) = first {
        let prepared = candidate.prepare(&execution, &session).await;
        if let Err(error) = &prepared
            && error.status.is_client_error()
        {
            return Err(AppError::new(error.status, &error.detail));
        }
        Some(Pending {
            candidate,
            session,
            prepared,
        })
    } else {
        None
    };
    // pool の実行候補はまだ未確定なので、開始フレームには候補固有の見積もりを載せない。
    let context = if candidates.selection == Selection::Alias {
        pending
            .as_ref()
            .and_then(|pending| pending.prepared.as_ref().ok())
            .map(|prepared| prepared.context.clone())
    } else {
        None
    };
    let alias = (candidates.selection == Selection::Alias).then(|| execution.body.model.clone());
    let record = execution.record(
        &execution.body.model,
        alias.as_deref(),
        conversation.clone(),
        session_event,
    );
    super::turns::save_console_settings(
        &execution.state,
        execution.policy.as_ref(),
        &record,
        &execution.body,
    )
    .await?;
    candidates.fixed_conversation = Some(conversation);
    let admission = Admission {
        record,
        context,
        lease,
        session_event,
        resolved_alias: alias,
    };
    super::turns::launch(
        execution.state.clone(),
        admission,
        move |interaction_id, cancel| async move {
            candidates.admitted_interaction = Some(interaction_id);
            candidates.cancel = Some(cancel);
            candidates
                .select(&execution, pending)
                .await
                .map_err(|failure| {
                    failure
                        .event
                        .map(|event| *event)
                        .unwrap_or_else(|| super::turns::preflight_error(failure.http))
                })
        },
        events,
    )
    .await
}

struct Pending {
    candidate: Candidate,
    session: CandidateSession,
    prepared: Result<PreparedCandidate, AppError>,
}

impl Candidates {
    async fn next(&mut self, execution: &ExecutionContext) -> Result<Option<Candidate>, AppError> {
        for name in self.names.by_ref() {
            let policy = execution
                .policy
                .as_ref()
                .map(|policy| policy_for_place(policy, &execution.config.aliases[&name].place));
            if let Some(policy) = &policy {
                authorize_alias(policy, &name, &execution.config)?;
            }
            let pool_key = format!("{}/{name}", execution.body.model);
            if self.selection == Selection::Pool
                && execution
                    .state
                    .pool_state
                    .read()
                    .await
                    .get(&pool_key)
                    .and_then(|state| state.cooldown_until)
                    .is_some_and(|until| until > chrono::Utc::now())
            {
                continue;
            }
            return Ok(Some(Candidate {
                name,
                pool_key,
                policy,
            }));
        }
        Ok(None)
    }

    async fn select(
        &mut self,
        execution: &ExecutionContext,
        mut pending: Option<Pending>,
    ) -> Result<Selected, CandidateFailure> {
        let mut last_error = None;
        loop {
            let Pending {
                candidate,
                session,
                prepared,
            } = match pending.take() {
                Some(pending) => pending,
                None => {
                    let Some(candidate) = self.next(execution).await? else {
                        break;
                    };
                    let conversation = self
                        .fixed_conversation
                        .clone()
                        .unwrap_or_else(|| execution.conversation(Some(&candidate.name)));
                    let mut session = execution.session(&conversation, Some(&candidate)).await?;
                    if let Some(id) = self.admitted_interaction
                        && let Some(detail) = &mut session.existing
                    {
                        detail.interactions.retain(|row| row.id != id);
                    }
                    let prepared = candidate.prepare(execution, &session).await;
                    Pending {
                        candidate,
                        session,
                        prepared,
                    }
                }
            };
            let prepared = match prepared {
                Ok(prepared) => prepared,
                Err(error)
                    if self.selection == Selection::Pool && error.status.is_server_error() =>
                {
                    last_error = Some(error.into());
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            match candidate
                .try_start(execution, prepared, self.selection, self.cancel.clone())
                .await?
            {
                Attempt::Retry(error) => last_error = Some(error),
                Attempt::Selected(stream) => {
                    let session_event = session.event();
                    let record = execution.record(
                        &candidate.name,
                        Some(&candidate.name),
                        session.conversation,
                        session_event,
                    );
                    return Ok(Selected {
                        record,
                        cache_key: session.cache_key,
                        session_event,
                        stream,
                    });
                }
            }
        }
        Err(last_error.unwrap_or_else(|| {
            AppError::new(StatusCode::SERVICE_UNAVAILABLE, "no available pool members").into()
        }))
    }
}

enum Attempt {
    Retry(CandidateFailure),
    Selected(TurnStream),
}

impl Candidate {
    async fn prepare(
        &self,
        execution: &ExecutionContext,
        session: &CandidateSession,
    ) -> Result<PreparedCandidate, AppError> {
        prepare_candidate(
            execution,
            &self.name,
            &session.cache_key,
            session.existing.as_ref(),
            self.policy.as_ref(),
        )
        .await
    }

    async fn try_start(
        &self,
        execution: &ExecutionContext,
        mut prepared: PreparedCandidate,
        selection: Selection,
        cancel: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<Attempt, CandidateFailure> {
        let state = &execution.state;
        let timeout = std::time::Duration::from_secs(prepared.request.timeout_seconds);
        let secrets = std::mem::take(&mut prepared.output_secrets);
        let cooldown_seconds = execution
            .config
            .pools
            .get(&execution.body.model)
            .and_then(|pool| pool.cooldown_seconds)
            .unwrap_or(30);
        let mut stream = match start_candidate(execution, &self.name, prepared).await {
            Ok(stream) => guarded_cancellable_stream(stream, secrets, cancel),
            Err(error) => {
                let message = kotoyose_runtime::redact::redact(&error.to_string(), &secrets);
                let status = if matches!(error, RuntimeError::ChildUnavailable(_)) {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::BAD_GATEWAY
                };
                let failure = CandidateFailure {
                    http: AppError::new(status, &message),
                    event: Some(Box::new(error.event_with_message(message.clone()))),
                };
                if selection == Selection::Pool && retryable_start_error(&error) {
                    if let RuntimeError::RateLimited {
                        retry_after_secs, ..
                    } = error
                    {
                        cooldown(
                            state,
                            &self.pool_key,
                            &message,
                            retry_after_secs.unwrap_or(cooldown_seconds),
                        )
                        .await;
                    }
                    return Ok(Attempt::Retry(failure));
                }
                return Err(failure);
            }
        };
        let (buffered, first) = preflight(&mut stream, timeout, selection).await?;
        if let Some(TurnEvent::Error {
            message,
            retryable: true,
            code,
        }) = &first
            && selection == Selection::Pool
            && !matches!(
                code.as_str(),
                "capacity_exhausted" | "child_unavailable" | "authentication_failed"
            )
        {
            if code == "rate_limited" {
                cooldown(state, &self.pool_key, message, cooldown_seconds).await;
            }
            return Ok(Attempt::Retry(CandidateFailure {
                http: AppError::new(StatusCode::SERVICE_UNAVAILABLE, message),
                event: first.map(Box::new),
            }));
        }
        state
            .pool_state
            .write()
            .await
            .entry(self.pool_key.clone())
            .or_default()
            .last_used = Some(chrono::Utc::now());
        Ok(Attempt::Selected(Box::pin(
            futures_util::stream::iter(buffered.into_iter().chain(first)).chain(stream),
        )))
    }
}

impl ExecutionContext {
    fn conversation(&self, alias: Option<&str>) -> String {
        self.headers
            .get("x-conversation-key")
            .and_then(|header| header.to_str().ok())
            .filter(|key| !key.is_empty())
            .or_else(|| {
                alias
                    .and_then(|name| self.config.aliases[name].fixed_conversation_key.as_deref())
                    .filter(|key| !key.is_empty())
            })
            .map(str::to_owned)
            .unwrap_or_else(|| {
                fallback_conversation(&self.owner, &self.body.model, &self.body.messages)
            })
    }

    async fn session(
        &self,
        conversation: &str,
        candidate: Option<&Candidate>,
    ) -> Result<CandidateSession, AppError> {
        let cache_key = candidate
            .map(|candidate| {
                let owner = &self.owner;
                let name = &candidate.name;
                format!(
                    "{}:{owner}:{conversation}:{}:{name}",
                    owner.len(),
                    name.len()
                )
            })
            .unwrap_or_default();
        let existing = self
            .state
            .sessions
            .get_session_detail(conversation, None, None, Some(&self.owner))
            .await?;
        Ok(CandidateSession {
            conversation: conversation.into(),
            cache_key,
            existing,
        })
    }

    fn record(
        &self,
        model: &str,
        alias: Option<&str>,
        conversation: String,
        session_event: &str,
    ) -> InteractionRecord {
        let provider = alias.map(|name| {
            let connection = &self.config.connections[&self.config.aliases[name].connection];
            connection
                .provider
                .clone()
                .unwrap_or_else(|| format!("{:?}", connection.driver).to_lowercase())
        });
        InteractionRecord {
            conversation_key: Some(conversation),
            api_key_name: Some(self.owner.clone()),
            model: model.into(),
            provider,
            prompt: extract_prompt_text(&self.body.messages),
            streamed: self.body.stream || matches!(self.delivery, Delivery::Detached),
            session_event: Some(session_event.into()),
            metadata: json!({"messages": &self.body.messages}),
            ..Default::default()
        }
    }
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
pub(super) fn extract_prompt_text(messages: &[kotoyose_protocol::ChatMessage]) -> String {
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

pub(super) fn fallback_conversation(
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
