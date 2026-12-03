use super::chat_candidates::Selection;
use crate::{error::AppError, state::AppState};
use kotoyose_domain::ConfigV2;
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

/// 送られた項目だけを保存対象にする。compose alias で実行したターンは、その名前付き Place を記録する。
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

/// compose alias の名前付き Place を記録する。pool は実行候補が後で確定し、
/// 従来の alias は名前付き Place を持たないため記録しない。
fn alias_place(config: &ConfigV2, model: &str) -> Option<String> {
    if Selection::for_model(config, model) != Selection::Alias {
        return None;
    }
    let compose = config.aliases.get(model)?.compose.as_ref()?;
    Some(compose.place.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    const YAML: &str = "
version: 2
connections:
  cli: {driver: claude, on: local, auth: {kind: subscription}}
engines:
  opus: {provider: claude, model: original}
places:
  host: {on: host}
aliases:
  dev: {compose: {engine: opus, place: host}}
  fast: {connection: cli, model: original}
";

    #[test]
    fn records_the_compose_place_and_nothing_for_legacy_aliases() {
        let config = ConfigV2::from_yaml_str(YAML).expect("config");
        assert_eq!(alias_place(&config, "dev").as_deref(), Some("host"));
        assert_eq!(alias_place(&config, "fast"), None);
    }
}
