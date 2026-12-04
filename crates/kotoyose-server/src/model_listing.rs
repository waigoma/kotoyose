//! API キー接続のモデル一覧。接続ごとに 10 分キャッシュし、catalog は取得済みの分だけを使う。
//! ACP 接続の一覧は `agent_listing` が同じ作法で扱う。
//!
//! 取得の失敗・遅延・401・非 HTTPS はすべて「一覧なし」として扱い、catalog は同梱カタログと
//! `models:` の上書きだけで開く。鍵は応答にもログにも出さない。

use crate::{
    auth::RequireAdmin,
    error::AppError,
    routes::{
        admin_provider_auth::{ApiRequestError, api_models_get, resolve_secret},
        chat::require_admin_csrf,
    },
    state::AppState,
};
use axum::{Json, extract::State, http::request::Parts};
use kotoyose_domain::{AuthConfig, Connection, resolve::provider_key};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const FRESH_SUCCESS: Duration = Duration::from_secs(10 * 60);
/// 失敗は短く覚え、catalog の表示のたびに取りに行かない。
const FRESH_FAILURE: Duration = Duration::from_secs(60);
/// anthropic の `has_more` が止まらない相手への上限。
const MAX_PAGES: usize = 20;
/// 複数ページの取得全体にかける時間。超えたら「到達不能」として扱う。
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
/// 1 ページの応答本文の上限。
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// 一覧を取れなかった理由。メッセージに鍵・URL を含めない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListError {
    UnknownConnection,
    NotApiKey,
    NoKey,
    InsecureBase,
    Rejected,
    Unreachable,
    BadResponse,
    /// ACP の agent を起動できない (宣言・実行ファイル・隔離の失敗)。
    AgentUnavailable,
    /// ACP の agent が時間内に model を答えなかった、または不正な応答だった。
    AgentFailed,
}

impl ListError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::UnknownConnection => "connection not found",
            Self::NotApiKey => "connection does not use an API key",
            Self::NoKey => "API key is not configured",
            Self::InsecureBase => "API base URL requires HTTPS unless loopback",
            Self::Rejected => "API key rejected",
            Self::Unreachable => "API endpoint unreachable",
            Self::BadResponse => "unexpected model list response",
            Self::AgentUnavailable => "agent could not be started",
            Self::AgentFailed => "agent did not report its models",
        }
    }
}

struct Entry {
    fingerprint: String,
    stored: Instant,
    result: Result<Vec<String>, ListError>,
}

impl Entry {
    fn fresh(&self) -> bool {
        let ttl = if self.result.is_ok() {
            FRESH_SUCCESS
        } else {
            FRESH_FAILURE
        };
        self.stored.elapsed() < ttl
    }
}

/// 接続名ごとの取得結果と、取得中の接続名。
#[derive(Default)]
pub(crate) struct ModelListing {
    entries: Mutex<HashMap<String, Entry>>,
    inflight: Mutex<HashSet<String>>,
    pub(crate) agents: crate::agent_listing::AgentListing,
}

fn fingerprint(connection: &Connection) -> String {
    serde_json::to_string(connection).unwrap_or_default()
}

/// 接続の一覧を取る。`kind: api_key` 以外は取りに行かない。
pub(crate) async fn list_api_models(
    state: &AppState,
    connection_name: &str,
) -> Result<Vec<String>, ListError> {
    let connection = state
        .config
        .read()
        .await
        .connections
        .get(connection_name)
        .cloned()
        .ok_or(ListError::UnknownConnection)?;
    fetch(state, &connection).await
}

async fn fetch(state: &AppState, connection: &Connection) -> Result<Vec<String>, ListError> {
    tokio::time::timeout(FETCH_TIMEOUT, fetch_pages(state, connection))
        .await
        .unwrap_or(Err(ListError::Unreachable))
}

/// 本文を上限まで読む。上限を超える応答は一覧として扱わない。
async fn read_body(mut response: reqwest::Response) -> Result<Value, ListError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_BODY_BYTES as u64)
    {
        return Err(ListError::BadResponse);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ListError::Unreachable)? {
        if body.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(ListError::BadResponse);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| ListError::BadResponse)
}

async fn fetch_pages(state: &AppState, connection: &Connection) -> Result<Vec<String>, ListError> {
    let AuthConfig::ApiKey {
        secret,
        env,
        base_url,
    } = &connection.auth
    else {
        return Err(ListError::NotApiKey);
    };
    let key = resolve_secret(state, secret.as_deref(), env.as_deref())
        .await
        .ok_or(ListError::NoKey)?;
    let provider = provider_key(connection);
    let anthropic = matches!(provider, "claude" | "anthropic");
    let mut ids: Vec<String> = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let mut query = vec![("limit", "1000")];
        if let Some(cursor) = after.as_deref() {
            query.push(("after_id", cursor));
        }
        let response = api_models_get(provider, base_url.as_deref(), &key, &query)
            .await
            .map_err(|error| match error {
                ApiRequestError::InsecureBase => ListError::InsecureBase,
                ApiRequestError::Unreachable => ListError::Unreachable,
            })?;
        let status = response.status();
        if matches!(status.as_u16(), 401 | 403) {
            return Err(ListError::Rejected);
        }
        if !status.is_success() {
            return Err(ListError::Unreachable);
        }
        let body = read_body(response).await?;
        let data = body
            .get("data")
            .and_then(Value::as_array)
            .ok_or(ListError::BadResponse)?;
        ids.extend(
            data.iter()
                .filter_map(|item| item.get("id").and_then(Value::as_str))
                .map(str::to_owned),
        );
        let more = anthropic && body.get("has_more").and_then(Value::as_bool) == Some(true);
        let last = body.get("last_id").and_then(Value::as_str);
        match (more, last) {
            (true, Some(last)) => after = Some(last.to_owned()),
            _ => break,
        }
    }
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(id.clone()));
    Ok(ids)
}

