use super::*;
use axum::routing::put;

pub(super) fn routes() -> Router<Web> {
    Router::new()
        .route("/api/provider-declarations", get(list_declarations))
        .route(
            "/api/provider-declarations/{id}/remove-pinned",
            post(remove_pinned_declaration),
        )
        .route(
            "/api/provider-declarations/{id}",
            post(approve_declaration).delete(revoke_declaration),
        )
        .route(
            "/api/provider-declarations/{id}/confirmation",
            post(confirmation::review),
        )
        .route(
            "/api/provider-declarations/{id}/install",
            post(install_declaration),
        )
        .route(
            "/api/provider-declarations/{id}/update",
            post(update_declaration),
        )
        .route(
            "/api/provider-declarations/{id}/source",
            put(set_declaration_source),
        )
        .route(
            "/api/provider-declarations/{id}/check",
            post(check_declaration),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclarationApproval {
    sha256: String,
    capability: String,
    nonce: Option<String>,
}

async fn list_declarations(State(web): State<Web>) -> Json<serde_json::Value> {
    Json(
        tokio::task::spawn_blocking(move || crate::declarations::list(&web.home))
            .await
            .unwrap_or_else(|_| json!({"offers": [], "error": "Could not load declarations."})),
    )
}

async fn approve_declaration(
    State(web): State<Web>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<DeclarationApproval>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let unrestricted = body.capability == "unrestricted";
    if unrestricted {
        web.confirmations
            .confirm(&headers, &id, &body.sha256, body.nonce.as_deref())?;
    }
    tokio::task::spawn_blocking(move || {
        let result = crate::declarations::approve(
            &web.home,
            &id,
            &body.sha256,
            &body.capability,
            unrestricted,
        );
        if result.is_ok() {
            web.state.modify(|changes| changes.policy += 1);
        }
        result
    })
    .await
    .map_err(|_| ApiError::internal("Could not approve the provider declaration."))?
    .map(Json)
    .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error.to_string()))
}

async fn revoke_declaration(
    State(web): State<Web>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let home = web.home.clone();
    let revoked = id.clone();
    let view = tokio::task::spawn_blocking(move || crate::declarations::revoke(&home, &revoked))
        .await
        .map_err(|_| ApiError::internal("Could not revoke the provider declaration."))?
        .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error.to_string()))?;
    web.state.modify(|changes| changes.policy += 1);
    Ok(Json(view))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclarationInstall {
    sha256: String,
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclarationUpdate {
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclarationSource {
    source: InstallSource,
    #[serde(default)]
    custom_path: Option<String>,
}

fn declaration_install_lock() -> Result<tokio::sync::MutexGuard<'static, ()>, ApiError> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    LOCK.try_lock().map_err(|_| {
        ApiError::new(
            StatusCode::CONFLICT,
            "A provider declaration installation or update is in progress.",
        )
    })
}

async fn install_declaration(
    State(web): State<Web>,
    Path(id): Path<String>,
    Input(body): Input<DeclarationInstall>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let _lock = declaration_install_lock()?;
    let result = crate::declarations::install(&web.home, &id, &body.sha256, body.mode.as_deref())
        .await
        .map_err(|error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    web.state.modify(|changes| changes.policy += 1);
    Ok(Json(result))
}

async fn remove_pinned_declaration(
    State(web): State<Web>,
    Path(id): Path<String>,
    Input(body): Input<DeclarationUpdate>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let _lock = declaration_install_lock()?;
    let result = crate::native_runner::declarations::remove_pinned(&web.home, &id, &body.sha256)
        .await
        .map_err(|error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    web.state.modify(|changes| changes.policy += 1);
    Ok(Json(result))
}

async fn update_declaration(
    State(web): State<Web>,
    Path(id): Path<String>,
    Input(body): Input<DeclarationUpdate>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let _lock = declaration_install_lock()?;
    let result = crate::native_runner::update_declaration(&web.home, &id, &body.sha256)
        .await
        .map_err(|error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    web.state.modify(|changes| changes.policy += 1);
    Ok(Json(result))
}

async fn set_declaration_source(
    State(web): State<Web>,
    Path(id): Path<String>,
    Input(body): Input<DeclarationSource>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let _lock = declaration_install_lock()?;
    let result = crate::native_runner::declarations::set_source(
        &web.home,
        &id,
        body.source,
        body.custom_path,
    )
    .await
    .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error.to_string()))?;
    web.state.modify(|changes| changes.policy += 1);
    Ok(Json(result))
}

async fn check_declaration(
    State(web): State<Web>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    tokio::task::spawn_blocking(move || crate::native_runner::declarations::check(&web.home, &id))
        .await
        .map_err(|_| ApiError::internal("Could not check the provider declarations."))?
        .map(Json)
        .map_err(|error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))
}
