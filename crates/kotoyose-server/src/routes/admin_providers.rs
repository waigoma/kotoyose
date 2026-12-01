use super::admin_provider_auth::{probe_api_key, resolve_secret};
use super::chat::require_admin_csrf;
use super::probe_cache::{self, Lookup};
use crate::{auth::RequireAdmin, error::AppError, state::AppState};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{StatusCode, request::Parts},
};
use futures_util::future::join_all;
use kotoyose_domain::{AuthConfig, ConfigV2, Connection, Driver, Placement};
use serde::{Deserialize, Deserializer, de::Error as _};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};

/// Child の quota と status を順に待つ上限より長くする。
const BACKGROUND_PROBE_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) fn provider(conn: &Connection) -> &str {
    match conn.provider.as_deref().unwrap_or(match conn.driver {
        Driver::Claude => "claude",
        Driver::Codex => "codex",
        Driver::Openai => "openai",
        Driver::Acp => "acp",
    }) {
        "anthropic" => "claude",
        "agy" | "agy-cli" | "antigravity" | "antigravity-cli" => "antigravity",
        "cursor" | "cursor-cli" => "cursor",
        "grok" | "grok-cli" | "grok-build" => "grok",
        "local" | "openai" => "openai",
        other => other,
    }
}

// v2 の省略時 local と明示 local は区別できないため、alias が一意な場合だけ補う。
pub(crate) fn place(config: &ConfigV2, id: &str, conn: &Connection) -> Placement {
    if conn.on != Placement::Local {
        return conn.on.clone();
    }
    let mut places = config
        .aliases
        .values()
        .filter(|a| a.connection == id)
        .map(|a| &a.place);
    match places.next() {
        Some(first) if places.all(|p| p == first) => first.clone(),
        _ => Placement::Local,
    }
}

pub(crate) fn connection_view(config: &ConfigV2, id: &str, conn: &Connection) -> Value {
    let mut view = serde_json::to_value(conn).expect("connection serialization");
    let auth = serde_json::to_value(&conn.auth).expect("auth serialization");
    view.as_object_mut()
        .expect("object")
        .extend(auth.as_object().expect("auth object").clone());
    if matches!(conn.auth, AuthConfig::LocalLlm { .. }) {
        view["kind"] = json!("endpoint");
        view["endpoint"] = auth["base_url"].clone();
    }
    if let Some(secret) = config
        .settings
        .get("migration_v1_subscription_secrets")
        .and_then(|v| v.get(id))
    {
        view["secret"] = json!(secret);
    }
    view["id"] = json!(id);
    view["provider"] = json!(provider(conn));
    view["profile"] = json!(conn.provider);
    if conn.data_policy == kotoyose_domain::DataPolicy::TrainingAllowed {
        view["data_policy"] = json!("trains");
    }
    view["on"] = json!(place(config, id, conn));
    view["routes"] = json!(
        config
            .aliases
            .iter()
            .filter(|(_, a)| a.connection == id)
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    );
    view
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}
pub(crate) fn expand(path: &str) -> PathBuf {
    path.strip_prefix("~/")
        .map_or_else(|| PathBuf::from(path), |p| home().join(p))
}
async fn nonempty(path: PathBuf) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|m| m.is_file() && m.len() > 0)
}
fn env_set(name: &str) -> bool {
    std::env::var(name).is_ok_and(|s| !s.trim().is_empty())
}

