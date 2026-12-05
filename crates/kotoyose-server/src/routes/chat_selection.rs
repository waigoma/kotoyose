//! Console の組み合わせ (model / toolset / place) を一時 alias に展開し、承認の上書きを反映する。
//! 管理 API の turn だけが対象。一時 alias は実行時の設定にだけ入り、保存も client への公開もしない。
//! `model` が combo 名のときは、候補を展開する前の未展開 alias を加える (展開は `chat_combo::expand`)。
use super::chat_combo::insert_combo_alias;
use crate::error::AppError;
use axum::http::StatusCode;
use kotoyose_domain::{
    ConfigV2, DomainError,
    delegation::ComposeRequest,
    resolve::{
        Combination, adhoc_alias_name, combination_alias, is_combo_name, model_offers_effort,
    },
};
use kotoyose_protocol::{ChatCompletionRequest, TurnSelection};

/// このターンを保存するときの組み合わせの形。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Composition {
    /// 保存済みの alias をそのまま使う (combo を指す alias を含む)。
    Named,
    /// Console の組み合わせから展開した一時 alias を使う。
    Adhoc {
        /// モデル参照 (`<provider>/<model>`) または combo 名。
        model: String,
        toolset: Option<String>,
        place: String,
        /// 選択された接続。省略時は既定の優先順で決まる。
        connection: Option<String>,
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
    let (model, composition) = resolve(
        config,
        &body.model,
        body.reasoning_effort.as_deref(),
        &selection,
    )?;
    body.model = model;
    Ok(composition)
}

/// 選択を実行設定へ反映し、実際に動かす alias 名 (一時 alias 名を含む) を返す。
/// 引き継ぎ (fork) の転送先判定も同じ解決を使うため、リクエスト本体から切り離している。
pub(super) fn resolve(
    config: &mut ConfigV2,
    model: &str,
    reasoning_effort: Option<&str>,
    selection: &TurnSelection,
) -> Result<(String, Composition), AppError> {
    match selection.model.as_deref() {
        Some(requested) => compose(config, reasoning_effort, selection, requested),
        None => {
            if selection.toolset.is_some()
                || selection.place.is_some()
                || selection.effort.is_some()
            {
                return Err(unprocessable("selection.model is required"));
            }
            // 承認の上書きは、名前付き alias の承認プリセットを置き換える。
            // combo を指す alias は候補の展開時にこの承認で一時 alias を作る。
            if let Some(approval) = selection.approval {
                let alias = config
                    .aliases
                    .get_mut(model)
                    .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "model not found"))?;
                match alias.compose.as_mut() {
                    Some(compose)
                        if alias.connection.is_empty() && is_combo_name(&compose.model) =>
                    {
                        compose.approval = Some(approval);
                    }
                    _ => alias.approval_preset = Some(approval),
                }
            }
            Ok((model.to_owned(), Composition::Named))
        }
    }
}

fn compose(
    config: &mut ConfigV2,
    reasoning_effort: Option<&str>,
    selection: &TurnSelection,
    model: &str,
) -> Result<(String, Composition), AppError> {
    let place = selection
        .place
        .as_deref()
        .ok_or_else(|| unprocessable("selection.place is required"))?;
    let composition = Composition::Adhoc {
        model: model.into(),
        toolset: selection.toolset.clone(),
        place: place.into(),
        connection: selection.connection.clone(),
    };
    if is_combo_name(model) {
        // combo の候補は effort を自分で持つので、選択の effort は受け付けない。
        if selection.effort.is_some() {
            return Err(unprocessable("a combo takes no effort; set it per member"));
        }
        if selection.connection.is_some() {
            return Err(unprocessable(
                "a combo takes no connection; each member picks its own",
            ));
        }
        let name = insert_combo_alias(
            config,
            &ComposeRequest {
                model: model.into(),
                effort: None,
                toolset: selection.toolset.clone(),
                place: Some(place.into()),
                approval: selection.approval,
            },
        )?;
        return Ok((name, composition));
    }
    let effort = selection.effort.as_deref().or(reasoning_effort);
    if let Some(effort) = effort
        && !model_offers_effort(config, model, effort)
    {
        return Err(unprocessable(format!(
            "effort '{effort}' is not offered by model '{model}'"
        )));
    }
    let combination = Combination {
        model,
        effort,
        toolset: selection.toolset.as_deref(),
        place,
        approval: selection.approval,
        connection: selection.connection.as_deref(),
    };
    let alias = combination_alias(config, &combination).map_err(|error| match error {
        // 選んだ接続が使えない場合は、他の入力の誤りと同じく 422 にする。
        DomainError::Validation(message) if selection.connection.is_some() => {
            unprocessable(message)
        }
        other => other.into(),
    })?;
    let name = adhoc_alias_name(&combination);
    config.aliases.insert(name.clone(), alias);
    Ok((name, composition))
}

fn unprocessable(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::UNPROCESSABLE_ENTITY, message)
}
