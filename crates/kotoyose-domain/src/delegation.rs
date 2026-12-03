use crate::{
    Alias, ApprovalMode, ClientPolicy, ConfigV2 as Config, Cost, Engine, Machine, Placement,
    Surface, TeamFrame,
    approval::{ApprovalPolicy, PresetId},
    resolve::{effective_preset, provider_key},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// サーバーが委譲用に確保する MCP 名。
pub const RESERVED_MCP: &str = "kotoyose";

/// チームの範囲内で実行する一時的な組み合わせ。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeRequest {
    pub engine: String,
    pub toolset: Option<String>,
    pub place: String,
    pub approval: Option<PresetId>,
}

/// 委譲先の指定方法。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Named(String),
    Compose(ComposeRequest),
}

/// 現在の設定で許可されている名前付き委譲先を重複なく名前順で返す。
pub fn named_targets(config: &Config, parent: &str, client: Option<&ClientPolicy>) -> Vec<String> {
    config
        .aliases
        .get(parent)
        .into_iter()
        .flat_map(|alias| &alias.delegates)
        .filter(|name| name.as_str() != parent)
        .filter(|name| config.aliases.contains_key(*name) || config.pools.contains_key(*name))
        .filter(|name| client.is_none_or(|client| client.aliases.contains(name)))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// チームの範囲と承認上限を検査し、実効プリセットを返す。
pub fn check_compose(
    config: &Config,
    frame: &TeamFrame,
    request: &ComposeRequest,
) -> Result<PresetId, String> {
    let toolset = request.toolset.as_deref();
    for (field, name, members) in [
        ("engine", Some(request.engine.as_str()), &frame.engines),
        ("toolset", toolset, &frame.toolsets),
        ("place", Some(request.place.as_str()), &frame.places),
    ] {
        if let Some(name) = name
            && !members.iter().any(|member| member == name)
        {
            return Err(format!("{field} {name:?} is outside the team frame"));
        }
    }

    let toolset_approval = toolset
        .map(|name| {
            config
                .toolsets
                .get(name)
                .map(|toolset| toolset.approval)
                .ok_or_else(|| format!("unknown toolset {name:?}"))
        })
        .transpose()?
        .flatten();
    let approval = effective_preset(request.approval, toolset_approval);
    if ApprovalPolicy::preset(approval).ceiling > ApprovalPolicy::preset(frame.max_approval).ceiling
    {
        return Err(format!(
            "approval {:?} is above the team limit {:?}",
            preset_name(approval),
            preset_name(frame.max_approval)
        ));
    }
    Ok(approval)
}

/// 名前付き委譲先の公開メタデータ。pool の実行先は選択時に決まる。
#[derive(Debug, Serialize)]
pub struct AgentCard {
    name: String,
    kind: AgentKind,
    description: Option<String>,
    tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine: Option<String>,
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost: Option<Cost>,
    place: Option<Placement>,
    approval: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum AgentKind {
    Alias,
    Pool,
}

/// 存在する名前のカードを入力順で返す。
pub fn agent_cards(
    config: &Config,
    names: &[String],
    tags: &BTreeMap<String, Vec<String>>,
) -> Vec<AgentCard> {
    names
        .iter()
        .filter_map(|name| {
            let tags = tags.get(name).cloned().unwrap_or_default();
            if let Some(alias) = config.aliases.get(name) {
                let engine = card_engine(config, alias);
                Some(AgentCard {
                    name: name.clone(),
                    kind: AgentKind::Alias,
                    description: alias.description.clone(),
                    tags,
                    engine: engine.map(|(name, _)| name.to_owned()),
                    model: Some(alias.model.clone()),
                    cost: engine.and_then(|(_, engine)| engine.cost),
                    place: Some(alias.place.clone()),
                    approval: Some(approval_label(alias)),
                })
            } else {
                config.pools.get(name).map(|pool| AgentCard {
                    name: name.clone(),
                    kind: AgentKind::Pool,
                    description: pool.description.clone(),
                    tags,
                    engine: None,
                    model: None,
                    cost: None,
                    place: None,
                    approval: None,
                })
            }
        })
        .collect()
}

fn card_engine<'a>(config: &'a Config, alias: &Alias) -> Option<(&'a str, &'a Engine)> {
    if let Some(compose) = &alias.compose {
        return config
            .engines
            .get_key_value(&compose.engine)
            .map(|(name, engine)| (name.as_str(), engine));
    }

    let provider = provider_key(config.connections.get(&alias.connection)?);
    let mut matches = config
        .engines
        .iter()
        .filter(|(_, engine)| engine.provider == provider && engine.model == alias.model);
    let (name, engine) = matches.next()?;
    matches.next().is_none().then_some((name.as_str(), engine))
}

fn preset_name(preset: PresetId) -> &'static str {
    match preset {
        PresetId::ReadOnly => "read-only",
        PresetId::EditAuto => "edit-auto",
        PresetId::EditAutoAsk => "edit-auto-ask",
        PresetId::AskAll => "ask-all",
        PresetId::Full => "full",
    }
}

fn approval_label(alias: &Alias) -> String {
    if let Some(preset) = alias.approval_preset {
        return preset_name(preset).into();
    }
    let surface = match alias.surface {
        Surface::Read => "read",
        Surface::Write => "write",
        Surface::Full => "full",
    };
    let approval = match alias.approval {
        ApprovalMode::Auto => "auto",
        ApprovalMode::Client => "client",
    };
    format!("legacy:{surface}/{approval}")
}

/// チームのコンポーネント一覧と承認上限。
#[derive(Debug, Serialize)]
pub struct TeamCard {
    engines: Vec<TeamEngine>,
    toolsets: Vec<TeamToolset>,
    places: Vec<TeamPlace>,
    max_approval: PresetId,
}

#[derive(Debug, Serialize)]
struct TeamEngine {
    name: String,
    model: String,
    cost: Option<Cost>,
    description: Option<String>,
}

#[derive(Debug, Serialize)]
struct TeamToolset {
    name: String,
    description: Option<String>,
}

#[derive(Debug, Serialize)]
struct TeamPlace {
    name: String,
    on: Machine,
}

/// コンポーネントの表示情報をフレームの定義順で返す。
pub fn team_card(config: &Config, frame: &TeamFrame) -> TeamCard {
    TeamCard {
        engines: frame
            .engines
            .iter()
            .filter_map(|name| {
                config.engines.get(name).map(|engine| TeamEngine {
                    name: name.clone(),
                    model: engine.model.clone(),
                    cost: engine.cost,
                    description: engine.description.clone(),
                })
            })
            .collect(),
        toolsets: frame
            .toolsets
            .iter()
            .filter_map(|name| {
                config.toolsets.get(name).map(|toolset| TeamToolset {
                    name: name.clone(),
                    description: toolset.description.clone(),
                })
            })
            .collect(),
        places: frame
            .places
            .iter()
            .filter_map(|name| {
                config.places.get(name).map(|place| TeamPlace {
                    name: name.clone(),
                    on: place.on.clone(),
                })
            })
            .collect(),
        max_approval: frame.max_approval,
    }
}
