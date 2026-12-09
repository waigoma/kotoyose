use super::chat_combo::combo_compose;
use crate::{auth::RequireAdmin, child_hub::ChildHub, state::AppState};
use axum::{Json, extract::State};
use kotoyose_domain::{
    ApprovalMode, ConfigV2, Cost, Machine, Place, Surface, alias_model_ref,
    approval::{DEFAULT_PRESET, EFFORT_STEPS, PRESETS, ToolClass},
    available_models,
    resolve::model_place_matrix,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

pub async fn catalog(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    // API のモデル一覧はキャッシュだけを使い、無ければ裏で取りに行く。待たせない。
    crate::agent_listing::sync(&state).await;
    let api_models = crate::model_listing::cached_api_models(&state).await;
    let config = state.config.read().await;
    Json(catalog_view(&config, &state.child_hub, &api_models))
}

/// Console のカタログ。`api_models` は provider → API で得たモデル ID (取れていなければ空)。
fn catalog_view(
    config: &ConfigV2,
    hub: &ChildHub,
    api_models: &BTreeMap<String, Vec<String>>,
) -> Value {
    let presets = PRESETS.map(|preset| {
        json!({
            "id": preset.id, "label": preset.label,
            "ceiling": preset.policy.ceiling, "rules": preset.policy.rules,
        })
    });
    let mut matrix = model_place_matrix(config, api_models);
    let models: Vec<_> = available_models(config, api_models)
        .into_iter()
        .map(|model| {
            let places: BTreeMap<_, _> = matrix
                .remove(&model.model_ref)
                .unwrap_or_default()
                .into_iter()
                .map(|(place, result)| {
                    let outcome = match result {
                        Ok(connection) => json!({"connection": connection}),
                        Err(error) => json!({"error": error}),
                    };
                    (place, outcome)
                })
                .collect();
            let description = config
                .models
                .get(&model.model_ref)
                .and_then(|over| over.description.clone());
            json!({
                "model_ref": model.model_ref, "provider": model.provider, "model": model.model,
                "label": model.label, "description": description, "driver": model.driver,
                "effort": model.effort, "efforts": model.efforts, "cost": model.cost,
                "effort_options": model.effort_options,
                "context_window": model.context_window, "sources": model.sources,
                "places": places, "price": model.price, "family": model.family,
                "latest_in_family": model.latest_in_family, "released": model.released,
                "connections": model.connections, "connection_options": model.connection_options,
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
            // combo を指す alias は候補ごとに実行先が決まるので、接続・場所の配置は持たない。
            let combo = combo_compose(config, name).map(|compose| &compose.model);
            json!({
                "name": name, "form": form, "compose": alias.compose, "driver": driver,
                "model": alias.model, "model_ref": alias_model_ref(config, alias), "combo": combo,
                "place": alias.compose.as_ref().map(|compose| &compose.place),
                "placement": combo.is_none().then_some(&alias.place),
                "approval_preset": alias.approval_preset, "description": alias.description,
            })
        })
        .collect();
    let combos: Vec<_> = config
        .pools
        .iter()
        .map(|(name, pool)| {
            json!({
                "name": name, "description": pool.description,
                "cooldown_seconds": pool.cooldown_seconds, "candidates": pool.candidates,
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
        "models": models,
        "toolsets": toolsets,
        "places": places,
        "aliases": aliases,
        "combos": combos,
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
