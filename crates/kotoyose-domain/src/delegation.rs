use crate::{
    Alias, ApprovalMode, ClientPolicy, ConfigV2 as Config, Cost, Machine, ModelRef, Placement,
    Surface, TeamFrame,
    approval::{ApprovalPolicy, PresetId},
    models::{alias_model_ref, model_label},
    resolve::{
        driver_effort_choices, effective_preset, effort_choices, find_override, is_combo_name,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// サーバーが委譲用に確保する MCP 名。
pub const RESERVED_MCP: &str = "kotoyose";

/// 予約 MCP `kotoyose` が公開する道具の名前。承認を省いてよいのはこの名前だけ。
pub const DELEGATION_TOOLS: [&str; 5] = [
    "list_agents",
    "ask_agent",
    "start_agent",
    "agent_status",
    "cancel_agent",
];

/// チームの範囲内で実行する一時的な組み合わせ。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeRequest {
    /// モデル参照 (`<provider>/<model>`) または combo 名。
    pub model: String,
    pub effort: Option<String>,
    pub toolset: Option<String>,
    pub place: Option<String>,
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
        .map(|alias| delegate_names(config, &alias.delegates, parent, client))
        .unwrap_or_default()
}

/// 親の `delegates` から、実在し、親自身でなく、client の許可内の委譲先を名前順で返す。
/// 保存されていない親 (一時的な組み合わせ) も、呼び出し側が引いた `delegates` で同じ規則を使える。
pub fn delegate_names(
    config: &Config,
    delegates: &[String],
    parent: &str,
    client: Option<&ClientPolicy>,
) -> Vec<String> {
    delegates
        .iter()
        .filter(|name| name.as_str() != parent)
        .filter(|name| config.aliases.contains_key(*name))
        // 子のターンが通る認可と同じ判定 (`*` を含む) で絞る。
        .filter(|name| client.is_none_or(|client| crate::policy::client_grants_alias(client, name)))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// API キーが呼べる名前付き委譲先 (許可リストにある alias)。`*` は全件。名前順。
pub fn client_targets(config: &Config, client: &ClientPolicy) -> Vec<String> {
    let all = client.aliases.iter().any(|name| name == "*");
    config
        .aliases
        .keys()
        .filter(|name| all || client.aliases.contains(name))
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
    parent_place: &str,
) -> Result<PresetId, String> {
    let toolset = request.toolset.as_deref();
    let parent_place = parent_place.to_owned();
    for (field, name, members) in [
        (
            "model",
            Some(request.model.as_str()),
            frame.models.as_slice(),
        ),
        ("toolset", toolset, frame.toolsets.as_slice()),
        (
            "place",
            Some(request.place.as_deref().unwrap_or(&parent_place)),
            effective_places(frame, &parent_place),
        ),
    ] {
        if let Some(name) = name
            && !members
                .iter()
                .any(|member| same_member(field == "model", member, name))
        {
            let mut allowed = members
                .iter()
                .take(12)
                .map(String::as_str)
                .collect::<Vec<_>>();
            if members.len() > 12 {
                allowed.push("…");
            }
            return Err(format!(
                "{field} {name:?} is outside the team frame (allowed: {})",
                allowed.join(", ")
            ));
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
    if !ApprovalPolicy::preset(approval).within(ApprovalPolicy::preset(frame.max_approval)) {
        return Err(format!(
            "approval {:?} is above the team limit {:?}",
            approval.as_str(),
            frame.max_approval.as_str()
        ));
    }
    Ok(approval)
}

/// フレームの要素と指定が同じか。モデル参照は provider の別名を正規名にして比べ、combo 名はそのまま。
fn same_member(is_model: bool, member: &str, name: &str) -> bool {
    if member == name {
        return true;
    }
    if !is_model || is_combo_name(member) || is_combo_name(name) {
        return false;
    }
    matches!(
        (ModelRef::parse(member), ModelRef::parse(name)),
        (Ok(a), Ok(b)) if a.canonical() == b.canonical()
    )
}

/// 名前付き委譲先の公開メタデータ。combo を指す alias の実行先は選択時に決まる。
#[derive(Debug, Serialize)]
pub struct AgentCard {
    name: String,
    kind: AgentKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    tags: Vec<String>,
    /// モデル参照 (`<provider>/<model>`)。compose alias で combo を指す場合は combo 名。
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost: Option<Cost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<Placement>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval: Option<String>,
    /// 選べる effort。選べない対象は空。
    efforts: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum AgentKind {
    Alias,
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
            let alias = config.aliases.get(name)?;
            let model = alias_model_ref(config, alias);
            Some(AgentCard {
                name: name.clone(),
                kind: AgentKind::Alias,
                description: alias.description.clone(),
                tags,
                cost: model.as_deref().and_then(|model| model_cost(config, model)),
                efforts: card_efforts(config, alias, model.as_deref()),
                model,
                place: Some(alias.place.clone()),
                approval: Some(approval_label(alias)),
            })
        })
        .collect()
}

/// 上書き → 価格 → 同梱カタログの順のコスト。
fn model_cost(config: &Config, model_ref: &str) -> Option<Cost> {
    let model = ModelRef::parse(model_ref).ok()?;
    crate::models::model_cost(config, &model)
}

/// alias の effort の選択肢。モデルが分かればその段階、無ければ接続 driver の既定段階。
pub fn alias_effort_choices(config: &Config, alias: &Alias) -> Vec<String> {
    let model = alias_model_ref(config, alias);
    card_efforts(config, alias, model.as_deref())
}

fn card_efforts(config: &Config, alias: &Alias, model: Option<&str>) -> Vec<String> {
    match model {
        Some(model) if !is_combo_name(model) => {
            let efforts = effort_choices(config, model);
            if efforts.is_empty() {
                connection_efforts(config, alias)
            } else {
                efforts
            }
        }
        Some(_) => Vec::new(),
        None => connection_efforts(config, alias),
    }
}

fn connection_efforts(config: &Config, alias: &Alias) -> Vec<String> {
    config
        .connections
        .get(&alias.connection)
        .map(|connection| driver_effort_choices(connection.driver))
        .unwrap_or_default()
}

fn approval_label(alias: &Alias) -> String {
    if let Some(preset) = alias.approval_preset {
        return preset.as_str().into();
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
    models: Vec<TeamModel>,
    toolsets: Vec<TeamToolset>,
    places: Vec<TeamPlace>,
    max_approval: PresetId,
}

#[derive(Debug, Serialize)]
struct TeamModel {
    /// モデル参照。combo の場合は combo 名。
    model_ref: String,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost: Option<Cost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    efforts: Vec<String>,
}

#[derive(Debug, Serialize)]
struct TeamToolset {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct TeamPlace {
    pub name: String,
    pub on: Machine,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
    pub usable: bool,
    pub note: Option<String>,
}

/// コンポーネントの表示情報をフレームの定義順で返す。
pub fn team_card(config: &Config, frame: &TeamFrame, places: Vec<TeamPlace>) -> TeamCard {
    TeamCard {
        models: frame
            .models
            .iter()
            .filter_map(|name| team_model(config, name))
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
        places,
        max_approval: frame.max_approval,
    }
}

fn team_model(config: &Config, name: &str) -> Option<TeamModel> {
    if is_combo_name(name) {
        let pool = config.pools.get(name)?;
        return Some(TeamModel {
            model_ref: name.into(),
            label: name.into(),
            cost: None,
            description: pool.description.clone(),
            efforts: Vec::new(),
        });
    }
    let model = ModelRef::parse(name).ok()?;
    Some(TeamModel {
        model_ref: name.into(),
        label: model_label(config, &model),
        cost: model_cost(config, name),
        description: find_override(config, &model).and_then(|over| over.description.clone()),
        efforts: effort_choices(config, name),
    })
}

/// places 未指定時に親の place だけを返す。
pub fn effective_places<'a>(frame: &'a TeamFrame, parent: &'a String) -> &'a [String] {
    if frame.places.is_empty() {
        std::slice::from_ref(parent)
    } else {
        &frame.places
    }
}
