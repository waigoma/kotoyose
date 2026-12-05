use super::chat_context::ExecutionContext;
use super::{handoff, sessions_continue::source_rows};
use crate::error::AppError;
use axum::http::StatusCode;
use kotoyose_domain::{Driver, Placement};
use kotoyose_protocol::rewind::ForkFrom;
use kotoyose_storage::{ForkKind, ForkMode, HandoffRecord, InteractionRecord, SessionDetail};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Plan {
    Empty,
    Carry,
    History,
    Fork(ForkFrom),
}

impl Plan {
    pub(super) fn mode(&self) -> ForkMode {
        match self {
            Self::Carry => ForkMode::Handoff,
            _ => ForkMode::Native,
        }
    }
}

#[derive(Clone, Copy)]
enum Compatibility {
    Matching,
    DifferentTarget,
    MultipleRuntimeSessions,
}

#[derive(Clone, Copy)]
enum CliFork {
    Supported,
    Unavailable,
}

fn decide(
    last: Option<&InteractionRecord>,
    driver: Driver,
    compatibility: Compatibility,
    cli_fork: CliFork,
) -> Plan {
    match (last, driver, compatibility, cli_fork) {
        (None, ..) => Plan::Empty,
        (_, _, Compatibility::DifferentTarget | Compatibility::MultipleRuntimeSessions, _) => {
            Plan::Carry
        }
        (_, Driver::Openai, ..) => Plan::History,
        (
            Some(row),
            Driver::Claude | Driver::Codex,
            Compatibility::Matching,
            CliFork::Supported,
        ) => match (row.runtime(), row.runtime_turn_ref.as_deref()) {
            (Some(session_id), Some(at)) => Plan::Fork(ForkFrom {
                session_id: session_id.into(),
                at: at.into(),
            }),
            _ => Plan::Carry,
        },
        _ => Plan::Carry,
    }
}

fn plan(
    execution: &ExecutionContext,
    name: &str,
    cwd: Option<&str>,
    rows: &[InteractionRecord],
) -> Plan {
    let alias = &execution.config.aliases[name];
    let connection = &execution.config.connections[&alias.connection];
    let Some(source) = rows.last() else {
        return Plan::Empty;
    };
    let expected_model = kotoyose_domain::alias_model_ref(&execution.config, alias);
    let current_source = execution.config.aliases.get(&source.model);
    let same_model = if let Some(model) = source.metadata["rewind_target"]["model"].as_str() {
        model == alias.model
    } else {
        match source.metadata["run_target"]["model_ref"].as_str() {
            Some(model) => Some(model) == expected_model.as_deref(),
            None => {
                source.model == name
                    || expected_model.as_ref().is_some_and(|model| {
                        current_source
                            .and_then(|alias| {
                                kotoyose_domain::alias_model_ref(&execution.config, alias)
                            })
                            .as_ref()
                            == Some(model)
                    })
            }
        }
    };
    // CLI の種類が記録されていない旧ターンでは、現在の接続設定から分岐元を推測しない。
    let same_driver = source.metadata["rewind_target"]["driver"]
        == serde_json::json!(connection.driver)
        || (connection.driver == Driver::Openai
            && source.metadata["rewind_target"]["driver"].is_null()
            && source.provider.as_deref() == Some("openai"));
    let compatible =
        same_model && same_driver && source.metadata["rewind_target"]["cwd"].as_str() == cwd;
    let single_runtime = rows
        .last()
        .is_none_or(|last| rows.iter().all(|row| row.runtime() == last.runtime()));
    let compatibility = match (compatible, single_runtime) {
        (false, _) => Compatibility::DifferentTarget,
        (true, false) => Compatibility::MultipleRuntimeSessions,
        (true, true) => Compatibility::Matching,
    };
    let cli_fork = match &alias.place {
        Placement::Child(child) => match execution
            .state
            .child_hub
            .child_feature(child, kotoyose_protocol::rewind::FEATURE)
        {
            crate::child_hub::ChildFeature::Supported => CliFork::Supported,
            _ => CliFork::Unavailable,
        },
        _ => CliFork::Supported,
    };
    decide(rows.last(), connection.driver, compatibility, cli_fork)
}

pub(super) fn cut(rows: &mut Vec<InteractionRecord>, id: i64) -> Result<String, AppError> {
    let index = rows.iter().position(|row| row.id == id).ok_or_else(|| {
        AppError::new(
            StatusCode::BAD_REQUEST,
            "cut interaction is outside the source conversation",
        )
    })?;
    let preview = rows[index].prompt.chars().take(40).collect();
    rows.truncate(index);
    Ok(preview)
}

