use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_LENGTH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use kotoyose_domain::{ClientPolicy, ConfigV2, Placement, Surface};
use kotoyose_protocol::{
    Capability, PlatformPin, ProviderDeclaration, bundled_declarations, parse_declaration,
};
use kotoyose_storage::{ApiKeyMetadata, SecretStore, StorageError};
use serde_json::{Map, Value, json};

use crate::auth::RequireAdmin;
use crate::error::AppError;
use crate::state::AppState;

const MAX_DECLARATION: usize = 16 * 1024;

pub async fn get_config(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, AppError> {
    let config = state.config.read().await.clone();
    let mut value = serde_json::to_value(&config).map_err(encode_error)?;
    let Some(object) = value.as_object_mut() else {
        return Err(AppError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "encode error",
        ));
    };
    let connections: Map<String, Value> = config
        .connections
        .iter()
        .map(|(id, conn)| {
            (
                id.clone(),
                super::admin_providers::connection_view(&config, id, conn),
            )
        })
        .collect();
    object.insert("connections".into(), json!(connections));
    object.insert("catalog".into(), super::admin_providers::catalog());
    object.insert(
        "settings".into(),
        super::admin_providers::mask_settings(&config.settings),
    );
    // headers の直接値はすべて、env は秘密値らしいキーを伏せる。値の種別は mcp_values で返す。
    let mut mcps = crate::mcp::masked_mcps(&config.mcps);
    super::admin_providers::mask_inline_secrets(&mut mcps);
    object.insert("mcps".into(), mcps);
    object.insert("mcp_values".into(), crate::mcp::value_views(&config.mcps));
    for (name, alias) in &config.aliases {
        if alias.compose.is_some() {
            let mut expanded = alias.clone();
            expanded.compose = None;
            value["aliases"][name]["expanded"] =
                serde_json::to_value(expanded).map_err(encode_error)?;
        }
    }
    Ok(Json(value))
}

pub async fn list_clients(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, AppError> {
    let config = state.config.read().await.clone();
    let keys = state.api_keys.list().await?;
    let clients: Vec<Value> = config
        .clients
        .iter()
        .map(|(name, policy)| client_payload(name, policy, &keys))
        .collect();
    Ok(Json(json!({ "clients": clients })))
}

pub async fn put_client(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, AppError> {
    if !valid_client_name(&name) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid client name: use 1-64 lowercase letters, digits, or hyphens",
        ));
    }
    let mut config = state.config.read().await.clone();
    let previous = config.clients.get(&name).cloned();
    let created = previous.is_none();
    let policy = policy_from_body(&body, previous.as_ref())?;
    config.clients.insert(name.clone(), policy);
    save_config(&state, config).await?;
    let config = state.config.read().await.clone();
    let saved =
        config.clients.get(&name).cloned().ok_or_else(|| {
            AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "client was not saved")
        })?;
    let keys = state.api_keys.list().await?;
    Ok(Json(json!({
        "status": "ok",
        "name": name,
        "created": created,
        "client": client_payload(&name, &saved, &keys),
    })))
}

pub async fn delete_client(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Response, AppError> {
    let config = state.config.read().await.clone();
    if !config.clients.contains_key(&name) {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            format!("Client '{name}' not found"),
        ));
    }
    let keys = state.api_keys.list().await?;
    let active: Vec<String> = keys
        .iter()
        .filter(|key| key.caller.as_deref() == Some(name.as_str()) && key.revoked_at.is_none())
        .map(|key| key.name.clone())
        .collect();
    if !active.is_empty() {
        let detail = format!(
            "Client '{name}' cannot be deleted while bound to active API keys: {}",
            active.join(", ")
        );
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({
                "detail": detail,
                "keys": active,
                "error": { "message": detail, "type": "conflict", "keys": active },
            })),
        )
            .into_response());
    }
    let mut config = config;
    config.clients.remove(&name);
    save_config(&state, config).await?;
    Ok(Json(json!({ "status": "ok", "name": name })).into_response())
}

