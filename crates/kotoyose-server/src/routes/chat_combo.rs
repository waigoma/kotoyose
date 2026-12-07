//! combo (モデルの並び) を指す alias を、候補ごとの一時 alias へ展開する。
//! 展開した一時 alias は実行用に複製した設定にだけ入り、保存も client への公開もしない。
//! 候補は定義順で、場所で動かせないものは理由を残して飛ばす。
use crate::error::AppError;
use axum::http::StatusCode;
use kotoyose_domain::{
    Alias, Compose, ConfigV2, DomainError, ModelRef,
    delegation::ComposeRequest,
    resolve::{
        Combination, adhoc_alias_name, combination_alias, combo_members, cooldown_key,
        is_combo_name,
    },
};
use std::collections::BTreeMap;

/// 使用上限に当たった候補を外す既定の秒数。
const DEFAULT_COOLDOWN_SECONDS: u64 = 30;

/// 展開した候補 1 件の実行先。
#[derive(Debug, Clone)]
pub(crate) struct RunTarget {
    pub model_ref: String,
    /// combo をまたいで共有する cooldown の鍵 (`{connection}|{model_ref}`)。
    pub cooldown_key: String,
    /// この候補を一時的な組み合わせとして指す指定。委譲の親が自分の定義を引き直すのに使う。
    pub request: ComposeRequest,
}

/// 展開した combo の実行計画。
#[derive(Debug, Clone)]
pub(crate) struct ComboRun {
    pub combo: String,
    pub cooldown_seconds: u64,
    /// 一時 alias 名から実行先へ。
    pub targets: BTreeMap<String, RunTarget>,
    /// 定義順の一時 alias 名。
    pub names: Vec<String>,
    /// 動かせず飛ばした候補とその理由。
    pub skipped: Vec<String>,
}

/// alias が combo を指す未展開の compose かを返す。
pub(crate) fn combo_compose<'a>(config: &'a ConfigV2, alias_name: &str) -> Option<&'a Compose> {
    let alias = config.aliases.get(alias_name)?;
    alias
        .compose
        .as_ref()
        .filter(|compose| alias.connection.is_empty() && is_combo_name(&compose.model))
}

pub(crate) fn is_combo_alias(config: &ConfigV2, alias_name: &str) -> bool {
    combo_compose(config, alias_name).is_some()
}

/// combo を実行する未展開の alias を一時的に加え、その名前を返す。Console の選択と委譲の compose が使う。
pub(crate) fn insert_combo_alias(
    config: &mut ConfigV2,
    request: &ComposeRequest,
) -> Result<String, AppError> {
    let unprocessable = |detail: &str| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, detail);
    if !config.pools.contains_key(&request.model) {
        return Err(unprocessable("unknown combo reference"));
    }
    let place = request
        .place
        .as_deref()
        .ok_or_else(|| unprocessable("missing place reference"))?;
    if !config.places.contains_key(place) {
        return Err(unprocessable("unknown place reference"));
    }
    if let Some(toolset) = &request.toolset
        && !config.toolsets.contains_key(toolset)
    {
        return Err(unprocessable("unknown toolset reference"));
    }
    let name = adhoc_alias_name(&Combination {
        model: &request.model,
        effort: None,
        toolset: request.toolset.as_deref(),
        place,
        approval: request.approval,
        connection: None,
    });
    config.aliases.insert(
        name.clone(),
        Alias {
            compose: Some(Compose {
                model: request.model.clone(),
                effort: None,
                toolset: request.toolset.clone(),
                place: place.to_owned(),
                approval: request.approval,
            }),
            ..Alias::default()
        },
    );
    Ok(name)
}

/// alias が combo を指すなら候補ごとの一時 alias を設定へ加えて計画を返す。そうでなければ `None`。
/// 動かせる候補が 1 つも無いときは 503 で、飛ばした理由を並べる。
pub(crate) fn expand(
    config: &mut ConfigV2,
    alias_name: &str,
) -> Result<Option<ComboRun>, AppError> {
    let Some(compose) = combo_compose(config, alias_name).cloned() else {
        return Ok(None);
    };
    let carried = config.aliases[alias_name].clone();
    let mut run = ComboRun {
        cooldown_seconds: config
            .pools
            .get(&compose.model)
            .and_then(|pool| pool.cooldown_seconds)
            .unwrap_or(DEFAULT_COOLDOWN_SECONDS),
        combo: compose.model.clone(),
        targets: BTreeMap::new(),
        names: Vec::new(),
        skipped: Vec::new(),
    };
    for member in combo_members(config, &compose.model, &compose.place) {
        let connection = match member.runnable {
            Ok(connection) => connection,
            Err(error) => {
                run.skipped
                    .push(format!("{}: {}", member.model_ref, reason(&error)));
                continue;
            }
        };
        let combination = Combination {
            model: &member.model_ref,
            effort: member.effort.as_deref(),
            toolset: compose.toolset.as_deref(),
            place: &compose.place,
            approval: compose.approval,
            connection: None,
        };
        let name = adhoc_alias_name(&combination);
        if run.targets.contains_key(&name) {
            continue;
        }
        let mut candidate = match combination_alias(config, &combination) {
            Ok(candidate) => candidate,
            Err(error) => {
                run.skipped
                    .push(format!("{}: {}", member.model_ref, reason(&error)));
                continue;
            }
        };
        candidate.description = carried.description.clone();
        candidate.timeout_seconds = carried.timeout_seconds;
        candidate.fixed_conversation_key = carried.fixed_conversation_key.clone();
        config.aliases.insert(name.clone(), candidate);
        run.targets.insert(
            name.clone(),
            RunTarget {
                // provider の別名 (`anthropic/x` と `claude/x`) は同じ鍵にする。
                cooldown_key: cooldown_key(&canonical_ref(&member.model_ref), &connection),
                request: ComposeRequest {
                    model: member.model_ref.clone(),
                    effort: member.effort.clone(),
                    toolset: compose.toolset.clone(),
                    place: Some(compose.place.clone()),
                    approval: compose.approval,
                },
                model_ref: member.model_ref,
            },
        );
        run.names.push(name);
    }
    if run.names.is_empty() {
        return Err(no_members(&run.skipped));
    }
    Ok(Some(run))
}

fn canonical_ref(model_ref: &str) -> String {
    ModelRef::parse(model_ref)
        .map(|parsed| parsed.canonical().to_string())
        .unwrap_or_else(|_| model_ref.to_owned())
}

/// client 向けの 503。候補のモデルや接続の手掛かりは返さない。
pub(crate) fn generic_no_members() -> AppError {
    no_members(&[])
}

/// 候補が尽きたときの 503。理由があれば添える。
pub(crate) fn no_members(reasons: &[String]) -> AppError {
    let detail = if reasons.is_empty() {
        "no available combo members".to_owned()
    } else {
        format!("no available combo members: {}", reasons.join("; "))
    };
    AppError::new(StatusCode::SERVICE_UNAVAILABLE, detail)
}

fn reason(error: &DomainError) -> String {
    match error {
        DomainError::Validation(message) => message.clone(),
        other => other.to_string(),
    }
}