fn managed_grok() -> Vec<PathBuf> {
    let root = home().join(".local/share/kotoyose/tools/grok");
    let mut paths: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path().join("grok"))
        .filter(|p| p.is_file())
        .collect();
    paths.sort();
    paths
}
pub(crate) fn binary(provider: &str) -> PathBuf {
    match provider {
        "claude" => "claude".into(),
        "codex" => "codex".into(),
        "cursor" => "agent".into(),
        "antigravity" => "agy".into(),
        "grok" => managed_grok().pop().unwrap_or_else(|| "grok".into()),
        other => other.into(),
    }
}
async fn command(
    bin: &std::path::Path,
    args: &[&str],
    config_env: Option<(&str, &str)>,
    user_home: Option<&str>,
    timeout: Duration,
) -> Option<std::process::Output> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(args)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null());
    if let Some((name, dir)) = config_env {
        cmd.env(name, expand(dir));
    }
    if let Some(dir) = user_home {
        cmd.env("HOME", expand(dir));
    }
    tokio::time::timeout(timeout, cmd.output()).await.ok()?.ok()
}
async fn version(bin: &std::path::Path) -> Option<String> {
    let output = command(bin, &["--version"], None, None, Duration::from_secs(3)).await?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text.chars().take(200).collect())
}
async fn file_subscription(conn: &Connection, bin: &std::path::Path) -> Value {
    let AuthConfig::Subscription {
        config_dir,
        home: user_home,
    } = &conn.auth
    else {
        unreachable!()
    };
    let p = provider(conn);
    if !matches!(p, "claude" | "codex" | "cursor" | "grok" | "antigravity") {
        return json!({"auth":"unknown","cli_version":null,"detail":"No subscription probe for this provider"});
    }
    let (cli_version, authenticated) = tokio::join!(version(bin), async {
        let root = config_dir
            .as_deref()
            .or(user_home.as_deref())
            .map(expand)
            .unwrap_or_else(|| {
                home().join(match p {
                    "claude" => ".claude",
                    "codex" => ".codex",
                    "cursor" => ".cursor",
                    "antigravity" => ".config/agy",
                    "grok" => ".config/grok",
                    _ => ".config",
                })
            });
        let names: &[&str] = match p {
            "claude" => &[".credentials.json"],
            "codex" => &["auth.json"],
            "cursor" => &["auth.json", "credentials.json"],
            "grok" => &["credentials.json", "auth.json"],
            "antigravity" => &[
                "auth.json",
                "credentials.json",
                "state.json",
                "User/globalStorage/state.vscdb",
            ],
            _ => &[],
        };
        let mut authenticated = join_all(names.iter().map(|n| nonempty(root.join(n))))
            .await
            .into_iter()
            .any(|v| v);
        if p == "claude" {
            authenticated |= env_set("CLAUDE_CODE_OAUTH_TOKEN") || env_set("ANTHROPIC_API_KEY");
        }
        if p == "cursor"
            && let Some(output) = command(
                bin,
                &["status", "--format", "json"],
                config_dir.as_deref().map(|dir| ("CURSOR_CONFIG_DIR", dir)),
                user_home.as_deref().or(config_dir.as_deref()),
                Duration::from_secs(12),
            )
            .await
        {
            authenticated = serde_json::from_slice::<Value>(&output.stdout)
                .ok()
                .is_some_and(|v| v["isAuthenticated"] == true);
        }
        if p == "grok"
            && !authenticated
            && let Some(output) = command(
                bin,
                &["models"],
                config_dir.as_deref().map(|dir| ("GROK_HOME", dir)),
                user_home.as_deref().or(config_dir.as_deref()),
                Duration::from_secs(12),
            )
            .await
        {
            let rejected = String::from_utf8_lossy(&output.stdout)
                .to_lowercase()
                .contains("not authenticated")
                || String::from_utf8_lossy(&output.stderr)
                    .to_lowercase()
                    .contains("not authenticated");
            authenticated = output.status.success() && !rejected;
        }
        authenticated
    });
    json!({"auth":if authenticated {"ok"} else {"logged_out"}, "cli_version":cli_version,"quota":[]})
}
/// PATH または指定パスに実行可能なファイルがあるか検査する。実行はしない。
pub(crate) fn binary_available(bin: &std::path::Path) -> bool {
    let executable = |path: &std::path::Path| {
        let Ok(meta) = path.metadata() else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.is_file() && meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            meta.is_file()
        }
    };
    if bin.components().count() > 1 {
        return executable(bin);
    }
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|path| executable(&path.join(bin))))
}