pub async fn list_keys(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, AppError> {
    let config = state.config.read().await.clone();
    let keys = state
        .api_keys
        .list()
        .await?
        .into_iter()
        .map(|key| key_json(&key))
        .collect::<Vec<_>>();
    let clients: Vec<&str> = config.clients.keys().map(String::as_str).collect();
    let client_policies: Vec<Value> = config
        .clients
        .iter()
        .map(|(name, policy)| {
            json!({
                "name": name,
                "models": policy.aliases,
                "scopes": policy.scopes,
                "places": policy.places,
                "max_surface": policy.max_surface,
                "workspace_roots": policy.workspace_roots,
                "workspace_roots_count": policy.workspace_roots.len(),
            })
        })
        .collect();
    Ok(Json(json!({
        "keys": keys,
        "clients": clients,
        "client_policies": client_policies,
    })))
}

pub async fn create_key(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Response, AppError> {
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let client = body
        .get("client")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if name == "admin" || !valid_key_name(&name) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid key name",
        ));
    }
    if !state.config.read().await.clients.contains_key(&client) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Unknown client",
        ));
    }
    let (metadata, token) = match state.api_keys.create(&name, Some(&client)).await {
        Ok(created) => created,
        Err(StorageError::Invalid("duplicate key name")) => {
            return Err(AppError::new(
                StatusCode::CONFLICT,
                "Key name already exists",
            ));
        }
        Err(err) => return Err(err.into()),
    };
    let mut payload = key_json(&metadata);
    payload["key"] = json!(token);
    let mut response = Json(payload).into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

pub async fn revoke_key(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, AppError> {
    let row = state
        .api_keys
        .revoke(&name)
        .await?
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "Key not found"))?;
    Ok(Json(key_json(&row)))
}

pub async fn delete_key(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, AppError> {
    if !state.api_keys.delete(&name).await? {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "Key not found or not revoked",
        ));
    }
    Ok(Json(json!({ "status": "ok" })))
}

pub async fn list_secrets(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, AppError> {
    let guard = secret_guard(&state).await?;
    let store = guard.as_ref().expect("configured store");
    let (key_id, mut secrets) = {
        let mut views = Vec::new();
        for metadata in store.list_metadata_async().await? {
            let mut view = secret_view(
                &metadata.name,
                metadata.purpose.as_deref().unwrap_or(""),
                metadata.version,
                metadata.updated_at,
                None,
            );
            view["hint"] = json!(
                metadata
                    .last4
                    .as_ref()
                    .filter(|v| !v.is_empty())
                    .map(|v| format!("…{v}"))
            );
            view["last4"] = json!(metadata.last4);
            view["set"] = json!(true);
            view["decryptable"] = json!(metadata.decryptable);
            view["key_id"] = json!(metadata.key_id);
            views.push(view);
        }
        views.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));
        (store.key_id(), views)
    };
    let config = state.config.read().await;
    let refs = json!({"connections": config.connections, "mcps": config.mcps, "settings": config.settings});
    fn references(value: &Value, target: &str) -> bool {
        match value {
            Value::String(s) => s == target,
            Value::Object(m) => m.values().any(|v| references(v, target)),
            Value::Array(a) => a.iter().any(|v| references(v, target)),
            _ => false,
        }
    }
    for secret in &mut secrets {
        let target = format!("secret:{}", secret["name"].as_str().unwrap_or_default());
        let mut used = Vec::new();
        for section in ["connections", "mcps", "settings"] {
            if let Some(map) = refs[section].as_object() {
                for (name, value) in map {
                    if references(value, &target)
                        || (section == "connections"
                            && value["auth"]["secret"].as_str() == secret["name"].as_str())
                    {
                        used.push(format!("{section}.{name}"));
                    }
                }
            }
        }
        secret["used_by"] = json!(used);
    }
    Ok(Json(json!({
        "key_id": key_id,
        "secrets": secrets,
        "unmanaged": [],
    })))
}

