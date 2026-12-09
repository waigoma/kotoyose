use super::{
    chat_candidates::{Selection, preflight, preflight_deadline},
    chat_context::{ExecutionContext, extract_prompt_text, fallback_conversation},
    chat_guard::guarded_cancellable_stream,
    chat_headers::{Delivery, EventFrames},
    chat_prepare::{PreparedCandidate, policy_for_place, prepare_candidate},
    chat_selection::Composition,
    chat_start::start_candidate,
    chat_turn::{StartFailure, TurnOrigin},
    chat_window::fill_context_window,
    rewind::Strategy,
    transcript::{RecordedRoute, record_stream},
    turns::{Admission, Launched, Selected},
};
use crate::{
    delegation::{Grant, prepend_notices, render_notices},
    error::AppError,
    state::AppState,
};
use axum::{http::StatusCode, response::Response};
use futures_util::StreamExt;
use kotoyose_domain::{
    ClientPolicy, TurnEvent, alias_model_ref, policy::authorize_alias, resolve::context_window_for,
};
use kotoyose_runtime::{RuntimeError, TurnStream};
use kotoyose_storage::{InteractionRecord, SessionDetail};
use serde_json::json;
use std::sync::Arc;

struct Candidates {
    names: std::vec::IntoIter<String>,
    selection: Selection,
    /// 動かせず、または cooldown で外した候補とその理由。候補が尽きたときの 503 に並べる。
    skipped: Vec<String>,
    /// client の turn。503 に候補の手掛かりを載せない。
    for_client: bool,
    fixed_conversation: Option<String>,
    admitted_interaction: Option<i64>,
    /// デタッチ実行時のキャンセル通知。ガードが保留テキストを流してから終了するために渡す。
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
}

struct Candidate {
    name: String,
    /// combo の候補だけが持つ。combo をまたいで cooldown を共有する鍵。
    cooldown_key: Option<String>,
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

fn check_effort(execution: &ExecutionContext) -> Result<(), AppError> {
    if execution.policy.is_none()
        && super::chat_settings::invalid_effort(execution.body.reasoning_effort.as_deref())
    {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid reasoning_effort",
        ));
    }
    Ok(())
}

impl Candidates {
    fn new(execution: &mut ExecutionContext) -> Self {
        let names = std::mem::take(&mut execution.names);
        Self {
            names: names.into_iter(),
            selection: Selection::for_model(&execution.config, &execution.body.model),
            skipped: execution
                .combo
                .as_ref()
                .map(|run| run.skipped.clone())
                .unwrap_or_default(),
            for_client: execution.policy.is_some(),
            fixed_conversation: None,
            admitted_interaction: None,
            cancel: None,
        }
    }
}

/// 接続から切り離して実行する turn を開始する。`start_turn` と HTTP の detached が共有する。
pub(super) async fn start_detached(
    mut execution: ExecutionContext,
    lease: Option<crate::turns::ConversationLease>,
) -> Result<Launched, StartFailure> {
    let _work = match execution.origin {
        super::chat_turn::TurnOrigin::Delegated(_)
        | super::chat_turn::TurnOrigin::DelegatedWorktree { .. } => None,
        _ => Some(
            execution
                .state
                .work
                .enter()
                .map_err(crate::work_gauge::Draining::http)?,
        ),
    };
    check_effort(&execution)?;
    let candidates = Candidates::new(&mut execution);
    admit(execution, candidates, lease).await
}