async fn subscription(conn: &Connection, bin: &std::path::Path) -> Value {
    use kotoyose_runtime::quota::{QuotaProbeRequest, probe_quota};
    let AuthConfig::Subscription {
        config_dir,
        home: user_home,
    } = &conn.auth
    else {
        unreachable!()
    };
    let p = provider(conn);
    if p == "cursor" {
        return file_subscription(conn, bin).await;
    }
    if p == "claude" && config_dir.is_none() && user_home.is_none() {
        return json!({"auth": if env_set("CLAUDE_CODE_OAUTH_TOKEN") || env_set("ANTHROPIC_API_KEY") {"ok"} else {"unknown"}, "quota":[], "cli_version":version(bin).await});
    }
    let mut env = std::collections::BTreeMap::new();
    let config = if p == "claude" {
        config_dir.as_deref()
    } else {
        config_dir.as_deref().or(user_home.as_deref())
    }
    .map(expand);
    let user = user_home.as_deref().or(config_dir.as_deref()).map(expand);
    let key = match p {
        "claude" => Some("CLAUDE_CONFIG_DIR"),
        "codex" => Some("CODEX_HOME"),
        "grok" => Some("GROK_HOME"),
        _ => None,
    };
    if let (Some(key), Some(root)) = (key, config.as_ref()) {
        env.insert(key.into(), root.to_string_lossy().into_owned());
    }
    let user = if p == "claude" {
        user_home.as_deref().map(expand)
    } else {
        user
    };
    if let Some(root) = user.filter(|_| matches!(p, "grok" | "antigravity" | "claude")) {
        env.insert("HOME".into(), root.to_string_lossy().into_owned());
    }
    let req = QuotaProbeRequest {
        provider: p.into(),
        binary: bin.into(),
        prefix_args: vec![],
        env,
        auth_file: if p == "codex" {
            Some(
                config
                    .unwrap_or_else(|| home().join(".codex"))
                    .join("auth.json"),
            )
        } else {
            None
        },
        fetch_quota: conn.show_quota,
        timeout: Duration::from_secs(if matches!(p, "claude" | "antigravity") {
            35
        } else {
            20
        }),
    };
    let (cli_version, result) = tokio::join!(version(bin), probe_quota(&req));
    if cli_version.is_none()
        && result.auth == "unknown"
        && result.quota.is_empty()
        && result.last_error.as_deref() == Some("Quota probe failed")
        && !binary_available(bin)
    {
        return file_subscription(conn, bin).await;
    }
    let mut result = serde_json::to_value(result).expect("quota result");
    result["cli_version"] = json!(cli_version);
    result
}

fn canonical_auth(value: &Value) -> &'static str {
    match value.as_str() {
        Some("ok" | "logged_in") => "ok",
        Some("expiring") => "expiring",
        Some("expired") => "expired",
        Some("logged_out") => "logged_out",
        Some("login_required") => "login_required",
        _ => "unknown",
    }
}

async fn child_probe(state: &AppState, conn: &Connection, name: &str) -> Value {
    let p = provider(conn);
    let profile = conn.provider.as_deref().filter(|profile| *profile != p);
    if conn.show_quota
        && let Some(cmd) = kotoyose_runtime::quota::pinned_quota_command(p)
        && let Ok((kind, mut val)) = state
            .child_hub
            .request_control_typed(
                name,
                "quota",
                json!({"provider":p,"profile":profile,"command":cmd}),
                Duration::from_secs(60),
                Some("quota_cancel"),
            )
            .await
        && kind == "quota_result"
    {
        val["auth"] = json!(canonical_auth(&val["auth"]));
        let mut result = json!({"quota":[]});
        for key in [
            "auth",
            "quota",
            "quota_source",
            "plan",
            "expires_at",
            "last_error",
        ] {
            if let Some(value) = val.get(key) {
                result[key] = value.clone();
            }
        }
        return result;
    }
    let cmd: &[&str] = match p {
        "claude" => &["auth", "status", "--json"],
        "codex" => &["login", "status"],
        "cursor" => &["status", "--format", "json"],
        "grok" => &["models"],
        "antigravity" => &["auth", "status"],
        _ => return json!({"auth":"unknown","quota":[],"last_error":"Unsupported status provider"}),
    };
    match state
        .child_hub
        .request_control_typed(
            name,
            "status",
            json!({"provider":p,"profile":profile,"command":cmd}),
            Duration::from_secs(15),
            Some("status_cancel"),
        )
        .await
    {
        Ok((kind, val)) if kind == "status_result" => {
            json!({"auth":canonical_auth(&val["state"]),"quota":[]})
        }
        _ => json!({"auth":"unknown","quota":[],"last_error":"Child status unavailable"}),
    }
}

/// レジストリと現在の接続から、待ち時間なしで Child の状態を組み立てる。
fn child_presence(state: &AppState, name: &str) -> Value {
    let record = state
        .child_registry
        .read()
        .expect("registry")
        .as_ref()
        .and_then(|r| r.children().into_iter().find(|c| c["name"] == *name));
    let online = state.child_hub.names().iter().any(|n| n == name);
    let status = if record.as_ref().is_some_and(|r| r["revoked"] == true) {
        "revoked"
    } else if online {
        "online"
    } else if record
        .as_ref()
        .is_some_and(|r| !r["last_heartbeat"].is_null())
    {
        "disconnected"
    } else {
        "waiting"
    };
    json!({"child":name,"child_state":status,"last_heartbeat":record.map(|r| r["last_heartbeat"].clone())})
}

