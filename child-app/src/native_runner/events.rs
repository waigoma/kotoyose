use anyhow::{Context, Result, ensure};
use kotoyose_domain::TurnEvent;
use serde_json::{Value, json};

pub(super) fn event_frame(event: TurnEvent, text: &mut String) -> Result<(&'static str, Value)> {
    let mut body = serde_json::to_value(&event)?;
    Ok(match event {
        TurnEvent::TextDelta { text: delta, .. } => {
            ensure!(
                text.len() + delta.len() <= crate::frame::MAX_RECORD / 2,
                "turn text exceeds result capacity"
            );
            text.push_str(&delta);
            body.as_object_mut()
                .context("turn event must serialize as an object")?
                .remove("type");
            ("delta", body)
        }
        TurnEvent::ToolCall { .. } => ("tool_call", body),
        TurnEvent::PermissionRequest { .. } => ("permission_request", body),
        TurnEvent::Done {
            runtime_session_id,
            finish_reason,
        } => (
            "result",
            json!({"text":text,"runtime_session_id":runtime_session_id,"finish_reason":finish_reason}),
        ),
        TurnEvent::Error { .. } => ("error", body),
        _ => ("turn_event", body),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_delta_keeps_block_when_known() {
        let mut output = String::new();
        for block in [None, Some("message:0".into())] {
            let (kind, payload) = event_frame(
                TurnEvent::TextDelta {
                    text: "x".into(),
                    block: block.clone(),
                },
                &mut output,
            )
            .unwrap();
            let mut expected = json!({"text":"x"});
            if let Some(block) = block {
                expected["block"] = json!(block);
            }
            assert_eq!((kind, payload), ("delta", expected));
        }
        assert_eq!(output, "xx");
    }
}
