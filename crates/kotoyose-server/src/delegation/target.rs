//! 委譲先の解決。設定とツール入力から、実行する名前・組み合わせ・作業フォルダの排他の対象を決める。
//! 設定だけを読む同期の処理で、入出力は持たない。
use super::{AgentCall, ToolError, grants::Caller};
use crate::routes::chat_combo::{combo_compose, expand, generic_no_members, insert_combo_alias};
use kotoyose_domain::{
    Alias, BackgroundSettings, ConfigV2 as Config, Place, Placement, Surface, TeamFrame,
    approval::alias_ceiling,
    delegation::{
        ComposeRequest, Target, alias_effort_choices, check_compose, client_targets, delegate_names,
    },
    resolve::{Combination, combination_alias, effort_choices, is_combo_name},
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
    /// 実行しうる alias ごとの書き込み範囲。combo は動かせる候補の数だけ並ぶ。
    pub workspaces: Vec<Workspace>,
    /// 選べる effort。選べない対象 (combo を含む) は空。
    pub efforts: Vec<String>,
}

/// 実行しうる alias の作業場所と権限上限。
pub(super) struct Workspace {
    pub placement: Placement,
    pub ceiling: Surface,
    pub cwd: Option<String>,
    pub connection_allows_workspace: bool,
}

