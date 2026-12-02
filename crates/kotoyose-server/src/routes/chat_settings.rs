use crate::{error::AppError, state::AppState};
use kotoyose_storage::InteractionRecord;

const REASONING_EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

pub(super) fn invalid_effort(effort: Option<&str>) -> bool {
    effort.is_some_and(|effort| !REASONING_EFFORTS.contains(&effort))
}

pub(super) async fn save_console_settings(
    state: &AppState,
    policy: Option<&kotoyose_domain::ClientPolicy>,
    record: &InteractionRecord,
    body: &kotoyose_protocol::ChatCompletionRequest,
) -> Result<(), AppError> {
    if policy.is_none()
        && let Some(key) = &record.conversation_key
    {
        state
            .sessions
            .set_session_settings(
                key,
                &kotoyose_storage::SessionSettings {
                    cwd: body.cwd.clone(),
                    reasoning_effort: body.reasoning_effort.clone(),
                },
            )
            .await?;
    }
    Ok(())
}
