use futures_util::StreamExt;
use kotoyose_domain::TurnEvent;
use kotoyose_runtime::TurnStream;

pub(super) fn guarded_stream(stream: TurnStream, secrets: Vec<String>) -> TurnStream {
    Box::pin(async_stream::stream! {
        let mut stream = stream;
        let mut text = kotoyose_runtime::redact::BlockOutputGuard::new(secrets.clone());
        let mut thinking = kotoyose_runtime::redact::OutputGuard::new(secrets.clone());
        while let Some(event) = stream.next().await {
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
                _ => {}
            }
            if matches!(event, TurnEvent::Done { .. } | TurnEvent::Error { .. }) {
                let ready = thinking.finish();
                if !ready.is_empty() { yield TurnEvent::ThinkingDelta { text: ready }; }
                for (block, text) in text.finish() {
                    yield safe_text_delta(text, block, &secrets);
                }
            }
            let mut value = serde_json::to_value(&event).expect("turn event");
            kotoyose_runtime::redact::redact_value(&mut value, &secrets);
            yield serde_json::from_value(value).expect("redacted turn event");
        }
        let ready = thinking.finish();
        if !ready.is_empty() { yield TurnEvent::ThinkingDelta { text: ready }; }
        for (block, text) in text.finish() {
            yield safe_text_delta(text, block, &secrets);
        }
    })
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