pub async fn put_secret(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, AppError> {
    if !valid_secret_name(&name) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid secret name",
        ));
    }
    let value = body.get("value").and_then(Value::as_str).unwrap_or("");
    if value.is_empty() {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Secret value is required",
        ));
    }
    let purpose = body
        .get("purpose")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let purpose_ref = if purpose.is_empty() {
        None
    } else {
        Some(purpose.as_str())
    };
    let guard = secret_guard(&state).await?;
    let metadata = guard
        .as_ref()
        .expect("configured store")
        .set_async(&name, value, purpose_ref)
        .await?;
    state.provider_cache.write().await.clear();
    Ok(Json(secret_view(
        &metadata.name,
        metadata.purpose.as_deref().unwrap_or(""),
        metadata.version,
        metadata.updated_at,
        Some(value),
    )))
}

pub async fn delete_secret(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, AppError> {
    if !valid_secret_name(&name) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid secret name",
        ));
    }
    let guard = secret_guard(&state).await?;
    let removed = guard
        .as_ref()
        .expect("configured store")
        .delete_async(&name)
        .await?;
    if !removed {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            format!("Secret '{name}' not found"),
        ));
    }
    state.provider_cache.write().await.clear();
    Ok(Json(json!({ "status": "ok", "name": name })))
}

pub async fn list_declarations(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
) -> Json<Value> {
    let warnings = state.config.read().await.warnings();
    Json(catalog(&state.declarations.read().await, &warnings))
}

pub async fn offer_bundled(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let declaration = bundled_declarations()
        .into_iter()
        .find(|row| row.id == id)
        .ok_or_else(|| {
            AppError::new(
                StatusCode::NOT_FOUND,
                "bundled provider declaration was not found",
            )
        })?;
    let warnings = state.config.read().await.warnings();
    let mut rows = state.declarations.write().await;
    crate::state::persist_declaration(
        &state.declarations_dir,
        &declaration.id,
        Some(&declaration),
    )?;
    upsert(&mut rows, declaration);
    let result = catalog(&rows, &warnings);
    drop(rows);
    push_declarations(state.clone());
    Ok(Json(result))
}

pub async fn upload_declaration(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, AppError> {
    let declared = declared_length(&headers)?;
    if declared == 0 || declared > MAX_DECLARATION {
        return Err(AppError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "declaration exceeds its size limit",
        ));
    }
    if body.len() != declared {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "Content-Length does not match the body",
        ));
    }
    let declaration = parse_declaration(&body)
        .map_err(|err| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;
    let warnings = state.config.read().await.warnings();
    let mut rows = state.declarations.write().await;
    crate::state::persist_declaration(
        &state.declarations_dir,
        &declaration.id,
        Some(&declaration),
    )?;
    upsert(&mut rows, declaration);
    let result = catalog(&rows, &warnings);
    drop(rows);
    push_declarations(state.clone());
    Ok(Json(result))
}

pub async fn delete_declaration(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let warnings = state.config.read().await.warnings();
    let mut rows = state.declarations.write().await;
    if !rows.iter().any(|row| row.id == id) {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "provider declaration was not found",
        ));
    }
    crate::state::persist_declaration(&state.declarations_dir, &id, None)?;
    rows.retain(|row| row.id != id);
    let result = catalog(&rows, &warnings);
    drop(rows);
    push_declarations(state.clone());
    Ok(Json(result))
}

pub async fn machine(_admin: RequireAdmin) -> Json<Value> {
    let bwrap = cfg!(target_os = "linux")
        && (super::admin_providers::binary_available(std::path::Path::new("bwrap"))
            || super::admin_providers::binary_available(std::path::Path::new("/usr/bin/bwrap")));
    let landlock = kotoyose_runtime::isolation::landlock_available();
    Json(json!({
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "isolation": {"bwrap": bwrap, "landlock": landlock, "enabled": bwrap},
        "drivers": super::admin_providers::machine_drivers().await,
    }))
}