/// probe の結果がまだない状態。Child の場合は現在の接続状態を含める。
fn unchecked_state(presence: Option<&Value>) -> Value {
    let mut result = json!({"auth":"unknown","cli_version":null,"quota":[]});
    if let Some(presence) = presence.and_then(Value::as_object) {
        result
            .as_object_mut()
            .expect("state object")
            .extend(presence.clone());
    }
    result
}

async fn live_state(state: &AppState, id: &str, conn: &Connection, on: &Placement) -> Value {
    if let Placement::Child(name) = on {
        let presence = child_presence(state, name);
        let mut result = if presence["child_state"] == "online" {
            child_probe(state, conn, name).await
        } else {
            json!({"auth":"unknown","quota":[],"last_error":"Child unreachable"})
        };
        for key in ["child", "child_state", "last_heartbeat"] {
            result[key] = presence[key].clone();
        }
        return result;
    }
    match &conn.auth {
        AuthConfig::Subscription {
            config_dir,
            home: user_home,
        } => {
            if provider(conn) == "claude" && config_dir.is_none() && user_home.is_none() {
                let reference = state
                    .config
                    .read()
                    .await
                    .settings
                    .get("migration_v1_subscription_secrets")
                    .and_then(|v| v.get(id))
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let token = resolve_secret(state, reference.as_deref(), None).await;
                let configured = token.is_some()
                    || env_set("CLAUDE_CODE_OAUTH_TOKEN")
                    || env_set("ANTHROPIC_API_KEY");
                return json!({"auth": if configured { "ok" } else { "unknown" }, "cli_version": version(&binary(provider(conn))).await, "quota": []});
            }
            subscription(conn, &binary(provider(conn))).await
        }
        AuthConfig::LocalLlm { .. } => json!({"auth":"ok","cli_version":null}),
        AuthConfig::ApiKey {
            secret,
            env,
            base_url,
        } => {
            let Some(key) = resolve_secret(state, secret.as_deref(), env.as_deref()).await else {
                return json!({"auth":"unknown","cli_version":null,"quota":[]});
            };
            probe_api_key(provider(conn), base_url.as_deref(), &key).await
        }
    }
}
fn cache_key(state: &AppState, id: &str, conn: &Connection, on: &Placement) -> String {
    let child_online = match on {
        Placement::Child(name) => state.child_hub.names().contains(name),
        _ => false,
    };
    probe_cache::key(id, conn, on, child_online)
}

fn stamp_checked(conn: &Connection, status: &mut Value) {
    if !(matches!(conn.auth, AuthConfig::ApiKey { .. })
        && status["auth"] == "unknown"
        && status["last_error"].is_null())
    {
        status["checked_at"] = json!(chrono::Utc::now().to_rfc3339());
    }
}

async fn probe_status(state: &AppState, id: &str, conn: &Connection, on: &Placement) -> Value {
    let mut status = live_state(state, id, conn, on).await;
    stamp_checked(conn, &mut status);
    status
}

fn row(config: &ConfigV2, id: &str, conn: &Connection, status: Value, checking: bool) -> Value {
    let mut result = connection_view(config, id, conn);
    result["state"] = status;
    if !result["state"]["quota"].is_array() {
        result["state"]["quota"] = json!([]);
    }
    result["state"]["checking"] = json!(checking);
    result
}

/// 新しいキャッシュがなければ probe の完了を待つ。
async fn view(state: &AppState, config: &ConfigV2, id: &str, conn: &Connection) -> Value {
    let on = place(config, id, conn);
    let key = cache_key(state, id, conn, &on);
    let (ticket, cached) = {
        let cache = state.provider_cache.read().await;
        (cache.ticket(id), cache.lookup(&key))
    };
    let status = if let Lookup::Fresh(status) = cached {
        status
    } else {
        let status = probe_status(state, id, conn, &on).await;
        state
            .provider_cache
            .write()
            .await
            .store(ticket, id, key, status.clone());
        status
    };
    row(config, id, conn, status, false)
}

