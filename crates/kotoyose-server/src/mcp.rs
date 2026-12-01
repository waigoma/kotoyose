//! MCP 設定の秘密値の扱いと接続確認。
//!
//! headers / env の `secret:NAME` と、headers の `<Scheme> secret:NAME` を解決する。
use crate::{error::AppError, state::AppState};
use axum::http::StatusCode;
use kotoyose_domain::McpServer;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// UI が値の代わりに受け取る伏せ字。PUT で同じ値を送ると保存済みの値を保持する。
pub(crate) const MASK: &str = "***";
/// 接続確認全体の時間上限。
pub(crate) const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const PROTOCOL_VERSION: &str = "2025-06-18";
const MAX_TOOLS_LISTED: usize = 50;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// headers / env のキーと値。stdio は env、http / sse は headers。
pub(crate) fn values(server: &McpServer) -> (&'static str, &BTreeMap<String, String>) {
    match server {
        McpServer::Stdio { env, .. } => ("env", env),
        McpServer::Http { headers, .. } | McpServer::Sse { headers, .. } => ("headers", headers),
    }
}

pub(crate) fn values_mut(server: &mut McpServer) -> &mut BTreeMap<String, String> {
    match server {
        McpServer::Stdio { env, .. } => env,
        McpServer::Http { headers, .. } | McpServer::Sse { headers, .. } => headers,
    }
}

/// section に応じた参照名と省略可能な認証 scheme を返す。不正な形式は直接値。
pub(crate) fn secret_reference<'a>(
    kind: &str,
    value: &'a str,
) -> Option<(&'a str, Option<&'a str>)> {
    fn name(value: &str) -> Option<&str> {
        value
            .strip_prefix("secret:")
            .filter(|n| !n.is_empty() && !n.chars().any(char::is_whitespace))
    }
    if let Some(name) = name(value) {
        return Some((name, None));
    }
    if kind != "headers" {
        return None;
    }
    let (scheme, reference) = value.split_once(' ')?;
    if !(1..=32).contains(&scheme.len())
        || !scheme.as_bytes()[0].is_ascii_alphabetic()
        || !scheme
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return None;
    }
    name(reference).map(|name| (name, Some(scheme)))
}

/// 秘密値らしい env のキー。stdio の env は名前で判断し、headers は常に伏せる。
fn sensitive_env_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["key", "token", "secret", "password", "auth", "credential"]
        .iter()
        .any(|part| key.contains(part))
}

fn masks(kind: &str, key: &str, value: &str) -> bool {
    !value.is_empty()
        && secret_reference(kind, value).is_none()
        && (kind == "headers" || sensitive_env_key(key))
}

/// 管理 API 向けに MCP 定義を伏せる。http / sse の headers の直接値はすべて、
/// stdio の env は秘密値らしいキーの直接値を `***` にする。`secret:` 参照はそのまま返す。
pub(crate) fn masked_mcps(mcps: &BTreeMap<String, McpServer>) -> Value {
    let mut out = Map::new();
    for (name, server) in mcps {
        let mut server = server.clone();
        let (kind, _) = values(&server);
        for (key, value) in values_mut(&mut server).iter_mut() {
            if masks(kind, key, value) {
                *value = MASK.into();
            }
        }
        out.insert(
            name.clone(),
            serde_json::to_value(&server).unwrap_or(Value::Null),
        );
    }
    Value::Object(out)
}

/// headers / env の各値の種別。値そのものは含めない。
///
/// `{name: {"env"|"headers": {KEY: {kind:"direct"|"secret", secret?:NAME, set:bool, masked:bool}}}}`
pub(crate) fn value_views(mcps: &BTreeMap<String, McpServer>) -> Value {
    let mut out = Map::new();
    for (name, server) in mcps {
        let (kind, map) = values(server);
        let mut fields = Map::new();
        for (key, value) in map {
            let view = match secret_reference(kind, value) {
                Some((secret, prefix)) => {
                    let mut view =
                        json!({"kind":"secret","secret":secret,"set":true,"masked":false});
                    if let Some(prefix) = prefix {
                        view["prefix"] = json!(prefix);
                    }
                    view
                }
                None => {
                    json!({"kind":"direct","set":!value.is_empty(),"masked":masks(kind, key, value)})
                }
            };
            fields.insert(key.clone(), view);
        }
        out.insert(name.clone(), json!({ kind: fields }));
    }
    Value::Object(out)
}

/// 参照されている Secrets 名 (重複なし)。
pub(crate) fn secret_references(server: &McpServer) -> BTreeSet<String> {
    let (kind, map) = values(server);
    map.values()
        .filter_map(|v| secret_reference(kind, v).map(|(name, _)| name))
        .map(str::to_owned)
        .collect()
}

/// `secret:NAME` を Secrets から解決した値へ置き換え、解決した値を返す (出力の秘匿対象に加える)。
/// 参照先がない、または Secrets が未設定の場合は失敗にする。
pub(crate) async fn resolve_secrets(
    state: &AppState,
    mcp: &str,
    server: &mut McpServer,
) -> Result<Vec<String>, AppError> {
    resolve_secrets_checked(state, mcp, server)
        .await
        .map_err(|error| match error {
            SecretError::Missing(name) => AppError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("MCP '{mcp}' references missing secret '{name}'"),
            ),
            SecretError::Unconfigured(_) => AppError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("MCP '{mcp}' references secrets but the secret store is not configured"),
            ),
            SecretError::Store(error) => error,
        })
}