async fn save_config(state: &AppState, config: ConfigV2) -> Result<(), AppError> {
    let mut guard = state.config.write().await;
    state.write_config(&config).await?;
    *guard = config;
    Ok(())
}

pub(super) async fn secret_guard(
    state: &AppState,
) -> Result<tokio::sync::RwLockReadGuard<'_, Option<SecretStore>>, AppError> {
    if state.auth.auth_disabled() {
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "secret store disabled: admin basic auth is disabled (set KOTOYOSE_TOKEN)",
        ));
    }
    let guard = state.secrets.read().await;
    if guard.is_none() {
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "secret store not configured",
        ));
    }
    Ok(guard)
}

fn client_payload(name: &str, policy: &ClientPolicy, keys: &[ApiKeyMetadata]) -> Value {
    let bound: Vec<Value> = keys
        .iter()
        .filter(|key| key.caller.as_deref() == Some(name))
        .map(|key| {
            json!({
                "name": key.name,
                "prefix": key.prefix,
                "last4": key.last4,
                "revoked_at": key.revoked_at,
            })
        })
        .collect();
    let active: Vec<&str> = keys
        .iter()
        .filter(|key| key.caller.as_deref() == Some(name) && key.revoked_at.is_none())
        .map(|key| key.name.as_str())
        .collect();
    let mut value = serde_json::to_value(policy).unwrap_or_else(|_| json!({}));
    if let Some(object) = value.as_object_mut() {
        object.insert("name".into(), json!(name));
        object.insert("models".into(), json!(policy.aliases));
        object.insert("active_keys".into(), json!(active));
        object.insert("keys".into(), Value::Array(bound));
    }
    value
}

fn key_json(key: &ApiKeyMetadata) -> Value {
    json!({
        "id": key.id,
        "name": key.name,
        "client": key.caller,
        "prefix": key.prefix,
        "last4": key.last4,
        "created_at": key.created_at,
        "last_used_at": key.last_used_at,
        "revoked_at": key.revoked_at,
    })
}

/// 値そのものは返さない。last4 はマスク表示用の末尾だけで、平文にはならない。
fn secret_view(
    name: &str,
    purpose: &str,
    version: u64,
    updated_at: chrono::DateTime<chrono::Utc>,
    value: Option<&str>,
) -> Value {
    json!({
        "name": name,
        "purpose": purpose,
        "set": true,
        "last4": value.map(last4).unwrap_or_default(),
        "updated_at": updated_at,
        "version": version,
        "used_by": [],
    })
}

fn last4(value: &str) -> String {
    let count = value.chars().count();
    value.chars().skip(count.saturating_sub(4)).collect()
}

fn policy_from_body(
    body: &Value,
    previous: Option<&ClientPolicy>,
) -> Result<ClientPolicy, AppError> {
    let object = body.as_object().ok_or_else(|| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "client body must be an object",
        )
    })?;
    let aliases = string_list(object.get("aliases").or_else(|| object.get("models")))?;
    let places = parse_places(object.get("places"))?;
    let max_surface = parse_surface(object.get("max_surface"))?;
    let allow_full = match object.get("allow_full") {
        Some(Value::Bool(value)) => *value,
        Some(_) => {
            return Err(AppError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "allow_full must be a boolean",
            ));
        }
        None => previous.is_some_and(|policy| policy.allow_full),
    };
    let scopes = if object.contains_key("scopes") {
        string_list(object.get("scopes"))?
    } else {
        previous
            .map(|policy| policy.scopes.clone())
            .unwrap_or_default()
    };
    let workspace_roots = if object.contains_key("workspace_roots") {
        string_list(object.get("workspace_roots"))?
    } else {
        previous
            .map(|policy| policy.workspace_roots.clone())
            .unwrap_or_default()
    };
    Ok(ClientPolicy {
        aliases,
        places,
        max_surface,
        allow_full,
        scopes,
        workspace_roots,
    })
}

