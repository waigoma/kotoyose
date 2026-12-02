use futures_util::StreamExt;
use kotoyose_domain::TurnEvent;
use kotoyose_runtime::TurnStream;

pub(super) fn guarded_stream(stream: TurnStream, secrets: Vec<String>) -> TurnStream {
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
