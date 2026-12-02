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

pub(super) fn bounded_frame(
    id: u32,
    kind: &str,
    mut payload: Value,
) -> Result<crate::frame::Frame> {
    let frame = crate::frame::Frame::try_new(id, kind, payload.clone());
    if frame.is_ok() {
        return frame;
    }
    match payload["type"].as_str() {
        Some("tool_call") => payload["input"] = json!({"truncated": true}),
        Some("tool_result") => {
            payload["output"] = json!({"truncated": true});
            // 旧形式の summary にもツール出力の全文が入る場合がある。
            payload["summary"] = json!("");
        }
        _ => return frame,
    }
    crate::frame::Frame::try_new(id, kind, payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversize_tool_event_omits_details_and_keeps_identity() {
        for (kind, field) in [("tool_call", "input"), ("tool_result", "output")] {
            let mut payload = json!({"type": kind, "id": "tool"});
            payload[field] = json!("x".repeat(crate::frame::MAX_RECORD));
            if kind == "tool_result" {
                payload["summary"] = payload[field].clone();
            }
            let frame = bounded_frame(7, kind, payload).unwrap();
            let body: Value = frame.payload().unwrap();
            assert_eq!(body["type"], kind);
            assert_eq!(body["id"], "tool");
            assert_eq!(body[field], json!({"truncated": true}));
        }
    }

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