fn string_list(value: Option<&Value>) -> Result<Vec<String>, AppError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value.as_array().ok_or_else(|| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "expected an array of strings",
        )
    })?;
    items
        .iter()
        .map(|item| {
            item.as_str().map(str::to_owned).ok_or_else(|| {
                AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "expected an array of strings",
                )
            })
        })
        .collect()
}

fn parse_places(value: Option<&Value>) -> Result<Vec<Placement>, AppError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value.as_array().ok_or_else(|| {
        AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "places must be an array")
    })?;
    items
        .iter()
        .map(|item| {
            let raw = item.as_str().ok_or_else(|| {
                AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid placement")
            })?;
            match raw {
                "local" | "host" => Ok(Placement::Local),
                "isolated" => Ok(Placement::Isolated),
                other => serde_json::from_value(Value::String(other.to_owned())).map_err(|_| {
                    AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid placement")
                }),
            }
        })
        .collect()
}

/// v1 の none / exec は v2 の Read / Write に畳む。空は alias 既定と同じ Read。
fn parse_surface(value: Option<&Value>) -> Result<Surface, AppError> {
    match value {
        None | Some(Value::Null) => Ok(Surface::Read),
        Some(Value::String(value)) if value.is_empty() || value == "read" || value == "none" => {
            Ok(Surface::Read)
        }
        Some(Value::String(value)) if value == "write" || value == "exec" => Ok(Surface::Write),
        Some(Value::String(value)) if value == "full" => Ok(Surface::Full),
        _ => Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid max_surface",
        )),
    }
}

fn valid_client_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

fn valid_key_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

fn valid_secret_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name.len() <= 128
}

pub(super) fn catalog(rows: &[ProviderDeclaration], warnings: &[String]) -> Value {
    let mut offered = rows.to_vec();
    offered.sort_by(|left, right| left.id.cmp(&right.id));
    let bundled = bundled_declarations();
    json!({
        "error": Value::Null,
        "startup_warnings": warnings,
        "bundled": bundled.iter().map(|row| bundled_row(row, &offered)).collect::<Vec<_>>(),
        "declarations": offered.iter().map(offered_row).collect::<Vec<_>>(),
    })
}

fn bundled_row(row: &ProviderDeclaration, offered: &[ProviderDeclaration]) -> Value {
    let installed = offered.iter().any(|active| active.id == row.id);
    let up_to_date = offered
        .iter()
        .any(|active| active.id == row.id && active.sha256 == row.sha256);
    json!({
        "id": row.id,
        "profile_id": row.profile_id,
        "display_name": row.display_name,
        "publisher": row.publisher,
        "driver": row.driver.as_str(),
        "contract_version": row.contract_version,
        "version": row.version,
        "sha256": row.sha256,
        "document": row.document,
        "platforms": row.platforms.iter().map(platform_summary).collect::<Vec<_>>(),
        "official_installers": official_installers(row),
        "installed": installed,
        "up_to_date": up_to_date,
    })
}

fn offered_row(row: &ProviderDeclaration) -> Value {
    json!({
        "id": row.id,
        "profile_id": row.profile_id,
        "display_name": row.display_name,
        "publisher": row.publisher,
        "sha256": row.sha256,
        "driver": row.driver.as_str(),
        "contract_version": row.contract_version,
        "document": row.document,
        "version": row.version,
        "platforms": row.platforms.iter().map(platform_summary).collect::<Vec<_>>(),
        "official_installers": official_installers(row),
        "commands": command_list(row),
        "artifacts": row.platforms.iter().filter_map(|pin| {
            pin.install.as_ref().map(|install| (pin, install))
        }).flat_map(|(pin, install)| {
            install.urls.iter().map(|url| json!({
                "url": url,
                "sha256": install.sha256,
                "version": install.version,
                "platform": format!("{}-{}", pin.os, pin.arch),
            }))
        }).collect::<Vec<_>>(),
    })
}