pub(crate) enum SecretError {
    Missing(String),
    Unconfigured(String),
    Store(AppError),
}
impl From<AppError> for SecretError {
    fn from(error: AppError) -> Self {
        Self::Store(error)
    }
}

pub(crate) async fn resolve_secrets_checked(
    state: &AppState,
    mcp: &str,
    server: &mut McpServer,
) -> Result<Vec<String>, SecretError> {
    let names = secret_references(server);
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let guard = state.secrets.read().await;
    let store = guard.as_ref().ok_or_else(|| {
        SecretError::Unconfigured(names.first().expect("nonempty references").clone())
    })?;
    let mut resolved = BTreeMap::new();
    for name in names {
        let value = store
            .get_async(&name)
            .await
            .map_err(|_| {
                AppError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("MCP '{mcp}' secret '{name}' could not be read"),
                )
            })?
            .filter(|v| !v.is_empty())
            .ok_or_else(|| SecretError::Missing(name.clone()))?;
        resolved.insert(name, value);
    }
    let kind = values(server).0;
    for value in values_mut(server).values_mut() {
        if let Some((name, prefix)) = secret_reference(kind, value) {
            let secret = &resolved[name];
            *value = match prefix {
                Some(prefix) => format!("{prefix} {secret}"),
                None => secret.clone(),
            };
        }
    }
    Ok(resolved.into_values().collect())
}

/// 複数の MCP をまとめて解決する。戻り値は出力の秘匿対象。
pub(crate) async fn resolve_all(
    state: &AppState,
    mcps: &mut BTreeMap<String, McpServer>,
) -> Result<Vec<String>, AppError> {
    let mut secrets = Vec::new();
    for (name, server) in mcps.iter_mut() {
        secrets.extend(resolve_secrets(state, name, server).await?);
    }
    Ok(secrets)
}

/// move-secrets で使う Secrets 名の基底。`mcp-<name>-<key-slug>`。
pub(crate) fn secret_name_base(mcp: &str, key: &str) -> String {
    let mut slug = String::new();
    for c in key.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "value" } else { slug };
    let mut name = format!("mcp-{mcp}-{slug}");
    name.truncate(120);
    name
}

// ---------------------------------------------------------------------------
// 接続確認

mod check;
pub(crate) use check::{CheckCategory, check, transport};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_syntax_is_exact_and_header_only() {
        for scheme in ["Bearer", "Basic", "Token", "X-1", &"A".repeat(32)] {
            let value = format!("{scheme} secret:x");
            assert_eq!(
                secret_reference("headers", &value),
                Some(("x", Some(scheme)))
            );
            assert_eq!(secret_reference("env", &value), None);
        }
        for value in [
            "Bearer  secret:x",
            "secret:x extra",
            " Bearer secret:x",
            "1a secret:x",
            "A_ secret:x",
            "Bearer secret:",
            "secret:x\n",
            &format!("{} secret:x", "A".repeat(33)),
        ] {
            assert_eq!(secret_reference("headers", value), None, "{value:?}");
        }
        assert_eq!(secret_reference("env", "secret:x"), Some(("x", None)));
    }

    #[tokio::test]
    async fn resolution_returns_bare_secret_for_output_guard_and_preserves_literals() {
        let dir = tempfile::tempdir().unwrap();
        let store = kotoyose_storage::SecretStore::new(dir.path().join("secrets.json"), [7; 32]);
        store.set("x", "bare-token", None).unwrap();
        let state = AppState::new(
            Default::default(),
            None,
            kotoyose_storage::StoragePool::memory(),
            crate::auth::AdminAuthConfig::new("admin", Some("test".into())),
            Some(store),
        );
        let mut servers = BTreeMap::from([
            ("http".into(), serde_json::from_value(json!({"type":"http","url":"http://localhost","headers":{"Auth":"Bearer secret:x","Bad":"Bearer  secret:x","Extra":"secret:x extra"}})).unwrap()),
            ("stdio".into(), serde_json::from_value(json!({"type":"stdio","command":"sh","env":{"PREFIX":"Bearer secret:x","REF":"secret:x"}})).unwrap()),
        ]);
        assert_eq!(
            secret_references(&servers["http"]),
            BTreeSet::from(["x".into()])
        );
        let output_secrets = resolve_all(&state, &mut servers).await.unwrap();
        assert_eq!(output_secrets, ["bare-token", "bare-token"]);
        let headers = values(&servers["http"]).1;
        assert_eq!(headers["Auth"], "Bearer bare-token");
        assert_eq!(headers["Bad"], "Bearer  secret:x");
        assert_eq!(headers["Extra"], "secret:x extra");
        assert_eq!(values(&servers["stdio"]).1["PREFIX"], "Bearer secret:x");
        assert_eq!(values(&servers["stdio"]).1["REF"], "bare-token");
    }
}
