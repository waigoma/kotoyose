use crate::{auth::RequireAdmin, child_hub::ChildHub, state::AppState};
use axum::{Json, extract::State};
use kotoyose_domain::{
    ApprovalMode, ConfigV2, Cost, Machine, Place, Surface,
    approval::{DEFAULT_PRESET, EFFORT_STEPS, PRESETS, ToolClass, effort_steps},
    resolve::{engine_driver, engine_place_matrix},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

pub async fn catalog(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    let config = state.config.read().await;
    Json(catalog_view(&config, &state.child_hub))
}

fn catalog_view(config: &ConfigV2, hub: &ChildHub) -> Value {
    let presets = PRESETS.map(|preset| {
        json!({
            "id": preset.id, "label": preset.label,
            "ceiling": preset.policy.ceiling, "rules": preset.policy.rules,
        })
    });
    let mut matrix = engine_place_matrix(config);
    let engines: Vec<_> = config
        .engines
        .iter()
        .map(|(name, engine)| {
            let driver = engine_driver(config, name);
            let efforts = if engine.efforts.is_empty() {
                json!(driver.map(effort_steps).unwrap_or_default())
            } else {
                json!(engine.efforts)
            };
            let places: BTreeMap<_, _> = matrix
                .remove(name)
                .expect("matrix covers every engine")
                .into_iter()
                .map(|(place, result)| {
                    let outcome = match result {
                        Ok(connection) => json!({"connection": connection}),
                        Err(error) => json!({"error": error}),
                    };
                    (place, outcome)
                })
                .collect();
            json!({
                "name": name, "label": engine.label, "provider": engine.provider,
                "description": engine.description, "driver": driver, "model": engine.model, "effort": engine.effort, "cost": engine.cost,
                "efforts": efforts, "context_window": engine.context_window, "places": places,
            })
        })
        .collect();
    let toolsets: Vec<_> = config
        .toolsets
        .iter()
        .map(|(name, toolset)| {
            json!({
                "name": name, "description": toolset.description, "approval": toolset.approval,
                "prompts": toolset.prompts, "mcps": toolset.mcps, "skills": toolset.skills,
                "delegates": toolset.delegates, "skills_mode": toolset.skills_mode, "team": toolset.team,
            })
        })
        .collect();
    let places: Vec<_> = config
        .places
        .iter()
        .map(|(name, place)| {
            json!({
                "name": name, "on": place.on, "isolation": place.isolation,
                "description": place.description, "cwd": place.cwd, "roots": place.roots, "browse": browse_status(place, hub),
            })
        })
        .collect();
    let aliases: Vec<_> = config
        .aliases
        .iter()
        .map(|(name, alias)| {
            let form = if alias.compose.is_some() {
                "compose"
            } else {
                "flat"
            };
            let driver = config
                .connections
                .get(&alias.connection)
                .map(|conn| conn.driver);
            json!({
                "name": name, "form": form, "compose": alias.compose, "driver": driver,
                "model": alias.model, "place": alias.compose.as_ref().map(|compose| &compose.place),
                "placement": alias.place, "approval_preset": alias.approval_preset,
                "description": alias.description,
            })
        })
        .collect();
    let pools: Vec<_> = config
        .pools
        .iter()
        .map(|(name, pool)| {
            json!({
                "name": name, "candidates": pool.candidates,
            })
        })
        .collect();
    json!({
        "presets": presets,
        "default_preset": DEFAULT_PRESET,
        // Console は管理者で、client の上限を持たない。承認のプリセットは全て選べる。
        "allow_full": true,
        // 従来の alias のフォームで選べる Surface と Approval。`ALL` の順に並べる。
        "surfaces": Surface::ALL,
        "approval_modes": ApprovalMode::ALL,
        "costs": Cost::ALL,
        "tool_classes": ToolClass::ALL,
        "effort_steps": EFFORT_STEPS.into_iter().map(|(driver, steps)| {
            (json!(driver).as_str().expect("driver serializes as a string").to_owned(), steps)
        }).collect::<BTreeMap<_, _>>(),
        "engines": engines,
        "toolsets": toolsets,
        "places": places,
        "aliases": aliases,
        "pools": pools,
    })
}

fn browse_status(place: &Place, hub: &ChildHub) -> &'static str {
    if place.roots.is_empty() {
        return "none";
    }
    match &place.on {
        Machine::Host => "host",
        Machine::Child(name) => match hub.child_info(name) {
            Some(info) if info.features.iter().any(|feature| feature == "folders/1") => "child",
            Some(_) => "child_unsupported",
            None => "child_offline",
        },
    }
}
