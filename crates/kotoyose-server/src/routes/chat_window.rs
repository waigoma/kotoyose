//! 実行側が報告しなかったコンテキスト窓を、設定の engine の値で補う。
use futures_util::StreamExt;
use kotoyose_domain::TurnEvent;
use kotoyose_runtime::TurnStream;

/// `Usage` の `context_window` が空のときだけ `window` を入れる。実行側の値は上書きしない。
pub(super) fn fill_context_window(stream: TurnStream, window: Option<u64>) -> TurnStream {
    let Some(window) = window else {
        return stream;
    };
    Box::pin(stream.map(move |event| match event {
        TurnEvent::Usage {
            prompt_tokens,
            completion_tokens,
            cache_read_tokens,
            input_includes_cache,
            cache_read_unknown,
            cache_write_tokens,
            cost_usd,
            context_tokens,
            context_window: None,
        } => TurnEvent::Usage {
            prompt_tokens,
            completion_tokens,
            cache_read_tokens,
            input_includes_cache,
            cache_read_unknown,
            cache_write_tokens,
            cost_usd,
            context_tokens,
            context_window: Some(window),
        },
        other => other,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(context_window: Option<u64>) -> TurnEvent {
        TurnEvent::Usage {
            prompt_tokens: 1,
            completion_tokens: 2,
            cache_read_tokens: 0,
            input_includes_cache: false,
            cache_read_unknown: false,
            cache_write_tokens: 0,
            cost_usd: None,
            context_tokens: Some(5),
            context_window,
        }
    }

    async fn run(events: Vec<TurnEvent>, window: Option<u64>) -> Vec<TurnEvent> {
        fill_context_window(Box::pin(futures_util::stream::iter(events)), window)
            .collect()
            .await
    }

    #[tokio::test]
    async fn fills_only_a_missing_window() {
        let events = vec![
            usage(None),
            usage(Some(1000)),
            TurnEvent::Done {
                runtime_session_id: None,
                finish_reason: "stop".into(),
            },
        ];
        let out = run(events.clone(), Some(200_000)).await;
        assert_eq!(out[0], usage(Some(200_000)));
        assert_eq!(out[1], usage(Some(1000)));
        assert_eq!(out[2], events[2]);
    }

    #[tokio::test]
    async fn unknown_window_leaves_events_untouched() {
        let events = vec![usage(None)];
        assert_eq!(run(events.clone(), None).await, events);
    }
}