pub(super) async fn run(
    mut execution: ExecutionContext,
    work: crate::work_gauge::WorkGuard,
) -> Result<Response, AppError> {
    check_effort(&execution)?;
    let events = EventFrames::from_headers(&execution.headers);
    let mut candidates = Candidates::new(&mut execution);
    match execution.delivery {
        Delivery::Attached => {
            let result = candidates.select(&execution, None).await;
            if result.is_err() {
                execution.handoff_attempt.cleanup().await;
            }
            let Selected {
                record,
                cache_key,
                session_event,
                stream,
                reference,
            } = result.map_err(|failure| failure.http)?;
            if let Err(error) = super::chat_settings::save_console_settings(
                &execution.state,
                execution.policy.as_ref(),
                &execution.config,
                &record,
                &execution.body,
                &execution.composition,
            )
            .await
            {
                tracing::warn!(?error, "could not save attached chat settings");
            }
            let id = record.request_id.clone();
            let model = record.model.clone();
            let route = RecordedRoute {
                reference,
                cache_key,
                provider: record.provider.clone(),
                model: record.model.clone(),
                target: record.metadata.get("rewind_target").cloned(),
            };
            let stream = record_stream(
                execution.state,
                stream,
                record,
                String::new(),
                Some(Arc::new(std::sync::OnceLock::from(route))),
                None,
            );
            let stream = Box::pin(async_stream::stream! {
                let _work = work;
                let mut stream = stream;
                while let Some(event) = stream.next().await {
                    yield event;
                }
            });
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
        Delivery::Detached => match admit(execution, candidates, None).await {
            Ok(launched) => Ok(launched.into_response(events)),
            Err(StartFailure::Busy) => Ok(super::turns::busy()),
            Err(StartFailure::NothingToDeliver) => unreachable!("HTTP chat starts direct turns"),
            Err(StartFailure::Http(error)) => Err(error),
        },
    }
}

/// 管理者の親の送信が起動前に失敗したら、予約の解放後に起床対象を確かめ直す。
/// 予約の保持中に終わった子の起床は `Busy` で見送られているため。
async fn admit(
    execution: ExecutionContext,
    candidates: Candidates,
    lease: Option<crate::turns::ConversationLease>,
) -> Result<Launched, StartFailure> {
    let recheck = (execution.owner == crate::ADMIN_OWNER
        && !execution.origin.is_child()
        && !matches!(execution.origin, TurnOrigin::Wake { .. }))
    .then(|| (execution.state.clone(), execution.conversation()));
    let result = admit_reserving(execution, candidates, lease).await;
    if let (Err(failure), Some((state, key))) = (&result, recheck)
        && !matches!(failure, StartFailure::Busy)
    {
        state.delegation.try_wake(&state, crate::ADMIN_OWNER, &key);
    }
    result
}

async fn admit_reserving(
    mut execution: ExecutionContext,
    mut candidates: Candidates,
    lease: Option<crate::turns::ConversationLease>,
) -> Result<Launched, StartFailure> {
    let first = candidates.next(&execution).await?;
    // 先頭の候補が cooldown で外れても、会話キーは設定上の先頭候補のものに保つ。
    let conversation = execution.conversation();
    let lease = match lease {
        Some(lease) => lease,
        None => execution
            .state
            .turns
            .reserve(&execution.owner, &conversation)
            .map_err(|_| StartFailure::Busy)?,
    };
    let state = execution.state.clone();
    let is_parent = execution.owner == crate::ADMIN_OWNER && !execution.origin.is_child();
    let is_wake = matches!(execution.origin, TurnOrigin::Wake { .. });
    // 起動失敗時は通知を復元してから会話の予約を解放する。
    let settlement_lease = is_parent.then(|| lease.clone());
    let taken = is_parent.then(|| {
        if is_wake {
            state
                .delegation
                .take_wake_notices(&execution.owner, &conversation)
        } else {
            state
                .delegation
                .take_notices(&execution.owner, &conversation)
        }
    });
    let notices = taken.as_ref().map_or(&[][..], |taken| taken.notices());
    if is_wake && notices.is_empty() {
        return Err(StartFailure::NothingToDeliver);
    }
    prepend_notices(&mut execution.body.messages, &render_notices(notices));
    let session = execution.session(&conversation, first.as_ref()).await?;
    let session_event = session.event();
    let pending = if let Some(candidate) = first {
        let prepared = candidate
            .prepare(&execution, &session, Strategy::PreferNative)
            .await;
        if let Err(error) = &prepared
            && error.status.is_client_error()
        {
            return Err(AppError::new(error.status, &error.detail).into());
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
    let mut record = execution.record(
        &execution.body.model,
        alias.as_deref(),
        conversation.clone(),
        session_event,
    );
    if !notices.is_empty() {
        record.metadata[kotoyose_storage::meta::NOTICES] = json!(notices.iter().map(|notice| {
            json!({"task_id": notice.task_id, "agent": notice.label, "status": notice.status})
        }).collect::<Vec<_>>());
    }
    if !is_wake {
        super::chat_settings::save_console_settings(
            &state,
            execution.policy.as_ref(),
            &execution.config,
            &record,
            &execution.body,
            &execution.composition,
        )
        .await?;
    }
    candidates.fixed_conversation = Some(conversation.clone());
    let owner = execution.owner.clone();
    let parent_settings = is_parent.then(|| execution.turn_settings());
    let chain = match execution.origin {
        TurnOrigin::Wake { chain } => chain,
        _ => 0,
    };
    let admission = Admission {
        record,
        context,
        lease,
        session_event,
        resolved_alias: alias,
        origin_child: execution.origin.is_child(),
        grants: execution.grants.clone(),
    };
    let previous_parent = parent_settings.map(|settings| {
        state
            .delegation
            .parent_started(&owner, &conversation, settings, chain)
    });
    let launched = super::turns::launch(
        state.clone(),
        admission,
        move |interaction_id, cancel| async move {
            candidates.admitted_interaction = Some(interaction_id);
            candidates.cancel = Some(cancel);
            let result = candidates.select(&execution, pending).await;
            if result.is_err() {
                execution.handoff_attempt.cleanup().await;
            }
            result.map_err(|failure| {
                failure
                    .event
                    .map(|event| *event)
                    .unwrap_or_else(|| super::turns::preflight_error(failure.http))
            })
        },
    )
    .await;
    let launched = match launched {
        Ok(launched) => launched,
        Err(error) => {
            if let Some(previous) = previous_parent {
                state
                    .delegation
                    .restore_parent(&owner, &conversation, previous);
            }
            drop(taken);
            return Err(error.into());
        }
    };
    if let Some(taken) = taken {
        if !is_wake {
            state.delegation.clear_hold(&owner, &conversation);
        }
        let turn = launched.turn.clone();
        state
            .delegation
            .project_approvals(&owner, &conversation, &turn, &state.approvals);
        let taken = taken.commit();
        // 通知が無ければ、終了イベントの公開時に通常どおり予約を解放する。
        let settlement_lease = settlement_lease.filter(|_| !taken.is_empty());
        let state = state.clone();
        tokio::spawn(async move {
            state
                .delegation
                .settle(&state, &owner, &conversation, turn, taken, settlement_lease)
                .await;
        });
    }
    Ok(launched)
}

struct Pending {
    candidate: Candidate,
    session: CandidateSession,
    prepared: Result<PreparedCandidate, AppError>,
}

impl Candidates {
    async fn next(&mut self, execution: &ExecutionContext) -> Result<Option<Candidate>, AppError> {
        for name in self.names.by_ref() {
            let target = execution
                .combo
                .as_ref()
                .and_then(|run| run.targets.get(&name));
            // combo の候補は一時 alias だが、client の認可は combo を指す alias 自身で行う。
            let policy = execution
                .policy
                .as_ref()
                .map(|policy| policy_for_place(policy, &execution.config.aliases[&name].place));
            if let Some(policy) = &policy {
                let authorized = target.map_or(name.as_str(), |_| execution.body.model.as_str());
                authorize_alias(policy, authorized, &execution.config)?;
            }
            let cooldown_key = target.map(|target| target.cooldown_key.clone());
            if let (Selection::Pool, Some(key)) = (self.selection, &cooldown_key)
                && let Some(until) = execution
                    .state
                    .pool_state
                    .read()
                    .await
                    .get(key)
                    .and_then(|state| state.cooldown_until)
                    .filter(|until| *until > chrono::Utc::now())
            {
                let model_ref = target
                    .map(|target| target.model_ref.as_str())
                    .unwrap_or_default();
                self.skipped.push(format!(
                    "{model_ref}: cooling down until {}",
                    until.to_rfc3339()
                ));
                continue;
            }
            return Ok(Some(Candidate {
                name,
                cooldown_key,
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
                        .unwrap_or_else(|| execution.conversation());
                    let mut session = execution.session(&conversation, Some(&candidate)).await?;
                    if let Some(id) = self.admitted_interaction
                        && let Some(detail) = &mut session.existing
                    {
                        detail.interactions.retain(|row| row.id != id);
                    }
                    let prepared = candidate
                        .prepare(execution, &session, Strategy::PreferNative)
                        .await;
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
            let mut prepared = prepared;
            let (attempt, reference, cwd) = loop {
                let reference = prepared.request.turn_reference.clone();
                let cwd = prepared.request.cwd.clone();
                let attempt = candidate
                    .try_start(execution, prepared, self.selection, self.cancel.clone())
                    .await?;
                if !matches!(attempt, Attempt::Carry) {
                    break (attempt, reference, cwd);
                }
                prepared = candidate
                    .prepare(execution, &session, Strategy::Carry)
                    .await?;
            };
            match attempt {
                Attempt::Carry => unreachable!("rewind retried above"),
                Attempt::Retry(error) => last_error = Some(error),
                Attempt::Selected(stream) => {
                    execution.handoff_attempt.commit();
                    let session_event = session.event();
                    let mut record = execution.record(
                        &candidate.name,
                        Some(&candidate.name),
                        session.conversation,
                        session_event,
                    );
                    let alias = &execution.config.aliases[&candidate.name];
                    record.metadata["rewind_target"] = json!({
                        "driver":execution.config.connections[&alias.connection].driver,
                        "model":alias.model,
                        "cwd":cwd,
                    });
                    // 実行する候補が決まった時点で 1 回だけ知らせる。以降の購読と付け直しでも同じ位置で再生される。
                    let stream: TurnStream = if execution.policy.is_none() {
                        Box::pin(
                            futures_util::stream::once(std::future::ready(
                                execution.run_target(&candidate.name),
                            ))
                            .chain(stream),
                        )
                    } else {
                        stream
                    };
                    return Ok(Selected {
                        reference,
                        record,
                        cache_key: session.cache_key,
                        session_event,
                        stream,
                    });
                }
            }
        }
        // client には、候補の upstream のエラー文もイベントも返さない。
        if self.for_client && self.selection == Selection::Pool {
            return Err(super::chat_combo::generic_no_members().into());
        }
        Err(last_error.unwrap_or_else(|| {
            // client には、候補のモデルや cooldown の手掛かりを返さない。
            if self.for_client {
                super::chat_combo::generic_no_members().into()
            } else {
                super::chat_combo::no_members(&self.skipped).into()
            }
        }))
    }
}

/// 候補が選ばれずに終わったとき、その候補向けの grant を失効させる。
struct UnusedGrant(Option<(Arc<AppState>, Arc<Grant>)>);

impl UnusedGrant {
    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for UnusedGrant {
    fn drop(&mut self) {
        if let Some((state, grant)) = self.0.take() {
            state.delegation.revoke(&grant.token);
        }
    }
}

enum Attempt {
    Carry,
    Retry(CandidateFailure),
    Selected(TurnStream),
}

impl Candidate {
    async fn prepare(
        &self,
        execution: &ExecutionContext,
        session: &CandidateSession,
        strategy: Strategy,
    ) -> Result<PreparedCandidate, AppError> {
        prepare_candidate(
            execution,
            &self.name,
            &session.conversation,
            &session.cache_key,
            session.existing.as_ref(),
            self.policy.as_ref(),
            strategy,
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
        let native_rewind = prepared.request.fork_from.is_some()
            || (execution.body.rewind.is_some()
                && prepared.rewind_history == super::chat_prepare::RewindHistory::Included);
        let state = &execution.state;
        let timeout = std::time::Duration::from_secs(prepared.request.timeout_seconds);
        let secrets = std::mem::take(&mut prepared.output_secrets);
        // 起動に失敗した (または別の候補へ移る) 候補の grant は、親 turn を待たずに失効させる。
        let unused_grant = UnusedGrant(prepared.grant.clone().map(|grant| (state.clone(), grant)));
        let cooldown_seconds = execution
            .combo
            .as_ref()
            .map_or(30, |run| run.cooldown_seconds);
        let connection = execution.config.aliases[&self.name].connection.clone();
        let mut stream = match start_candidate(execution, &self.name, prepared).await {
            Ok(stream) => {
                let alias = &execution.config.aliases[&self.name];
                let window = context_window_for(&execution.config, &alias.connection, &alias.model);
                let stream = fill_context_window(
                    guarded_cancellable_stream(stream, secrets, cancel),
                    window,
                );
                let state = state.clone();
                let connection = connection.clone();
                Box::pin(stream.then(move |event| {
                    let state = state.clone();
                    let connection = connection.clone();
                    async move {
                        match &event {
                            TurnEvent::Error { code, .. } if code == "authentication_failed" => {
                                state
                                    .auth_failures
                                    .write()
                                    .await
                                    .insert(connection, std::time::Instant::now());
                            }
                            TurnEvent::Done { .. } => {
                                let cleared = state
                                    .auth_failures
                                    .write()
                                    .await
                                    .remove(&connection)
                                    .is_some();
                                if cleared {
                                    state.provider_cache.write().await.invalidate(&connection);
                                }
                            }
                            _ => {}
                        }
                        event
                    }
                })) as TurnStream
            }
            Err(error) => {
                if matches!(error, RuntimeError::AuthenticationFailed) {
                    state
                        .auth_failures
                        .write()
                        .await
                        .insert(connection, std::time::Instant::now());
                }
                let message = kotoyose_runtime::redact::redact(&error.to_string(), &secrets);
                if native_rewind && !matches!(error, RuntimeError::Cancelled) {
                    tracing::warn!(%message, "native rewind start failed; carrying kept turns");
                    return Ok(Attempt::Carry);
                }
                let status = match error {
                    RuntimeError::ChildUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
                    _ => StatusCode::BAD_GATEWAY,
                };
                let failure = CandidateFailure {
                    http: AppError::new(status, &message),
                    event: Some(Box::new(error.event_with_message(message.clone()))),
                };
                if selection == Selection::Pool && retryable_start_error(&error) {
                    if let RuntimeError::RateLimited {
                        retry_after_secs, ..
                    } = error
                        && let Some(key) = &self.cooldown_key
                    {
                        cooldown(
                            state,
                            key,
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
        let (buffered, first) =
            preflight(&mut stream, preflight_deadline(timeout), selection).await?;
        if native_rewind
            && buffered
                .iter()
                .all(|event| matches!(event, TurnEvent::Usage { .. }))
            && match &first {
                None => true,
                Some(TurnEvent::Error { code, .. }) => code != crate::turns::CANCELLED_CODE,
                _ => false,
            }
        {
            let message = match &first {
                Some(TurnEvent::Error { message, .. }) => message.as_str(),
                _ => "stream ended before output",
            };
            tracing::warn!(%message, "native rewind start failed; carrying kept turns");
            return Ok(Attempt::Carry);
        }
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
            // 最初のイベントの Error は retry_after を持たないので、combo の cooldown_seconds を使う。
            if code == "rate_limited"
                && let Some(key) = &self.cooldown_key
            {
                cooldown(state, key, message, cooldown_seconds).await;
            }
            return Ok(Attempt::Retry(CandidateFailure {
                http: AppError::new(StatusCode::SERVICE_UNAVAILABLE, message),
                event: first.map(Box::new),
            }));
        }
        if first.is_none() || matches!(&first, Some(TurnEvent::Error { .. })) {
            execution.handoff_attempt.cleanup().await;
        }
        if let Some(key) = &self.cooldown_key {
            state
                .pool_state
                .write()
                .await
                .entry(key.clone())
                .or_default()
                .last_used = Some(chrono::Utc::now());
        }
        unused_grant.keep();
        Ok(Attempt::Selected(Box::pin(
            futures_util::stream::iter(buffered.into_iter().chain(first)).chain(stream),
        )))
    }
}

impl ExecutionContext {
    /// turn の会話キー。呼び出し側が決めたキーを使い、無いときだけ履歴から導く。
    fn conversation(&self) -> String {
        self.configured_conversation.clone().unwrap_or_else(|| {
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
                kotoyose_storage::ResumeKey::encode(&self.owner, conversation, &candidate.name)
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

    /// 実行する alias の `run_target` イベント。combo の候補はその候補のモデル参照、
    /// 一時的な組み合わせは選んだモデル参照、保存済みの alias はその接続と model から作る。
    fn run_target(&self, name: &str) -> TurnEvent {
        let alias = &self.config.aliases[name];
        let combo = self.combo.as_ref();
        let model_ref = match (
            combo.and_then(|run| run.targets.get(name)),
            &self.composition,
        ) {
            (Some(target), _) => target.model_ref.clone(),
            (None, Composition::Adhoc { model, .. }) => model.clone(),
            (None, Composition::Named) => {
                alias_model_ref(&self.config, alias).unwrap_or_else(|| alias.model.clone())
            }
        };
        TurnEvent::RunTarget {
            model_ref,
            connection: alias.connection.clone(),
            combo: combo.map(|run| run.combo.clone()),
        }
    }

    fn turn_settings(&self) -> crate::delegation::TurnSettings {
        crate::delegation::TurnSettings {
            model: self.body.model.clone(),
            selection: self
                .body
                .selection
                .as_ref()
                .map(|selection| json!(selection)),
            reasoning_effort: self.body.reasoning_effort.clone(),
            cwd: self.body.cwd.clone(),
            approvals: super::chat_headers::flag(&self.headers, "x-kotoyose-approvals"),
        }
    }

    /// 親は再起床用の設定を、子は委譲元の情報を残す。
    fn record_metadata(&self) -> serde_json::Value {
        let mut metadata = json!({"messages": &self.body.messages});
        if let Some(origin) = self.origin.metadata() {
            metadata
                .as_object_mut()
                .expect("object")
                .extend(origin.as_object().expect("object").clone());
        }
        if !self.origin.is_child() {
            metadata[kotoyose_storage::meta::TURN_SETTINGS] = json!(self.turn_settings());
        }
        metadata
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
            received_at: self.received_at,
            conversation_key: Some(conversation),
            api_key_name: Some(self.owner.clone()),
            model: model.into(),
            provider,
            prompt: extract_prompt_text(&self.body.messages),
            streamed: self.body.stream || matches!(self.delivery, Delivery::Detached),
            session_event: Some(session_event.into()),
            metadata: self.record_metadata(),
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
    // 期限切れの cooldown は外し、1 日以上使われていない候補の行は捨てる。
    let now = chrono::Utc::now();
    for entry in states.values_mut() {
        if entry.cooldown_until.is_some_and(|until| until <= now) {
            entry.cooldown_until = None;
            entry.last_error = None;
        }
    }
    states.retain(|_, entry| {
        entry.cooldown_until.is_some()
            || entry
                .last_used
                .is_some_and(|used| now - used < chrono::Duration::days(1))
    });
    let entry = states.entry(key.into()).or_default();
    entry.cooldown_until = Some(
        chrono::Duration::try_seconds(i64::try_from(seconds).unwrap_or(i64::MAX))
            .and_then(|duration| chrono::Utc::now().checked_add_signed(duration))
            .unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC),
    );
    entry.last_error = Some(message.into());
}
