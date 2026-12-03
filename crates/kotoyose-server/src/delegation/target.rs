//! 委譲先の解決。設定とツール入力から、実行する名前・組み合わせ・作業フォルダの排他の対象を決める。
//! 設定だけを読む同期の処理で、入出力は持たない。
use super::{AgentCall, ToolError, grants::Caller};
use crate::routes::chat_candidates::candidates;
use kotoyose_domain::{
    Alias, ConfigV2 as Config, Place, Placement, Surface, TeamFrame,
    approval::alias_ceiling,
    delegation::{
        ComposeRequest, Target, alias_effort_choices, check_compose, client_targets, delegate_names,
    },
    resolve::{Combination, combination_alias, effort_choices},
};
use kotoyose_protocol::TurnSelection;

pub(super) const NOT_A_DELEGATE: &str = "Not a delegate of this agent";
const UNKNOWN_AGENT: &str = "Unknown agent";

/// 解決済みの委譲先。
pub(super) struct Resolved {
    /// `body.model` に入れる名前。組み合わせのときは選択が置き換える。
    pub model: String,
    pub selection: Option<TurnSelection>,
    pub compose: Option<ComposeRequest>,
    /// 進捗イベントに載せる名前。
    pub label: String,
    /// `cwd` を検査する Place。名前付きで Place を持たない対象には無い。
    pub place: Option<Place>,
    /// 実行しうる alias ごとの書き込み範囲。pool は候補の数だけ並ぶ。
    pub workspaces: Vec<Workspace>,
    /// 選べる effort。選べない対象 (pool を含む) は空。
    pub efforts: Vec<String>,
}

/// 実行しうる alias の作業場所と権限上限。
pub(super) struct Workspace {
    pub placement: Placement,
    pub ceiling: Surface,
    pub cwd: Option<String>,
}

impl Workspace {
    fn of(alias: &Alias) -> Self {
        Self {
            placement: alias.place.clone(),
            ceiling: alias_ceiling(alias),
            cwd: alias.cwd.clone(),
        }
    }

    /// 書き込める子だけが作業フォルダを排他する。
    pub(super) fn writes(&self) -> bool {
        self.ceiling >= Surface::Write
    }
}

/// 親の alias 定義。保存された alias を優先し、無ければ一時的な組み合わせから組み立てる。
fn parent_alias(config: &Config, caller: &Caller) -> Option<Alias> {
    let Caller::Grant(grant) = caller else {
        return None;
    };
    if let Some(alias) = config.aliases.get(&grant.parent_alias) {
        return Some(alias.clone());
    }
    let compose = grant.parent_compose.as_ref()?;
    combination_alias(
        config,
        &Combination {
            engine: &compose.engine,
            toolset: compose.toolset.as_deref(),
            place: &compose.place,
            approval: compose.approval,
        },
    )
    .ok()
}

/// 呼び出し主体が名前で呼べる委譲先。現在の設定から毎回求める。
pub(super) fn named_names(config: &Config, caller: &Caller) -> Vec<String> {
    match caller {
        Caller::Grant(grant) => parent_alias(config, caller)
            .map(|parent| {
                delegate_names(
                    config,
                    &parent.delegates,
                    &grant.parent_alias,
                    grant.policy.as_ref(),
                )
            })
            .unwrap_or_default(),
        Caller::ApiKey { policy, .. } => client_targets(config, policy),
    }
}

/// 親の team frame。API キーは持たない。
pub(super) fn team_of(config: &Config, caller: &Caller) -> Option<TeamFrame> {
    parent_alias(config, caller).and_then(|parent| parent.team)
}

pub(super) fn resolve(
    config: &Config,
    caller: &Caller,
    call: &AgentCall,
) -> Result<Resolved, ToolError> {
    let resolved = match &call.target {
        Target::Named(name) => named(config, caller, name)?,
        Target::Compose(request) => compose(config, caller, request)?,
    };
    check_effort(&resolved.label, &resolved.efforts, call.effort.as_deref())?;
    Ok(resolved)
}

/// effort が対象で選べるかを確かめる。選べない値は選択肢を添えた文で断る。
pub(super) fn check_effort(
    target: &str,
    choices: &[String],
    effort: Option<&str>,
) -> Result<(), ToolError> {
    let Some(effort) = effort else { return Ok(()) };
    if choices.is_empty() {
        return Err(ToolError(format!("{target} takes no effort")));
    }
    if choices.iter().any(|choice| choice == effort) {
        return Ok(());
    }
    Err(ToolError(format!(
        "effort {effort:?} is not offered by {target}; choose one of: {}",
        choices.join(", ")
    )))
}

fn named(config: &Config, caller: &Caller, name: &str) -> Result<Resolved, ToolError> {
    let allowed = named_names(config, caller);
    if !allowed.iter().any(|allowed| allowed == name) {
        return Err(ToolError(match caller {
            Caller::Grant(_) => NOT_A_DELEGATE.into(),
            Caller::ApiKey { .. } => UNKNOWN_AGENT.into(),
        }));
    }
    let (workspaces, place, efforts) = if config.pools.contains_key(name) {
        let names = candidates(config, name).map_err(|error| ToolError(error.detail))?;
        let workspaces = names
            .iter()
            .filter_map(|candidate| config.aliases.get(candidate))
            .map(Workspace::of)
            .collect();
        (workspaces, None, Vec::new())
    } else {
        let alias = &config.aliases[name];
        let place = alias
            .compose
            .as_ref()
            .and_then(|compose| config.places.get(&compose.place))
            .cloned();
        (
            vec![Workspace::of(alias)],
            place,
            alias_effort_choices(config, alias),
        )
    };
    Ok(Resolved {
        model: name.into(),
        selection: None,
        compose: None,
        label: name.into(),
        place,
        workspaces,
        efforts,
    })
}

fn compose(
    config: &Config,
    caller: &Caller,
    request: &ComposeRequest,
) -> Result<Resolved, ToolError> {
    let Caller::Grant(grant) = caller else {
        return Err(ToolError("API keys can call named agents only".into()));
    };
    if grant.policy.is_some() {
        return Err(ToolError(
            "Compose is available only to agents run by an administrator".into(),
        ));
    }
    let frame =
        team_of(config, caller).ok_or_else(|| ToolError("This agent has no team frame".into()))?;
    let approval = check_compose(config, &frame, request).map_err(ToolError)?;
    let effective = ComposeRequest {
        approval: Some(approval),
        ..request.clone()
    };
    let alias = combination_alias(
        config,
        &Combination {
            engine: &effective.engine,
            toolset: effective.toolset.as_deref(),
            place: &effective.place,
            approval: effective.approval,
        },
    )
    .map_err(|error| ToolError(error.to_string()))?;
    Ok(Resolved {
        model: effective.engine.clone(),
        selection: Some(TurnSelection::from(effective.clone())),
        label: effective.engine.clone(),
        place: config.places.get(&effective.place).cloned(),
        workspaces: vec![Workspace::of(&alias)],
        efforts: effort_choices(config, &effective.engine),
        compose: Some(effective),
    })
}
