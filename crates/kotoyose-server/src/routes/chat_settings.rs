use super::chat_candidates::Selection;
use crate::{error::AppError, state::AppState};
use kotoyose_domain::{ConfigV2, Placement};
use kotoyose_storage::{InteractionRecord, SessionSettingsPatch};

const REASONING_EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

pub(super) fn invalid_effort(effort: Option<&str>) -> bool {
    effort.is_some_and(|effort| !REASONING_EFFORTS.contains(&effort))
}

pub(super) async fn save_console_settings(
    state: &AppState,
    policy: Option<&kotoyose_domain::ClientPolicy>,
    config: &ConfigV2,
    record: &InteractionRecord,
    body: &kotoyose_protocol::ChatCompletionRequest,
) -> Result<(), AppError> {
    if policy.is_none()
        && let Some(key) = &record.conversation_key
    {
        state
            .sessions
            .patch_session_settings(key, &console_patch(config, body))
            .await?;
    }
    Ok(())
}

/// 送られた項目だけを保存対象にする。alias で実行したターンは、その alias の実行場所を記録する。
fn console_patch(
    config: &ConfigV2,
    body: &kotoyose_protocol::ChatCompletionRequest,
) -> SessionSettingsPatch {
    SessionSettingsPatch {
        cwd: body.cwd.clone().map(Some),
        reasoning_effort: body.reasoning_effort.clone().map(Some),
        place: alias_place(config, &body.model).map(Some),
        ..Default::default()
    }
}

/// pool は実行候補が後で確定するため記録しない。
fn alias_place(config: &ConfigV2, model: &str) -> Option<String> {
    if Selection::for_model(config, model) != Selection::Alias {
        return None;
    }
    let alias = config.aliases.get(model)?;
    Some(place_name(&alias.place))
}

/// 設定ファイルと同じ表記にする (local / isolated / child:<name>)。
fn place_name(place: &Placement) -> String {
    match place {
        Placement::Local => "local".into(),
        Placement::Isolated => "isolated".into(),
        Placement::Child(name) => format!("child:{name}"),
    }
}
