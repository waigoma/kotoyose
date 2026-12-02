use crate::turns::cancelled_event;
use futures_util::StreamExt;
use kotoyose_domain::TurnEvent;
use kotoyose_runtime::TurnStream;
use tokio::sync::watch;

#[cfg(test)]
pub(super) fn guarded_stream(stream: TurnStream, secrets: Vec<String>) -> TurnStream {
    guarded_cancellable_stream(stream, secrets, None)
}

/// キャンセル通知を待つ。通知源が無い、または閉じている場合は待ち続ける。
async fn cancelled(cancel: &mut Option<watch::Receiver<bool>>) {
    if let Some(cancel) = cancel
        && cancel.changed().await.is_ok()
    {
        return;
    }
    std::future::pending::<()>().await;
}

/// 出力を伏せ字化する。キャンセル時は保留中のテキストを流し切ってから cancelled で終える。
pub(super) fn guarded_cancellable_stream(
    stream: TurnStream,
    secrets: Vec<String>,
    mut cancel: Option<watch::Receiver<bool>>,
) -> TurnStream {
    Box::pin(async_stream::stream! {
        let mut stream = stream;
        let mut text = kotoyose_runtime::redact::BlockOutputGuard::new(secrets.clone());
        let mut thinking = kotoyose_runtime::redact::OutputGuard::new(secrets.clone());
        loop {
            let event = tokio::select! {
                biased;
                _ = cancelled(&mut cancel) => {
                    drop(stream);
                    for flushed in flush(&mut text, &mut thinking, &secrets) { yield flushed; }
                    yield cancelled_event();
                    return;
                }
                event = stream.next() => match event {
                    Some(event) => event,
                    None => break,
                },
            };
            match &event {
                TurnEvent::TextDelta { text: delta, block } => {
                    for (block, text) in text.push(delta, block.as_deref()) {
                        yield safe_text_delta(text, block, &secrets);
                    }
                    continue;
                }
                TurnEvent::ThinkingDelta { text: delta } => {
                    let ready = thinking.push(delta);
                    if !ready.is_empty() { yield TurnEvent::ThinkingDelta { text: ready }; }
                    continue;
                }
                // ツールなど別種のイベントの前に、保留中のテキストを順序どおり確定させる。
                _ => for flushed in flush(&mut text, &mut thinking, &secrets) { yield flushed; },
            }
            let mut value = serde_json::to_value(&event).expect("turn event");
            kotoyose_runtime::redact::redact_value(&mut value, &secrets);
            yield serde_json::from_value(value).expect("redacted turn event");
        }
        for flushed in flush(&mut text, &mut thinking, &secrets) { yield flushed; }
    })
}

fn flush(
    text: &mut kotoyose_runtime::redact::BlockOutputGuard,
    thinking: &mut kotoyose_runtime::redact::OutputGuard,
    secrets: &[String],
) -> Vec<TurnEvent> {
    let mut events = Vec::new();
    let ready = thinking.finish();
    if !ready.is_empty() {
        events.push(TurnEvent::ThinkingDelta { text: ready });
    }
    events.extend(
        text.finish()
            .into_iter()
            .map(|(block, text)| safe_text_delta(text, block, secrets)),
    );
    events
}

fn safe_text_delta(text: String, block: Option<String>, secrets: &[String]) -> TurnEvent {
    TurnEvent::TextDelta {
        text,
        block: block.map(|id| kotoyose_runtime::redact::redact(&id, secrets)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn text_before_a_tool_is_flushed_in_order() {
        let text = "Here is the then report the result to you.";
        let events = [
            TurnEvent::TextDelta {
                text: text.into(),
                block: Some("m:0".into()),
            },
            TurnEvent::ToolCall {
                id: "t".into(),
                kind: "read".into(),
                title: "Read".into(),
                name: "Read".into(),
                status: "in_progress".into(),
                input: None,
            },
        ];
        let out: Vec<_> = guarded_stream(Box::pin(futures_util::stream::iter(events)), vec![])
            .collect()
            .await;
        let [
            TurnEvent::TextDelta { text: a, block },
            TurnEvent::TextDelta { text: b, .. },
            TurnEvent::ToolCall { .. },
        ] = &out[..]
        else {
            panic!("unexpected order: {out:?}");
        };
        assert_eq!(format!("{a}{b}"), text);
        assert_eq!(block.as_deref(), Some("m:0"));
    }

    #[tokio::test]
    async fn cancellation_flushes_held_text_before_the_cancelled_error() {
        let (signal, receiver) = watch::channel(false);
        let source = async_stream::stream! {
            yield TurnEvent::TextDelta { text: "Here is the then report t".into(), block: Some("m:0".into()) };
            futures_util::future::pending::<()>().await;
        };
        let mut out = guarded_cancellable_stream(Box::pin(source), vec![], Some(receiver));
        let mut text = String::new();
        // 保留分があるため、キャンセル前は先頭部分だけが届く。
        let first = out.next().await.unwrap();
        let TurnEvent::TextDelta { text: head, .. } = first else {
            panic!("expected text");
        };
        text.push_str(&head);
        signal.send(true).unwrap();
        while let Some(event) = out.next().await {
            match event {
                TurnEvent::TextDelta { text: tail, .. } => text.push_str(&tail),
                TurnEvent::Error { code, .. } => {
                    assert_eq!(code, "cancelled");
                    assert_eq!(text, "Here is the then report t");
                    return;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        panic!("stream ended without cancelled error");
    }

    #[tokio::test]
    async fn guard_keeps_blocks_and_redacts_across_the_boundary() {
        let input = [("private-", "one"), ("value. Two", "two")].map(|(text, block)| {
            TurnEvent::TextDelta {
                text: text.into(),
                block: Some(block.into()),
            }
        });
        let events: Vec<_> = guarded_stream(
            Box::pin(futures_util::stream::iter(input)),
            vec!["private-value".into()],
        )
        .collect()
        .await;
        assert_eq!(
            events,
            [
                TurnEvent::TextDelta {
                    text: "[REDACTED]".into(),
                    block: Some("one".into())
                },
                TurnEvent::TextDelta {
                    text: ". Two".into(),
                    block: Some("two".into())
                },
            ]
        );
    }
}