/// probe を待たずに返す。新しい値がなければ裏で確認を始め、`checking` を立てる。
async fn cached_view(
    state: &Arc<AppState>,
    config: &ConfigV2,
    id: &str,
    conn: &Connection,
) -> Value {
    let on = place(config, id, conn);
    let presence = match &on {
        Placement::Child(name) => Some(child_presence(state, name)),
        _ => None,
    };
    if presence
        .as_ref()
        .is_some_and(|p| p["child_state"] != "online")
    {
        return row(config, id, conn, unchecked_state(presence.as_ref()), false);
    }
    let key = cache_key(state, id, conn, &on);
    let cached = state.provider_cache.read().await.lookup(&key);
    let (status, checking) = match cached {
        Lookup::Fresh(status) => (status, false),
        Lookup::Stale(status) => (status, true),
        Lookup::Missing => (unchecked_state(presence.as_ref()), true),
    };
    if checking {
        let fallback = unchecked_state(presence.as_ref());
        spawn_probe(state, key, id.to_owned(), conn.clone(), on, fallback).await;
    }
    row(config, id, conn, status, checking)
}

/// 同じキーの確認が動いていなければ開始する。失敗や時間切れもキャッシュに残す。
async fn spawn_probe(
    state: &Arc<AppState>,
    key: String,
    id: String,
    conn: Connection,
    on: Placement,
    mut fallback: Value,
) {
    let ticket = {
        let mut inflight = state.probe_inflight.lock().await;
        let cache = state.provider_cache.read().await;
        // probe は保存してから in-flight を外すため、ここで再確認すれば二重起動しない。
        if matches!(cache.lookup(&key), Lookup::Fresh(_)) || !inflight.insert(key.clone()) {
            return;
        }
        cache.ticket(&id)
    };
    let state = state.clone();
    tokio::spawn(async move {
        // probe を別タスクにして、panic しても in-flight を外せるようにする。
        let probe = tokio::spawn({
            let (state, id, conn) = (state.clone(), id.clone(), conn.clone());
            async move {
                tokio::time::timeout(
                    BACKGROUND_PROBE_TIMEOUT,
                    probe_status(&state, &id, &conn, &on),
                )
                .await
            }
        });
        let status = match probe.await {
            Ok(Ok(status)) => status,
            _ => {
                tracing::warn!(connection = %id, "background provider probe did not complete");
                fallback["last_error"] = json!("Status check failed");
                stamp_checked(&conn, &mut fallback);
                fallback
            }
        };
        state
            .provider_cache
            .write()
            .await
            .store(ticket, &id, key.clone(), status);
        state.probe_inflight.lock().await.remove(&key);
    });
}

async fn probed_rows(state: &AppState) -> Value {
    let config = state.config.read().await.clone();
    let rows = join_all(
        config
            .connections
            .iter()
            .map(|(id, conn)| view(state, &config, id, conn)),
    )
    .await;
    json!({"connections":rows})
}

async fn cached_rows(state: &Arc<AppState>) -> Value {
    let config = state.config.read().await.clone();
    let rows = join_all(
        config
            .connections
            .iter()
            .map(|(id, conn)| cached_view(state, &config, id, conn)),
    )
    .await;
    json!({"connections":rows})
}

/// 全接続の状態確認を裏で始める。確認の完了は待たない。
pub async fn warm_provider_cache(state: Arc<AppState>) {
    cached_rows(&state).await;
}

fn query_flag<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    match String::deserialize(deserializer)?.as_str() {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        _ => Err(D::Error::custom("expected 1, 0, true, or false")),
    }
}

#[derive(Deserialize, Default)]
pub struct ConnectionsQuery {
    /// probe を待たず、キャッシュと確認中の状態を返す。
    #[serde(default, deserialize_with = "query_flag")]
    pub cached: bool,
}

#[derive(Deserialize, Default)]
pub struct RefreshQuery {
    /// 再確認を裏で始め、完了を待たずに返す。
    #[serde(default, rename = "async", deserialize_with = "query_flag")]
    pub async_mode: bool,
}

/// Console 用の配列と状態を返す。成功は 5 分、失敗は 30 秒間再利用する。
/// `cached` では期限切れの値も `checking` 付きで返し、裏で更新する。
pub async fn connections(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<ConnectionsQuery>,
) -> Json<Value> {
    Json(if query.cached {
        cached_rows(&state).await
    } else {
        probed_rows(&state).await
    })
}
/// Admin + CSRF でキャッシュを無効化し、秘密値を含まない状態を返す。
pub async fn probe(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let config = state.config.read().await.clone();
    let conn = config
        .connections
        .get(&name)
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "connection not found"))?;
    state.provider_cache.write().await.invalidate(&name);
    let row = view(&state, &config, &name, conn).await;
    Ok(Json(
        json!({"status":"ok","state":row["state"],"connection":row}),
    ))
}

