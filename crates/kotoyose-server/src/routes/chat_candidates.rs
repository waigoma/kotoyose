use crate::error::AppError;
use axum::http::StatusCode;
use std::time::Duration;
use tokio::time::Instant;

const PREFLIGHT_LIMIT: Duration = Duration::from_secs(300);

/// 起動後、最初の実質的なイベントを待つ期限。
pub(super) fn preflight_deadline(timeout: Duration) -> Instant {
    Instant::now() + timeout.min(PREFLIGHT_LIMIT)
}

/// 実行する alias 名。combo は呼び出し側 (`chat_combo::expand`) が候補ごとの一時 alias に展開済みで、
/// ここで引くのは保存済みまたは一時的な alias だけ。combo 名そのものは alias ではないので 404 になる。
pub(crate) fn candidates(
    config: &kotoyose_domain::ConfigV2,
    model: &str,
) -> Result<Vec<String>, AppError> {
    if config.aliases.contains_key(model) {
        Ok(vec![model.to_owned()])
    } else {
        Err(AppError::new(StatusCode::NOT_FOUND, "model not found"))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Selection {
    Alias,
    /// combo。使用上限に当たった候補は次へ回す。
    Pool,
}

impl Selection {
    pub(super) fn for_model(config: &kotoyose_domain::ConfigV2, model: &str) -> Self {
        if super::chat_combo::is_combo_alias(config, model) {
            Self::Pool
        } else {
            Self::Alias
        }
    }
}

// 候補のイベントを公開する前に確認し、まだ出力がないときだけ再試行する。
pub(super) async fn preflight(
    stream: &mut kotoyose_runtime::TurnStream,
    deadline: Instant,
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
        let event = tokio::time::timeout_at(deadline, stream.next()).await;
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use kotoyose_domain::TurnEvent;

    #[tokio::test(start_paused = true)]
    async fn preflight_never_waits_longer_than_300_seconds() {
        let mut stream: kotoyose_runtime::TurnStream = Box::pin(futures_util::stream::pending());
        let start = tokio::time::Instant::now();
        assert!(
            preflight(
                &mut stream,
                preflight_deadline(Duration::from_secs(3600)),
                Selection::Alias
            )
            .await
            .is_err()
        );
        assert_eq!(start.elapsed(), Duration::from_secs(300));
    }

    fn thinking() -> TurnEvent {
        TurnEvent::ThinkingDelta { text: "t".into() }
    }

    fn text(text: &str) -> TurnEvent {
        TurnEvent::TextDelta {
            text: text.into(),
            block: None,
        }
    }

    #[tokio::test]
    async fn preflight_holds_back_thinking_and_usage_until_the_first_real_event() {
        let mut stream: kotoyose_runtime::TurnStream = Box::pin(futures_util::stream::iter([
            thinking(),
            thinking(),
            text("hello"),
            text("world"),
        ]));
        let (buffered, first) = preflight(
            &mut stream,
            preflight_deadline(Duration::from_secs(1)),
            Selection::Alias,
        )
        .await
        .unwrap();
        assert_eq!(buffered.len(), 2);
        assert!(matches!(first, Some(TurnEvent::TextDelta { ref text, .. }) if text == "hello"));
        // 呼び出し側は buffered と first を前に付けて再生する。残りは取りこぼさない。
        let rest = stream.collect::<Vec<_>>().await;
        assert!(matches!(&rest[..], [TurnEvent::TextDelta { text, .. }] if text == "world"));
    }

    #[tokio::test]
    async fn preflight_stops_buffering_at_the_prefix_limit() {
        let mut stream: kotoyose_runtime::TurnStream = Box::pin(futures_util::stream::iter(
            (0..200).map(|_| thinking()).chain([text("late")]),
        ));
        let (buffered, first) = preflight(
            &mut stream,
            preflight_deadline(Duration::from_secs(1)),
            Selection::Alias,
        )
        .await
        .unwrap();
        assert_eq!(buffered.len(), 128);
        assert!(first.is_none());
        assert_eq!(stream.collect::<Vec<_>>().await.len(), 200 - 128 + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_start_is_a_504_for_an_alias_and_a_retryable_event_for_a_pool() {
        let silent =
            || -> kotoyose_runtime::TurnStream { Box::pin(futures_util::stream::pending()) };
        let alias = preflight(
            &mut silent(),
            preflight_deadline(Duration::from_secs(5)),
            Selection::Alias,
        )
        .await;
        assert!(matches!(alias, Err(error) if error.status == StatusCode::GATEWAY_TIMEOUT));
        let (buffered, first) = preflight(
            &mut silent(),
            preflight_deadline(Duration::from_secs(5)),
            Selection::Pool,
        )
        .await
        .unwrap();
        assert!(buffered.is_empty());
        assert!(matches!(
            first,
            Some(TurnEvent::Error { code, retryable: true, .. }) if code == "timeout"
        ));
    }
}
