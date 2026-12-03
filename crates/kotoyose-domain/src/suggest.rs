use std::collections::BTreeMap;

use serde::Serialize;

use crate::{
    Compose, ConfigV2, Engine, Isolation, Machine, Place, Placement, Toolset, resolve::provider_key,
};

/// フラット alias から抽出したコンポーネントと、その参照案。
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    pub engines: BTreeMap<String, Engine>,
    pub toolsets: BTreeMap<String, Toolset>,
    pub places: BTreeMap<String, Place>,
    /// 元の alias 名ごとのコンポーネント参照。
    pub compose: BTreeMap<String, Compose>,
}

/// 接続参照が検証済みの設定から、alias 名順に移行案を作る。
/// 既存の compose alias は対象外。設定の変更や I/O は行わない。
pub fn suggest_components(config: &ConfigV2) -> Suggestion {
    let mut suggestion = Suggestion::default();
    let mut engine_names = BTreeMap::new();
    for (name, alias) in &config.aliases {
        if alias.compose.is_some() {
            continue;
        }
        let provider = provider_key(&config.connections[&alias.connection]);
        let engine = engine_names
            .entry((provider, alias.model.as_str()))
            .or_insert_with(|| {
                let base = model_slug(&alias.model);
                let base = if suggestion.engines.contains_key(&base) {
                    let suffix = if crate::valid_slug(provider) {
                        provider.to_owned()
                    } else {
                        model_slug(provider)
                    };
                    format!("{base}-{suffix}")
                } else {
                    base
                };
                let name = available_name(&suggestion.engines, base);
                suggestion.engines.insert(
                    name.clone(),
                    Engine {
                        provider: provider.into(),
                        model: alias.model.clone(),
                        label: None,
                        description: None,
                        effort: alias.reasoning_effort.clone(),
                        efforts: Vec::new(),
                        context_window: None,
                        cost: None,
                        connections: Vec::new(),
                    },
                );
                name
            })
            .clone();

        let (base, on, isolation) = match &alias.place {
            Placement::Local => ("host".into(), Machine::Host, Isolation::Local),
            Placement::Isolated => ("host-isolated".into(), Machine::Host, Isolation::Isolated),
            Placement::Child(child) => (
                format!("child-{child}"),
                Machine::Child(child.clone()),
                Isolation::Local,
            ),
        };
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
                engine,
                toolset,
                place,
                approval: alias.approval_preset,
            },
        );
    }
    suggestion
}

fn model_slug(model: &str) -> String {
    let slug = model
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .replace("..", "-")
        .trim_matches('.')
        .to_ascii_lowercase();
    if slug.is_empty() {
        "model".into()
    } else {
        slug
    }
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