fn parse_connection(mut body: Value) -> Result<Connection, AppError> {
    if body.get("on").is_some_and(Value::is_null) {
        body.as_object_mut()
            .expect("on requires an object")
            .remove("on");
    }
    if body.get("driver").is_none() {
        let p = body["profile"]
            .as_str()
            .or(body["provider"].as_str())
            .unwrap_or("")
            .to_owned();
        let driver = match p.as_str() {
            "claude" => "claude",
            "codex" => "codex",
            "anthropic" => "claude",
            "agy" | "agy-cli" | "antigravity" | "antigravity-cli" | "cursor" | "cursor-cli"
            | "grok" | "grok-cli" | "grok-build" => "acp",
            "openai" | "local" | "openai_compat" => "openai",
            _ => {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "unsupported provider",
                ));
            }
        };
        let auth = match body["kind"].as_str() {
            Some("subscription") => {
                json!({"kind":"subscription","config_dir":body["config_dir"],"home":body["home"]})
            }
            Some("api_key") => {
                json!({"kind":"api_key","secret":body["secret"],"env":body["env"],"base_url":body["base_url"]})
            }
            Some("endpoint" | "local_llm") => {
                json!({"kind":"local_llm","base_url":body.get("base_url").or(body.get("endpoint")).cloned().unwrap_or(Value::Null)})
            }
            _ => {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid connection kind",
                ));
            }
        };
        body = json!({"driver":driver,"provider":p,"auth":auth,"on":body.get("on").cloned().unwrap_or(json!("local")),"data_policy":body.get("data_policy").cloned().unwrap_or(json!("no_training")),"show_quota":body.get("show_quota").cloned().unwrap_or(json!(true))});
    }
    serde_json::from_value(body)
        .map_err(|_| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid connection"))
}
/// v2 と Console フォームを受理し、検証・永続化後に表示用接続を返す。
pub async fn put_connection(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    parts: Parts,
    Json(body): Json<Value>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let secret_supplied = body.get("secret").is_some();
    let subscription_secret = body
        .get("secret")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let conn = parse_connection(body)?;
    let config = {
        let mut guard = state.config.write().await;
        if parts.method == axum::http::Method::POST && guard.connections.contains_key(&name) {
            return Err(AppError::new(
                StatusCode::CONFLICT,
                "connection already exists",
            ));
        }
        let mut next = guard.clone();
        next.connections.insert(name.clone(), conn.clone());
        // v2 の認証型にない subscription secret は、移行ツールと同じ参照領域で保持する。
        // 実行時認証の保証には使わず、プローブはファイル・環境変数で判定する。
        let metadata_key = "migration_v1_subscription_secrets";
        if matches!(conn.auth, AuthConfig::Subscription { .. })
            && let Some(secret) = subscription_secret
        {
            let metadata = next
                .settings
                .entry(metadata_key.into())
                .or_insert_with(|| serde_yaml_ng::Value::Mapping(Default::default()));
            let map = metadata.as_mapping_mut().ok_or_else(|| {
                AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid subscription secret references",
                )
            })?;
            map.insert(
                serde_yaml_ng::Value::String(name.clone()),
                serde_yaml_ng::Value::String(secret),
            );
        } else if (secret_supplied || !matches!(conn.auth, AuthConfig::Subscription { .. }))
            && let Some(metadata) = next
                .settings
                .get_mut(metadata_key)
                .and_then(serde_yaml_ng::Value::as_mapping_mut)
        {
            metadata.remove(serde_yaml_ng::Value::String(name.clone()));
        }
        state.write_config(&next).await?;
        *guard = next.clone();
        next
    };
    state.provider_cache.write().await.clear();
    Ok(Json(
        json!({"status":"ok","name":name,"connection":view(&state,&config,&name,&conn).await}),
    ))
}

