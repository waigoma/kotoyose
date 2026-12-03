use std::collections::BTreeMap;

use serde::Serialize;

use crate::{
    Compose, ConfigV2, Isolation, Machine, ModelOverride, Place, Placement, Toolset,
    resolve::provider_key,
};

/// フラット alias から抽出したコンポーネントと、その参照案。
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    /// 接続の指定が要るモデルだけの上書き。`models:` にそのまま貼れる。
    pub models: BTreeMap<String, ModelOverride>,
    pub toolsets: BTreeMap<String, Toolset>,
    pub places: BTreeMap<String, Place>,
    /// 元の alias 名ごとのコンポーネント参照。
    pub compose: BTreeMap<String, Compose>,
    /// 移行案に入れなかった alias とその理由。空なら出力しない。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// 接続参照が検証済みの設定から、alias 名順に移行案を作る。
/// 既存の compose alias は対象外。設定の変更や I/O は行わない。
pub fn suggest_components(config: &ConfigV2) -> Suggestion {
    let mut suggestion = Suggestion::default();
    for (name, alias) in &config.aliases {
        if alias.compose.is_some() {
            continue;
        }
        let connection = &config.connections[&alias.connection];
        let model = format!("{}/{}", provider_key(connection), alias.model);

        let (base, on, isolation) = match &alias.place {
            Placement::Local => ("host".into(), Machine::Host, Isolation::Local),
            Placement::Isolated => ("host-isolated".into(), Machine::Host, Isolation::Isolated),
            Placement::Child(child) => (
                format!("child-{child}"),
                Machine::Child(child.clone()),
                Isolation::Local,
            ),
        };
        let places_before = suggestion.places.clone();
        let place = insert_distinct(
            &mut suggestion.places,
            base,
            Place {
                on,
                isolation,
                cwd: alias.cwd.clone(),
                roots: alias.cwd_allowed_roots.clone(),
                description: None,
            },
        );

        // 同じ provider の接続がこの機械に複数あると参照だけでは決まらないため、alias の接続を固定する。
        let candidates = config
            .connections
            .values()
            .filter(|other| {
                provider_key(other) == provider_key(connection)
                    && suggestion.places[&place].matches_connection(&other.on)
            })
            .count();
        if candidates > 1 {
            let pinned = suggestion
                .models
                .get(&model)
                .map(|over| &over.connections)
                .filter(|pinned| !pinned.is_empty());
            // 同じモデル参照を別の接続に固定する alias は、黙って先の接続へ移さずフラットのまま残す。
            if pinned.is_some_and(|pinned| !pinned.contains(&alias.connection)) {
                suggestion.places = places_before;
                suggestion.warnings.push(format!(
                    "alias '{name}' stays flat: model '{model}' is already pinned to another connection, and '{}' would need a different one",
                    alias.connection
                ));
                continue;
            }
            let over = suggestion.models.entry(model.clone()).or_default();
            if !over.connections.contains(&alias.connection) {
                over.connections.push(alias.connection.clone());
            }
        }

        let toolset = Toolset {
            prompts: alias.prompts.clone(),
            mcps: alias.mcps.clone(),
            skills: alias.skills.clone(),
            skills_mode: alias.skills_mode,
            delegates: alias.delegates.clone(),
            team: alias.team.clone(),
            ..Toolset::default()
        };
        let toolset = (toolset != Toolset::default())
            .then(|| insert_distinct(&mut suggestion.toolsets, name.clone(), toolset));
        suggestion.compose.insert(
            name.clone(),
            Compose {
                model,
                effort: alias.reasoning_effort.clone(),
                toolset,
                place,
                approval: alias.approval_preset,
            },
        );
    }
    suggestion
}

fn available_name<T>(components: &BTreeMap<String, T>, base: String) -> String {
    if !components.contains_key(&base) {
        return base;
    }
    (2..)
        .map(|suffix| format!("{base}-{suffix}"))
        .find(|name| !components.contains_key(name))
        .expect("finite component map has an unused suffix")
}

fn insert_distinct<T: Eq>(components: &mut BTreeMap<String, T>, base: String, value: T) -> String {
    if let Some((name, _)) = components.iter().find(|(_, existing)| **existing == value) {
        return name.clone();
    }
    let name = available_name(components, base);
    components.insert(name.clone(), value);
    name
}
