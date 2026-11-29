use std::{collections::BTreeSet, sync::Arc};

use axum::Json;
use axum::extract::State;
use kotoyose_domain::policy::authorize_alias;
use kotoyose_domain::{ClientPolicy, ConfigV2};
use serde_json::{Value, json};

use crate::auth::ApiKeyPrincipal;
use crate::error::AppError;
use crate::routes::chat::{expand_host_alias_paths, policy_for_place};
use crate::state::AppState;

pub async fn health() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

/// 呼び出し元の client が許可した alias と pool だけを OpenAI の list 形で返す。
pub async fn list_models(
    principal: ApiKeyPrincipal,
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, AppError> {
    let mut config = state.config.read().await.clone();
    expand_host_alias_paths(&mut config);
    let mut data = Vec::new();
    for (name, alias) in &config.aliases {
        let policy = policy_for_place(&principal.policy, &alias.place);
        if authorize_alias(&policy, name, &config).is_ok() {
            data.push(model_row(name));
        }
    }
    for name in config.pools.keys() {
        if policy_grants(&principal.policy, name, &config) {
            data.push(model_row(name));
        }
    }
    data.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
    Ok(Json(json!({ "object": "list", "data": data })))
}

fn model_row(name: &str) -> Value {
    json!({
        "id": name,
        "object": "model",
        "owned_by": "local",
    })
}

/// `kotoyose_domain::policy::client_grants_alias` と同じ探索。pool 名自体も公開対象にする。
pub(crate) fn policy_grants(policy: &ClientPolicy, target: &str, config: &ConfigV2) -> bool {
    let mut pending: Vec<&str> = policy.aliases.iter().map(String::as_str).collect();
    let mut visited = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if name == "*" || name == target {
            return true;
        }
        if visited.insert(name)
            && let Some(pool) = config.pools.get(name)
        {
            pending.extend(pool.candidates.iter().map(String::as_str));
        }
    }
    false
}