pub(crate) fn catalog() -> Value {
    let mut map = serde_json::Map::new();
    for (id, provider) in [
        ("claude.agent-sdk", "claude"),
        ("codex.app-server", "codex"),
        ("cli.acp", "print_cli"),
        ("cli.print", "print_cli"),
        ("openai", "openai"),
    ] {
        map.insert(
            id.into(),
            json!({"provider":provider,"places":{"local":{},"child":{},"isolated":{}}}),
        );
    }
    json!({"drivers":map})
}
pub(crate) async fn machine_drivers() -> Value {
    let probes = join_all(
        ["claude", "codex", "cursor", "antigravity", "grok"]
            .iter()
            .map(|p| async move {
                let bin = binary(p);
                (bin.clone(), version(&bin).await)
            }),
    )
    .await;
    let mut map = serde_json::Map::new();
    for (id, index) in [
        ("claude.agent-sdk", 0),
        ("codex.app-server", 1),
        ("cli.acp", 2),
        ("cli.print", 2),
    ] {
        let selected = if index == 2 {
            probes[2..]
                .iter()
                .find(|(_, v)| v.is_some())
                .unwrap_or(&probes[2])
        } else {
            &probes[index]
        };
        let installed = selected.1.is_some();
        map.insert(id.into(),json!({"installed":installed,"available":installed,"cli_binary":if installed {Some(selected.0.to_string_lossy())} else {None},"cli_version":selected.1}));
    }
    map.insert(
        "openai".into(),
        json!({"installed":true,"available":true,"cli_version":null}),
    );
    Value::Object(map)
}
/// 管理対象 CLI の導入状態とフォーム用の公開プロファイルを返す。
pub async fn tools(_admin: RequireAdmin) -> Json<Value> {
    let tools = join_all(managed_grok().into_iter().map(|path| async move { let v = version(&path).await; json!({"profile":"grok-build","provider":"grok","version":path.parent().and_then(|p|p.file_name()).map(|n|n.to_string_lossy()),"installed":v.is_some(),"path":path,"binary_version":v}) })).await;
    Json(
        json!({"tools":tools,"connections":{"claude":{"child_login":true,"host_login":true},"codex":{"child_login":true,"host_login":true},"cursor":{"profile":"cursor-cli","child_login":true,"host_login":true},"antigravity":{"profile":"agy-cli","child_login":true,"host_login":true},"grok":{"profile":"grok-build","child_login":true,"host_login":true}}}),
    )
}
/// 秘密設定は参照または表示用ヒントにし、内部の移行情報を除外する。
pub(crate) fn mask_settings(settings: &kotoyose_domain::Settings) -> Value {
    let mut result = json!(settings);
    let map = result.as_object_mut().expect("settings object");
    map.remove("migration_v1_subscription_secrets");
    mask_setting_values(&mut result);

    result
}

/// Admin + CSRF で全接続を再確認する。`async` では直前の値を残して裏で更新する。
pub async fn refresh(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<RefreshQuery>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    Ok(Json(if query.async_mode {
        state.provider_cache.write().await.mark_stale();
        cached_rows(&state).await
    } else {
        state.provider_cache.write().await.clear();
        probed_rows(&state).await
    }))
}