#[derive(Default)]
pub(super) enum Input {
    #[default]
    None,
    Fork(ForkFrom),
    Resume(String),
    History(Vec<InteractionRecord>),
}

impl Plan {
    pub(super) fn input(self, record: &HandoffRecord) -> Input {
        match self {
            Self::Fork(fork) => Input::Fork(fork),
            Self::History => Input::History(kept_rows(record)),
            Self::Empty | Self::Carry => Input::None,
        }
    }
}

pub(super) fn invalid_cut() -> AppError {
    AppError::new(
        StatusCode::BAD_REQUEST,
        "cut interaction is outside the source conversation",
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Strategy {
    PreferNative,
    Carry,
}

#[derive(Default)]
pub(super) struct Prepared {
    pub block: Option<String>,
    pub input: Input,
}

pub(super) async fn prepare(
    execution: &ExecutionContext,
    name: &str,
    key: &str,
    cwd: Option<&str>,
    existing: Option<&SessionDetail>,
    strategy: Strategy,
) -> Result<Prepared, AppError> {
    if execution.owner != crate::ADMIN_OWNER || execution.policy.is_some() {
        return Ok(Prepared::default());
    }
    let state = &execution.state;
    let stored = state.sessions.handoff(key, &execution.owner).await?;
    let alias = &execution.config.aliases[name];
    let driver = execution.config.connections[&alias.connection].driver;
    if driver == Driver::Openai
        && execution.body.messages.len() != 1
        && (execution.body.rewind.is_some()
            || (execution.body.handoff.is_none()
                && stored.as_ref().is_some_and(|record| {
                    record.kind == ForkKind::Rewind && record.mode == ForkMode::Native
                })))
    {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "rewind requires exactly one message for an OpenAI target",
        ));
    }
    let Some(request) = &execution.body.rewind else {
        if execution.body.handoff.is_none()
            && let Some(record) = &stored
            && record.kind == ForkKind::Rewind
            && record.mode == ForkMode::Native
        {
            let block = handoff::stored_block(execution, name, cwd, record)?;
            if record.turns_total == 0 {
                return Ok(Prepared::default());
            }
            if driver == Driver::Openai && record.fork_from.is_none() && record.kept.is_some() {
                return Ok(Prepared {
                    input: Input::History(kept_rows(record)),
                    block: None,
                });
            }
            let compatible = record.fork_driver == Some(driver)
                && record.cwd.as_deref() == cwd
                && record.place == alias.place.name();
            if compatible
                && let Some(session_id) = existing
                    .into_iter()
                    .flat_map(|detail| detail.interactions.iter().rev())
                    .filter(|row| {
                        row.model == name
                            && row.status == "completed"
                            && row.metadata["rewind_target"]["cwd"].as_str() == cwd
                            && row.metadata["rewind_target"]["driver"] == serde_json::json!(driver)
                            && row.metadata["rewind_target"]["model"] == alias.model
                    })
                    .find_map(InteractionRecord::runtime)
            {
                return Ok(Prepared {
                    input: Input::Resume(session_id.into()),
                    block: None,
                });
            }
            if strategy == Strategy::PreferNative
                && compatible
                && let Some(fork) = &record.fork_from
            {
                return Ok(Prepared {
                    input: Input::Fork(fork.clone()),
                    block: None,
                });
            }
            return Ok(Prepared {
                block: Some(block),
                input: Input::None,
            });
        }
        return Ok(Prepared {
            block: handoff::prepare(execution, name, key, cwd, existing, stored).await?,
            input: Input::None,
        });
    };
    if execution.body.handoff.is_some() {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "rewind and handoff are mutually exclusive",
        ));
    }
    let request: kotoyose_protocol::rewind::Rewind = serde_json::from_value(request.clone())
        .map_err(|_| AppError::new(StatusCode::BAD_REQUEST, "invalid rewind request"))?;
    handoff::check_new(
        execution,
        key,
        existing,
        stored.as_ref(),
        &request.source_session,
        ForkKind::Rewind,
    )?;
    if strategy == Strategy::Carry
        && let Some(previous) = &stored
        && execution.handoff_attempt.generation() == Some(previous.created_at)
    {
        handoff::stored_block(execution, name, cwd, previous)?;
        let mut record = previous.clone();
        record.mode = ForkMode::Handoff;
        record.fork_from = None;
        record.fork_driver = None;
        let rows = kept_rows(&record);
        let block =
            handoff::save_record(execution, name, key, Some(previous), record, &rows).await?;
        return Ok(Prepared {
            block,
            input: Input::None,
        });
    }
    let rows = source_rows(
        state,
        &request.source_session,
        request.source_runtime_session_id.as_deref(),
        request.source_provider.as_deref(),
        None,
    )
    .await?;
    let owner = rows
        .iter()
        .find(|row| row.id == request.before_interaction)
        .ok_or_else(invalid_cut)?
        .api_key_name
        .clone();
    let mut history = handoff::chain_from(
        state,
        &request.source_session,
        rows.into_iter()
            .filter(|row| row.api_key_name == owner)
            .collect(),
    )
    .await?;
    let preview = cut(&mut history.rows, request.before_interaction)?;
    if let Some(last) = history.rows.last_mut()
        && last.conversation_key.is_some()
        && last.metadata.get("run_target").is_none()
        && let Some(target) = state
            .sessions
            .list_events(last.id)
            .await?
            .into_iter()
            .find(|event| event.kind == "run_target")
            .and_then(|event| event.payload)
    {
        last.metadata["run_target"] = target;
    }
    let plan = match strategy {
        Strategy::PreferNative => plan(execution, name, cwd, &history.rows),
        Strategy::Carry => Plan::Carry,
    };
    let mut record = handoff::make_record(
        execution,
        name,
        cwd,
        kotoyose_protocol::ChatHandoff {
            source_session: request.source_session,
            source_provider: request.source_provider,
            source_runtime_session_id: request.source_runtime_session_id,
        },
        &history,
    )?;
    record.kind = ForkKind::Rewind;
    record.mode = plan.mode();
    record.cut_before = Some(request.before_interaction);
    record.cut_preview = Some(preview);
    if let Plan::Fork(fork) = &plan {
        record.fork_from = Some(fork.clone());
        record.fork_driver = Some(driver);
    }
    let input = plan.input(&record);
    let block =
        handoff::save_record(execution, name, key, stored.as_ref(), record, &history.rows).await?;
    Ok(Prepared { block, input })
}