impl ModelListing {
    /// 鍵の値が変わったときに、取得済みの一覧を全て捨てる (指紋は鍵の値を含まないため)。
    pub(crate) fn clear(&self) {
        self.entries.lock().expect("model listing").clear();
    }

    fn store(&self, name: &str, fingerprint: String, result: Result<Vec<String>, ListError>) {
        self.entries.lock().expect("model listing").insert(
            name.to_owned(),
            Entry {
                fingerprint,
                stored: Instant::now(),
                result,
            },
        );
    }
}

/// 取得済みの一覧を provider ごとに合流する。無い・古い接続は裏で取り直し、待たない。
pub(crate) async fn cached_api_models(state: &Arc<AppState>) -> BTreeMap<String, Vec<String>> {
    let connections: Vec<(String, Connection)> = state
        .config
        .read()
        .await
        .connections
        .iter()
        .filter(|(_, connection)| matches!(connection.auth, AuthConfig::ApiKey { .. }))
        .map(|(name, connection)| (name.clone(), connection.clone()))
        .collect();
    let mut merged: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut stale = Vec::new();
    {
        let mut entries = state.model_listing.entries.lock().expect("model listing");
        // 無くなった接続の結果は残さない。
        entries.retain(|name, _| connections.iter().any(|(known, _)| known == name));
        for (name, connection) in connections {
            let print = fingerprint(&connection);
            match entries
                .get(&name)
                .filter(|entry| entry.fingerprint == print)
            {
                Some(entry) => {
                    if let Ok(ids) = &entry.result {
                        merge(&mut merged, provider_key(&connection), ids);
                    }
                    if !entry.fresh() {
                        stale.push((name, connection));
                    }
                }
                None => stale.push((name, connection)),
            }
        }
    }
    for (name, connection) in stale {
        spawn_fetch(state, name, connection);
    }
    merged
}

fn merge(merged: &mut BTreeMap<String, Vec<String>>, provider: &str, ids: &[String]) {
    let target = merged.entry(provider.to_owned()).or_default();
    for id in ids {
        if !target.contains(id) {
            target.push(id.clone());
        }
    }
}

fn spawn_fetch(state: &Arc<AppState>, name: String, connection: Connection) {
    let listing = &state.model_listing;
    if !listing
        .inflight
        .lock()
        .expect("model listing")
        .insert(name.clone())
    {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        // panic しても取得中の印が残らないようにする。
        let _inflight = Inflight {
            state: state.clone(),
            name: name.clone(),
        };
        let result = list_api_models(&state, &name).await;
        if let Err(error) = &result {
            tracing::debug!(connection = %name, error = error.message(), "model listing failed");
        }
        state
            .model_listing
            .store(&name, fingerprint(&connection), result);
    });
}

struct Inflight {
    state: Arc<AppState>,
    name: String,
}

impl Drop for Inflight {
    fn drop(&mut self) {
        if let Ok(mut inflight) = self.state.model_listing.inflight.lock() {
            inflight.remove(&self.name);
        }
    }
}

/// `POST /admin/models/refresh`: キャッシュを捨てて今取り直す。
/// `{providers: {<provider>: 件数}, errors: {<接続>: 理由}}` を返す。
pub(crate) async fn refresh(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    state
        .model_listing
        .entries
        .lock()
        .expect("model listing")
        .clear();
    let connections: Vec<(String, Connection)> = state
        .config
        .read()
        .await
        .connections
        .iter()
        .filter(|(_, connection)| matches!(connection.auth, AuthConfig::ApiKey { .. }))
        .map(|(name, connection)| (name.clone(), connection.clone()))
        .collect();
    let state_ref: &AppState = &state;
    let api = futures_util::future::join_all(connections.iter().map(|entry| async move {
        let name = &entry.0;
        let result = list_api_models(state_ref, name).await;
        if let Err(error) = &result {
            tracing::debug!(connection = %name, error = error.message(), "model listing failed");
        }
        result
    }));
    // agent の探索は API と並べて待つ。各 agent は自分の上限で打ち切られる。
    let (results, (agent_ids, agent_errors)) =
        tokio::join!(api, crate::agent_listing::refresh(&state));
    let mut merged: BTreeMap<String, Vec<String>> = agent_ids;
    let mut errors = agent_errors;
    for ((name, connection), result) in connections.iter().zip(results) {
        match &result {
            Ok(ids) => merge(&mut merged, provider_key(connection), ids),
            Err(error) => {
                errors.insert(name.clone(), json!(error.message()));
            }
        }
        state
            .model_listing
            .store(name, fingerprint(connection), result);
    }
    let providers: BTreeMap<_, _> = merged
        .into_iter()
        .map(|(provider, ids)| (provider, ids.len()))
        .collect();
    Ok(Json(json!({"providers": providers, "errors": errors})))
}