/// 内部移行情報を除外し、秘密設定をマスクして返す。
pub async fn settings(_admin: RequireAdmin, State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(mask_settings(&state.config.read().await.settings))
}
/// Admin + CSRF で settings の指定キーを更新し、既存のキーを保持する。
pub async fn put_settings(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
    Json(body): Json<Value>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let updates: kotoyose_domain::Settings = serde_json::from_value(body)
        .map_err(|_| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid settings"))?;
    if (parts.uri.path().ends_with("provider-order") || updates.contains_key("provider_order"))
        && !updates.get("provider_order").is_some_and(|v| {
            serde_json::to_value(v)
                .is_ok_and(|v| v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
        })
    {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "provider_order must be an array of strings",
        ));
    }
    let mut guard = state.config.write().await;
    let mut next = guard.clone();
    for (key, value) in updates {
        if value.as_str() == Some("") {
            next.settings.remove(&key);
        } else {
            next.settings.insert(key, value);
        }
    }
    state.write_config(&next).await?;
    *guard = next;
    Ok(Json(
        json!({"status":"ok","settings":mask_settings(&guard.settings),"provider_order":guard.settings.get("provider_order")}),
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, time::Instant};

    fn executable(dir: &std::path::Path, script: &str) -> PathBuf {
        let path = dir.join(format!("fake-cli-{}", uuid::Uuid::new_v4()));
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[tokio::test]
    async fn cursor_checks_exact_boolean_in_the_selected_config_home_and_reports_version() {
        let dir = tempfile::tempdir().unwrap();
        let conn: Connection = serde_json::from_value(json!({"driver":"acp","provider":"cursor-cli","auth":{"kind":"subscription","config_dir":dir.path()}})).unwrap();
        for (value, expected) in [
            ("true", "ok"),
            ("false", "logged_out"),
            ("\"true\"", "logged_out"),
        ] {
            let script = format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo cursor-test-1; else\n[ \"$CURSOR_CONFIG_DIR\" = \"$HOME\" ] || exit 1\nprintf '%s' '{{\"isAuthenticated\":{value}}}'\nfi\n"
            );
            let bin = executable(dir.path(), &script);
            let result = subscription(&conn, &bin).await;
            assert_eq!(result["auth"], expected);
            assert_eq!(result["cli_version"], "cursor-test-1");
        }
        std::fs::write(dir.path().join("auth.json"), b"nonempty").unwrap();
        let result = subscription(&conn, &dir.path().join("unavailable")).await;
        assert_eq!(result["auth"], "ok");
        assert!(result["cli_version"].is_null());
    }

    #[tokio::test]
    async fn unavailable_codex_uses_file_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let conn: Connection = serde_json::from_value(
            json!({"driver":"codex","auth":{"kind":"subscription","config_dir":dir.path()}}),
        )
        .unwrap();
        let bin = dir.path().join("unavailable");
        std::fs::write(dir.path().join("auth.json"), "{}").unwrap();
        let result = subscription(&conn, &bin).await;
        assert_eq!(result["auth"], "ok");
        assert_eq!(result["quota"], json!([]));
        std::fs::remove_file(dir.path().join("auth.json")).unwrap();
        assert_eq!(subscription(&conn, &bin).await["auth"], "logged_out");
    }

    #[tokio::test]
    async fn cli_probe_times_out_and_failed_version_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let bin = executable(dir.path(), "#!/bin/sh\nexec sleep 30\n");
        let start = Instant::now();
        assert!(version(&bin).await.is_none());
        assert!(start.elapsed() < Duration::from_secs(6));
        let bin = executable(dir.path(), "#!/bin/sh\necho fake-version\nexit 1\n");
        assert!(version(&bin).await.is_none());
    }
}

pub(crate) fn mask_inline_secrets(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                let key = key.to_ascii_lowercase();
                if (key == "authorization"
                    || key == "proxy-authorization"
                    || key.contains("key")
                    || key.contains("token")
                    || key.contains("secret")
                    || key.contains("password"))
                    && let Some(text) = value.as_str()
                    && !text.is_empty()
                    && crate::mcp::secret_reference("headers", text).is_none()
                {
                    *value = json!("***");
                } else {
                    mask_inline_secrets(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_inline_secrets),
        _ => {}
    }
}

fn mask_setting_values(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                let key = key.to_ascii_lowercase();
                if ["token", "secret", "password", "api_key", "authorization"]
                    .iter()
                    .any(|part| key.contains(part))
                    && !value.is_object()
                    && !value.is_array()
                {
                    *value = match value.as_str().filter(|s| !s.is_empty()) {
                        Some(s) if s.starts_with("secret:") => {
                            json!({"set":true,"hint":s,"secret":s.strip_prefix("secret:").unwrap()})
                        }
                        Some(s) => {
                            json!({"set":true,"hint":format!("…{}",s.chars().skip(s.chars().count().saturating_sub(4)).collect::<String>())})
                        }
                        None => json!({"set":false}),
                    };
                } else {
                    mask_setting_values(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_setting_values),
        _ => {}
    }
}

#[cfg(test)]
mod audit_mask_tests {
    use super::*;
    #[test]
    fn masks_nested_settings_and_mcp_secrets() {
        let mut value = json!({"mcp":{"env":{"API_KEY":"inline","TOKEN":"secret:ref","EMPTY_TOKEN":""},"headers":{"Authorization":"Bearer inline"}},"array":[{"password":"private"}]});
        mask_inline_secrets(&mut value);
        assert_eq!(value["mcp"]["env"]["API_KEY"], "***");
        assert_eq!(value["mcp"]["env"]["TOKEN"], "secret:ref");
        assert_eq!(value["mcp"]["env"]["EMPTY_TOKEN"], "");
        assert_eq!(value["mcp"]["headers"]["Authorization"], "***");
        assert_eq!(value["array"][0]["password"], "***");
        let mut settings = json!({"nested":{"API_KEY":"inline"}});
        mask_setting_values(&mut settings);
        assert_eq!(settings["nested"]["API_KEY"]["set"], true);
        assert!(!settings.to_string().contains("inline"));
    }
}