pub(super) fn kept_rows(record: &HandoffRecord) -> Vec<InteractionRecord> {
    record
        .kept
        .iter()
        .flatten()
        .map(InteractionRecord::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_table() {
        let row = InteractionRecord {
            runtime_session_id: Some("session".into()),
            runtime_turn_ref: Some("turn".into()),
            ..Default::default()
        };
        use CliFork::*;
        use Compatibility::*;
        for (last, driver, compatibility, cli_fork, expected) in [
            (
                None,
                Driver::Claude,
                DifferentTarget,
                Unavailable,
                Plan::Empty,
            ),
            (
                Some(&row),
                Driver::Claude,
                DifferentTarget,
                Supported,
                Plan::Carry,
            ),
            (
                Some(&row),
                Driver::Codex,
                MultipleRuntimeSessions,
                Supported,
                Plan::Carry,
            ),
            (
                Some(&row),
                Driver::Claude,
                Matching,
                Supported,
                Plan::Fork(ForkFrom {
                    session_id: "session".into(),
                    at: "turn".into(),
                }),
            ),
            (
                Some(&row),
                Driver::Codex,
                Matching,
                Supported,
                Plan::Fork(ForkFrom {
                    session_id: "session".into(),
                    at: "turn".into(),
                }),
            ),
            (
                Some(&row),
                Driver::Claude,
                Matching,
                Unavailable,
                Plan::Carry,
            ),
            (Some(&row), Driver::Acp, Matching, Supported, Plan::Carry),
            (
                Some(&row),
                Driver::Openai,
                Matching,
                Unavailable,
                Plan::History,
            ),
        ] {
            assert_eq!(decide(last, driver, compatibility, cli_fork), expected);
        }
        assert_eq!(
            decide(
                Some(&InteractionRecord::default()),
                Driver::Claude,
                Matching,
                Supported
            ),
            Plan::Carry
        );
    }

    #[test]
    fn cut_excludes_target_and_later_turns() {
        let mut rows: Vec<_> = (1..=3)
            .map(|id| InteractionRecord {
                id,
                prompt: "語".repeat(41),
                ..Default::default()
            })
            .collect();
        assert!(cut(&mut rows, 4).is_err());
        assert_eq!(cut(&mut rows, 2).unwrap(), "語".repeat(40));
        assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), [1]);
    }
}
