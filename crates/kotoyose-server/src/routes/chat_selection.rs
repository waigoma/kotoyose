//! Console の組み合わせ (engine / toolset / place) を一時 alias に展開し、承認の上書きを反映する。
//! 管理 API の turn だけが対象。一時 alias は実行時の設定にだけ入り、保存も client への公開もしない。
use super::chat_candidates::candidates;
use crate::error::AppError;
use axum::http::StatusCode;
use kotoyose_domain::{
    ConfigV2,
    resolve::{Combination, adhoc_alias_name, combination_alias, engine_offers_effort},
};
use kotoyose_protocol::{ChatCompletionRequest, TurnSelection};

/// このターンを保存するときの組み合わせの形。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Composition {
    /// 保存済みの alias または pool をそのまま使う。
    Named,
    /// Console の組み合わせから展開した一時 alias を使う。
    Adhoc {
        engine: String,
        toolset: Option<String>,
        place: String,
    },
}

/// 管理 API の選択を実行設定へ反映する。`body.model` は一時 alias 名に置き換わる。
pub(super) fn apply(
    config: &mut ConfigV2,
    body: &mut ChatCompletionRequest,
) -> Result<Composition, AppError> {
    let Some(selection) = body.selection.clone() else {
        return Ok(Composition::Named);
    };
    match selection.engine.clone() {
        Some(engine) => compose(config, body, &selection, &engine),
        None => {
            if selection.toolset.is_some() || selection.place.is_some() {
                return Err(unprocessable("selection.engine is required"));
            }
            // 承認の上書きは、名前付き alias (pool の候補を含む) の承認プリセットを置き換える。
            if let Some(approval) = selection.approval {
                for name in candidates(config, &body.model)? {
                    if let Some(alias) = config.aliases.get_mut(&name) {
                        alias.approval_preset = Some(approval);
                    }
                }
            }
            Ok(Composition::Named)
        }
    }
}

fn compose(
    config: &mut ConfigV2,
    body: &mut ChatCompletionRequest,
    selection: &TurnSelection,
    engine: &str,
) -> Result<Composition, AppError> {
    let place = selection
        .place
        .as_deref()
        .ok_or_else(|| unprocessable("selection.place is required"))?;
    let combination = Combination {
        engine,
        toolset: selection.toolset.as_deref(),
        place,
        approval: selection.approval,
    };
    let alias = combination_alias(config, &combination)?;
    if let Some(effort) = body.reasoning_effort.as_deref()
        && !engine_offers_effort(config, engine, effort)
    {
        return Err(unprocessable(format!(
            "reasoning_effort is not offered by engine '{engine}'"
        )));
    }
    let name = adhoc_alias_name(&combination);
    config.aliases.insert(name.clone(), alias);
    body.model = name;
    Ok(Composition::Adhoc {
        engine: engine.into(),
        toolset: selection.toolset.clone(),
        place: place.into(),
    })
}

fn unprocessable(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::UNPROCESSABLE_ENTITY, message)
}
