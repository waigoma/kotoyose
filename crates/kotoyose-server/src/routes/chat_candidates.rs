use crate::error::AppError;
use axum::http::StatusCode;
use std::collections::BTreeSet;

pub(super) fn candidates(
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Selection {
    Alias,
    Pool,
}

impl Selection {
    pub(super) fn for_model(config: &kotoyose_domain::ConfigV2, model: &str) -> Self {
        if config.pools.contains_key(model) {
            Self::Pool
        } else {
            Self::Alias
        }
    }
}

// 候補のイベントを公開する前に確認し、まだ出力がないときだけ再試行する。
pub(super) async fn preflight(
    stream: &mut kotoyose_runtime::TurnStream,
    timeout: std::time::Duration,
    selection: Selection,
) -> Result<
    (
        Vec<kotoyose_domain::TurnEvent>,
        Option<kotoyose_domain::TurnEvent>,
    ),
    AppError,
> {
    use futures_util::StreamExt;
    use kotoyose_domain::TurnEvent;
    const MAX_PREFIX_EVENTS: usize = 128;
    let mut buffered = Vec::new();
    let first = loop {
        let event = tokio::time::timeout(timeout, stream.next()).await;
        let event = match event {
            Ok(event) => event,
            Err(_) if selection == Selection::Pool => {
                break Some(TurnEvent::Error {
                    code: "timeout".into(),
                    message: "turn timed out".into(),
                    retryable: true,
                });
            }
            Err(_) => {
                return Err(AppError::new(StatusCode::GATEWAY_TIMEOUT, "turn timed out"));
            }
        };
        match event {
            Some(event @ (TurnEvent::ThinkingDelta { .. } | TurnEvent::Usage { .. })) => {
                buffered.push(event)
            }
            other => break other,
        }
        if buffered.len() >= MAX_PREFIX_EVENTS {
            break None;
        }
    };
    Ok((buffered, first))
}
