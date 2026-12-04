use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use kotoyose_domain::policy::authorize_alias;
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

/// 呼び出し元の client が許可した alias だけを OpenAI の list 形で返す。combo は alias 経由でだけ呼べる。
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
