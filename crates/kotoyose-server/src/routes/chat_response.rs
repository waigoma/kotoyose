use super::chat_headers::EventFrames;
use crate::{error::AppError, turns::TextBlocks};
use axum::{
    Json,
    body::Body,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use kotoyose_domain::TurnEvent;
use kotoyose_protocol::{ChatCompletionRequest, turn_event_to_sse};
use kotoyose_runtime::TurnStream;
use serde_json::{Value, json};

pub(super) const TEXT_BLOCK_START_FRAME: &str = concat!(
    "event: kotoyose\n",
    r#"data: {"object":"kotoyose.event","kind":"text_block_start"}"#,
    "\n\n",
);

pub(super) fn assistant_role(mut chunk: Value) -> String {
    chunk["choices"] = json!([{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]);
    kotoyose_protocol::sse_data_line(&chunk)
}

pub(super) fn standard_event(event: &TurnEvent) -> bool {
    matches!(
        event,
        TurnEvent::TextDelta { .. } | TurnEvent::Done { .. } | TurnEvent::Error { .. }
    )
}

pub(super) async fn attached(
    body: &ChatCompletionRequest,
    id: &str,
    model: &str,
    events: EventFrames,
    mut stream: TurnStream,
) -> Result<Response, AppError> {
    let response = if body.stream {
        let chunk_id = format!("chatcmpl-{id}");
        let created = chrono::Utc::now().timestamp() as u64;
        let model = model.to_owned();
        let include_usage = body
            .stream_options
            .as_ref()
            .is_some_and(|o| o.include_usage);
        let bytes = async_stream::stream! {
            let base = json!({"id":chunk_id,"object":"chat.completion.chunk","created":created,"model":model});
            yield Ok::<_, std::convert::Infallible>(bytes::Bytes::from(assistant_role(base.clone())));
            let mut usage = json!({"prompt_tokens":0,"completion_tokens":0,"total_tokens":0});
            let mut blocks = TextBlocks::default();
            while let Some(event) = stream.next().await {
                if let TurnEvent::Usage { prompt_tokens, completion_tokens, .. } = &event {
                    usage = json!({"prompt_tokens":prompt_tokens,"completion_tokens":completion_tokens,"total_tokens":prompt_tokens+completion_tokens});
                }
                let standard = standard_event(&event);
                if (standard || events == EventFrames::Extended) && let Some(mut frame) = turn_event_to_sse(&chunk_id, created, &model, &event) {
                    if matches!(event, TurnEvent::Done {..}) && include_usage {
                        let mut final_usage = base.clone();
                        final_usage["choices"] = json!([]);
                        final_usage["usage"] = usage.clone();
                        frame = frame.replace("data: [DONE]\n\n", &format!("{}data: [DONE]\n\n", kotoyose_protocol::sse_data_line(&final_usage)));
                    }
                    if !standard { frame = format!("event: kotoyose\n{frame}"); }
                    if matches!(event, TurnEvent::Error {..}) { frame.push_str("data: [DONE]\n\n"); }
                    if events == EventFrames::Extended && blocks.observe(&event) {
                        frame.insert_str(0, TEXT_BLOCK_START_FRAME);
                    }
                    yield Ok::<_, std::convert::Infallible>(bytes::Bytes::from(frame));
                }
            }
        };
        (
            [
                ("content-type", "text/event-stream"),
                ("cache-control", "no-cache"),
            ],
            Body::from_stream(bytes),
        )
            .into_response()
    } else {
        let mut text = String::new();
        let mut usage = json!({"prompt_tokens":0,"completion_tokens":0,"total_tokens":0});
        let mut finish = "stop".to_owned();
        while let Some(event) = stream.next().await {
            match event {
                TurnEvent::TextDelta { text: t, .. } => text.push_str(&t),
                TurnEvent::Usage {
                    prompt_tokens,
                    completion_tokens,
                    ..
                } => {
                    usage = json!({"prompt_tokens":prompt_tokens,"completion_tokens":completion_tokens,"total_tokens":prompt_tokens+completion_tokens})
                }
                TurnEvent::Done { finish_reason, .. } => finish = finish_reason,
                TurnEvent::Error { message, .. } => {
                    return Err(AppError::new(StatusCode::BAD_GATEWAY, message));
                }
                _ => {}
            }
        }
        let message = json!({"role":"assistant","content":text});
        Json(json!({"id":format!("chatcmpl-{id}"),"object":"chat.completion","created":chrono::Utc::now().timestamp(),"model":model,"choices":[{"index":0,"message":message,"finish_reason":finish}],"usage":usage})).into_response()
    };
    Ok(response)
}
