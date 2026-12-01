//! 完了時に確定する runtime ID とイベントを、同じ interaction に保存する。
use crate::state::AppState;
use futures_util::StreamExt;
use kotoyose_domain::TurnEvent;
use kotoyose_runtime::TurnStream;
use kotoyose_storage::{InteractionEventRow, InteractionRecord, SessionRecord, StorageError};
use serde_json::json;
use std::sync::Arc;

struct Transcript {
    state: Arc<AppState>,
    record: InteractionRecord,
    id: Option<i64>,
    events: Vec<InteractionEventRow>,
    text: String,
    tokens: (Option<i32>, Option<i32>),
    finished: bool,
    approval_ids: Vec<String>,
}
impl Transcript {
    async fn persist(&mut self, failure: Option<&str>) -> Result<(), StorageError> {
        let id = match self.id {
            Some(id) => id,
            None => {
                let id = self
                    .state
                    .sessions
                    .record_received(self.record.clone())
                    .await?;
                self.id = Some(id);
                id
            }
        };
        for mut event in self.events.drain(..) {
            event.interaction_id = id;
            self.state.sessions.append_event(event).await?;
        }
        if let Some(message) = failure {
            self.state.sessions.record_failed(id, message).await?;
        } else {
            self.state
                .sessions
                .record_completed(id, &self.text, self.tokens.0, self.tokens.1)
                .await?;
        }
        self.finished = true;
        Ok(())
    }
}
impl Drop for Transcript {
    fn drop(&mut self) {
        {
            let mut owners = self.state.approval_owners.lock().expect("approval owners");
            for id in &self.approval_ids {
                owners.remove(id);
            }
        }
        if self.finished {
            return;
        }
        let state = self.state.clone();
        let record = self.record.clone();
        let id = self.id;
        let events = std::mem::take(&mut self.events);
        // HTTP body を未消費のまま破棄した場合も、失敗として記録する。
        tokio::spawn(async move {
            let result = async {
                let id = match id {
                    Some(id) => id,
                    None => state.sessions.record_received(record).await?,
                };
                for mut event in events {
                    event.interaction_id = id;
                    state.sessions.append_event(event).await?;
                }
                state
                    .sessions
                    .record_failed(id, "turn cancelled or incomplete")
                    .await?;
                Ok::<_, StorageError>(())
            }
            .await;
            if let Err(error) = result {
                tracing::error!(%error,"cancelled turn persistence failed");
            }
        });
    }
}
pub(super) fn recorded_stream(
    state: Arc<AppState>,
    mut stream: TurnStream,
    record: InteractionRecord,
    cache_key: String,
) -> TurnStream {
    let transcript = Transcript {
        state: state.clone(),
        record,
        id: None,
        events: Vec::new(),
        text: String::new(),
        tokens: (None, None),
        finished: false,
        approval_ids: Vec::new(),
    };
    Box::pin(async_stream::stream! {
        let mut transcript=transcript;
        while let Some(event)=stream.next().await {
            if let TurnEvent::PermissionRequest { request_id, .. } = &event
                && let Some(owner) = &transcript.record.api_key_name {
                    state.approval_owners.lock().expect("approval owners").insert(request_id.clone(), owner.clone());
                    transcript.approval_ids.push(request_id.clone());
            }
            let payload=serde_json::to_value(&event).expect("turn event");
            transcript.events.push(InteractionEventRow {id:0,interaction_id:0,seq:transcript.events.len() as i32,ts:chrono::Utc::now(),kind:payload["type"].as_str().unwrap_or("unknown").into(),tool_name:payload["name"].as_str().map(str::to_owned),summary:None,payload:Some(payload)});
            let terminal=matches!(event,TurnEvent::Done {..}|TurnEvent::Error {..});
            let result=match &event {
                TurnEvent::TextDelta {text}=>{transcript.text.push_str(text);Ok(())},
                TurnEvent::Usage {prompt_tokens,completion_tokens,..}=>{transcript.tokens=(i32::try_from(*prompt_tokens).ok(),i32::try_from(*completion_tokens).ok());Ok(())},
                TurnEvent::Done {runtime_session_id,..}=>{
                    transcript.record.runtime_session_id=runtime_session_id.clone();
                    if let Some(runtime)=runtime_session_id {
                        state.runtime.sessions.insert(cache_key.clone(),runtime.clone());
                        state.sessions.upsert_session(SessionRecord {conversation_key:cache_key.clone(),claude_session_id:runtime.clone(),runtime_session_id:Some(runtime.clone()),provider:transcript.record.provider.clone(),model:transcript.record.model.clone(),metadata:json!({})}).await
                    } else {Ok(())}
                },
                TurnEvent::Error {..}=>Ok(()),
                _=>Ok(())
            };
            let result=match result {
                Err(error)=>Err(error),
                Ok(()) if terminal=>transcript.persist(match &event {TurnEvent::Error {message,..}=>Some(message.as_str()),_=>None}).await,
                Ok(())=>Ok(())
            };
            if let Err(error)=result {
                tracing::error!(%error,"turn persistence failed");
                yield TurnEvent::Error {code:"storage_error".into(),message:"turn persistence failed".into(),retryable:false};return;
            }
            yield event;
            if terminal {return;}
        }
        yield TurnEvent::Error {code:"incomplete_stream".into(),message:"runtime stream ended without completion".into(),retryable:false};
    })
}