fn platform_summary(pin: &PlatformPin) -> Value {
    json!({
        "platform": format!("{}-{}", pin.os, pin.arch),
        "max_capability": capability_name(pin.max_capability),
        "binary": platform_binary(pin),
        "version": pin.install.as_ref().map_or("official", |install| install.version.as_str()),
        "has_official": pin.official_installer.is_some(),
        "has_pinned": pin.install.is_some(),
    })
}

fn official_installers(row: &ProviderDeclaration) -> Vec<Value> {
    row.platforms
        .iter()
        .filter_map(|pin| {
            let installer = pin.official_installer.as_ref()?;
            let command = installer.display_command();
            let (update_mode, update_command) = match &installer.update_argv {
                Some(argv) => (
                    "command",
                    format!("{} {}", installer.binary_name, argv.join(" ")),
                ),
                None => ("reinstall", command.clone()),
            };
            Some(json!({
                "platform": format!("{}-{}", pin.os, pin.arch),
                "shell": installer.shell.as_str(),
                "url": installer.url,
                "command": command,
                "binary_name": installer.binary_name,
                "binary_paths": installer.binary_paths,
                "update_mode": update_mode,
                "update_command": update_command,
            }))
        })
        .collect()
}

fn command_list(row: &ProviderDeclaration) -> Vec<Value> {
    let mut commands = Vec::new();
    push_command(&mut commands, &row.login.argv);
    push_command(&mut commands, &row.status.argv);
    if let Some(acp) = &row.acp {
        for argv in [&acp.read_argv, &acp.write_argv, &acp.unrestricted_argv]
            .into_iter()
            .flatten()
        {
            push_command(&mut commands, argv);
        }
    }
    if let Some(print) = &row.print {
        push_command(&mut commands, &print.argv);
    }
    commands
}

fn push_command(commands: &mut Vec<Value>, argv: &[String]) {
    if !argv.is_empty() {
        commands.push(json!({ "argv": argv }));
    }
}

fn platform_binary(pin: &PlatformPin) -> Option<&str> {
    pin.official_installer
        .as_ref()
        .map(|installer| installer.binary_name.as_str())
        .or_else(|| pin.install.as_ref().map(|install| install.binary.as_str()))
}

fn capability_name(capability: Capability) -> &'static str {
    match capability {
        Capability::Read => "read",
        Capability::Write => "write",
        Capability::Mcp => "mcp",
        Capability::Unrestricted => "unrestricted",
    }
}

fn upsert(rows: &mut Vec<ProviderDeclaration>, declaration: ProviderDeclaration) {
    rows.retain(|row| row.id == declaration.id || row.profile_id != declaration.profile_id);
    if let Some(existing) = rows.iter_mut().find(|row| row.id == declaration.id) {
        *existing = declaration;
    } else {
        rows.push(declaration);
    }
}

fn declared_length(headers: &HeaderMap) -> Result<usize, AppError> {
    let raw = headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| AppError::new(StatusCode::LENGTH_REQUIRED, "Content-Length is required"))?;
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(AppError::new(
            StatusCode::LENGTH_REQUIRED,
            "Content-Length is required",
        ));
    }
    raw.parse()
        .map_err(|_| AppError::new(StatusCode::LENGTH_REQUIRED, "Content-Length is required"))
}

fn encode_error(err: serde_json::Error) -> AppError {
    tracing::error!(error = %err, "json encode failed");
    AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "encode error")
}

/// 宣言更新後、接続中の Child へ最新の catalog を非同期で配信する。
pub(super) fn push_declarations(state: Arc<AppState>) {
    tokio::spawn(async move {
        let rows = state.declarations.read().await.clone();
        for name in state.child_hub.names() {
            if tokio::time::timeout(
                std::time::Duration::from_secs(5),
                state
                    .child_hub
                    .send_provider_catalog(&name, "provider_declarations", &rows),
            )
            .await
            .is_err()
            {
                tracing::warn!("child declaration push timed out");
            }
        }
    });
}