impl Workspace {
    fn of(config: &Config, alias: &Alias) -> Result<Self, ToolError> {
        let connection = config
            .connections
            .get(&alias.connection)
            .ok_or_else(|| ToolError(format!("Unknown connection {:?}", alias.connection)))?;
        Ok(Self {
            placement: alias.place.clone(),
            ceiling: alias_ceiling(alias),
            cwd: alias.cwd.clone(),
            connection_allows_workspace: matches!(alias.place, Placement::Child(_))
                || connection.data_policy.allows_capabilities(),
        })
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
            model: &compose.model,
            effort: compose.effort.as_deref(),
            toolset: compose.toolset.as_deref(),
            place: compose.place.as_deref()?,
            approval: compose.approval,
            connection: None,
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

/// 親の alias に設定された非同期実行の既定値。API キーは既定の設定を使う。
pub(super) fn background_of(config: &Config, caller: &Caller) -> BackgroundSettings {
    let Caller::Grant(grant) = caller else {
        return BackgroundSettings::default();
    };
    super::wake::parent_background(
        config,
        &super::TurnSettings {
            model: grant.parent_alias.clone(),
            selection: grant
                .parent_compose
                .as_ref()
                .map(|compose| serde_json::json!(compose)),
            reasoning_effort: None,
            cwd: None,
            approvals: grant.approvals,
        },
    )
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
    let alias = &config.aliases[name];
    let (workspaces, place, efforts) = match combo_compose(config, name) {
        Some(compose) => {
            // 候補ごとの一時 alias に展開して、実行しうる書き込み範囲を求める。
            let mut scratch = config.clone();
            let run = expand(&mut scratch, name)
                .map_err(|error| match caller {
                    // API キーの呼び出し側には、候補の理由を見せない。
                    Caller::ApiKey { .. } => ToolError(generic_no_members().detail),
                    Caller::Grant(_) => ToolError(error.detail),
                })?
                .ok_or_else(|| ToolError(UNKNOWN_AGENT.into()))?;
            let workspaces = run
                .names
                .iter()
                .map(|candidate| Workspace::of(&scratch, &scratch.aliases[candidate]))
                .collect::<Result<Vec<_>, _>>()?;
            (
                workspaces,
                config.places.get(&compose.place).cloned(),
                Vec::new(),
            )
        }
        None => {
            let place = alias
                .compose
                .as_ref()
                .and_then(|compose| config.places.get(&compose.place))
                .cloned();
            (
                vec![Workspace::of(config, alias)?],
                place,
                alias_effort_choices(config, alias),
            )
        }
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
    // combo の候補は effort を自分で持つので、compose の effort は受け付けない。
    if is_combo_name(&request.model) && request.effort.is_some() {
        return Err(ToolError(
            "a combo takes no effort; set it per member".into(),
        ));
    }
    let frame =
        team_of(config, caller).ok_or_else(|| ToolError("This agent has no team frame".into()))?;
    let parent_place = parent_place(config, caller)
        .ok_or_else(|| ToolError("This agent has no parent place".into()))?;
    let approval = check_compose(config, &frame, request, &parent_place).map_err(ToolError)?;
    let place = request.place.as_deref().unwrap_or(&parent_place);
    let effective = ComposeRequest {
        approval: Some(approval),
        place: Some(place.to_owned()),
        ..request.clone()
    };
    let mut scratch = config.clone();
    add_parent_place(&mut scratch, &grant.parent_alias, Some(place));
    let (workspaces, efforts) = if is_combo_name(&effective.model) {
        let name = insert_combo_alias(&mut scratch, &effective)
            .map_err(|error| ToolError(error.detail))?;
        let run = expand(&mut scratch, &name)
            .map_err(|error| ToolError(error.detail))?
            .ok_or_else(|| ToolError("The combo could not be expanded".into()))?;
        let workspaces = run
            .names
            .iter()
            .map(|candidate| Workspace::of(&scratch, &scratch.aliases[candidate]))
            .collect::<Result<Vec<_>, _>>()?;
        (workspaces, Vec::new())
    } else {
        let alias = combination_alias(
            &scratch,
            &Combination {
                model: &effective.model,
                effort: effective.effort.as_deref(),
                toolset: effective.toolset.as_deref(),
                place,
                approval: effective.approval,
                connection: None,
            },
        )
        .map_err(|error| ToolError(error.to_string()))?;
        (
            vec![Workspace::of(&scratch, &alias)?],
            effort_choices(config, &effective.model),
        )
    };
    Ok(Resolved {
        model: effective.model.clone(),
        selection: Some(TurnSelection::from(effective.clone())),
        label: effective.model.clone(),
        place: scratch.places.get(place).cloned(),
        workspaces,
        efforts,
        compose: Some(effective),
    })
}

/// 保存された組み合わせか、一時的な親の place を返す。
pub(super) fn parent_place(config: &Config, caller: &Caller) -> Option<String> {
    let Caller::Grant(grant) = caller else {
        return None;
    };
    if let Some(place) = grant.parent_compose.as_ref().and_then(|c| c.place.clone()) {
        return Some(place);
    }
    let alias = config.aliases.get(&grant.parent_alias)?;
    if let Some(compose) = &alias.compose {
        return Some(compose.place.clone());
    }
    Some(alias.place.name().into_owned())
}

/// flat alias の場所は実行先と cwd を直接持つ。
pub(super) fn place_of(config: &Config, caller: &Caller, name: &str) -> Option<Place> {
    let alias = parent_alias(config, caller);
    if let Some(alias) = alias
        && alias.compose.is_none()
        && parent_place(config, caller).as_deref() == Some(name)
        && needs_flat_place(config, &alias, name)
    {
        return Some(flat_place(&alias));
    }
    config.places.get(name).cloned()
}

pub(crate) fn flat_place(alias: &Alias) -> Place {
    use kotoyose_domain::{Isolation, Machine};
    let (on, isolation) = match &alias.place {
        Placement::Local => (Machine::Host, Isolation::Local),
        Placement::Isolated => (Machine::Host, Isolation::Isolated),
        Placement::Child(name) => (Machine::Child(name.clone()), Isolation::Local),
    };
    Place {
        on,
        isolation,
        cwd: alias.cwd.clone(),
        roots: alias.cwd_allowed_roots.clone(),
        description: None,
    }
}

/// 一時設定に flat 親と同じ場所を加える。通常のチャット入力には適用しない。
pub(crate) fn add_parent_place(config: &mut Config, parent: &str, requested: Option<&str>) {
    let Some(alias) = config
        .aliases
        .get(parent)
        .filter(|alias| alias.compose.is_none())
    else {
        return;
    };
    let name = alias.place.name();
    if requested == Some(&name) && needs_flat_place(config, alias, &name) {
        config.places.insert(name.into_owned(), flat_place(alias));
    }
}

fn needs_flat_place(config: &Config, alias: &Alias, name: &str) -> bool {
    alias
        .team
        .as_ref()
        .is_some_and(|frame| frame.places.is_empty())
        || !config.places.contains_key(name)
}
