use super::{chat_candidates::Selection, chat_selection::Composition};
use crate::{error::AppError, state::AppState};
use kotoyose_domain::{ConfigV2, approval::PresetId};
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
    composition: &Composition,
) -> Result<(), AppError> {
    if policy.is_none()
        && let Some(key) = &record.conversation_key
    {
        state
            .sessions
            .patch_session_settings(key, &console_patch(config, body, composition))
            .await?;
    }
    Ok(())
}

/// 送られた項目だけを保存対象にする。組み合わせの形で、alias と engine・toolset・place を入れ替える。
fn console_patch(
    config: &ConfigV2,
    body: &kotoyose_protocol::ChatCompletionRequest,
    composition: &Composition,
) -> SessionSettingsPatch {
    let selection = body.selection.clone().unwrap_or_default();
    let mut patch = SessionSettingsPatch {
        cwd: body.cwd.clone().map(Some),
        reasoning_effort: body.reasoning_effort.clone().map(Some),
        project: selection.project.map(Some),
        approval: selection.approval.map(|preset| Some(preset_name(preset))),
        ..Default::default()
    };
    match composition {
        Composition::Named => {
            // alias モードでは engine・toolset を使わない。pool は実行候補が後で決まるので alias も残さない。
            patch.alias = Some(
                (Selection::for_model(config, &body.model) == Selection::Alias)
                    .then(|| body.model.clone()),
            );
            patch.engine = Some(None);
            patch.toolset = Some(None);
            // 名前付き Place を持たない alias や pool では、前の Place を残さず消す。
            patch.place = Some(alias_place(config, &body.model));
        }
        Composition::Adhoc {
            engine,
            toolset,
            place,
        } => {
            patch.alias = Some(None);
            patch.engine = Some(Some(engine.clone()));
            patch.toolset = Some(toolset.clone());
            patch.place = Some(Some(place.clone()));
        }
    }
    patch
}

/// 承認プリセットの保存名。設定と同じ表記 (kebab-case) を使う。
pub(super) fn preset_name(preset: PresetId) -> String {
    serde_json::to_value(preset)
        .expect("preset serializes")
        .as_str()
        .expect("preset serializes as a string")
        .to_owned()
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
