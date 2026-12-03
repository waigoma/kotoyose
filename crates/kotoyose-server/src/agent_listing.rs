//! ACP 接続 (subscription の CLI) のモデル一覧。agent を `session/new` まで起動して model と
//! thought level を読む。プロセスの起動は重いので、成功は 1 時間、失敗は 5 分だけ覚える。
//!
//! catalog は取得済みの分だけを使い、足りなければ裏で取りに行く (待たない)。取れた結果は
//! `ConfigV2::discovered` に差し込み、一覧・effort の検証・turn の解決が同じ値を見る。
//! child 上の接続は Host のプロセスではないため対象外。prompt は一度も送らない。
//! 失敗の理由にコマンドラインや環境の値は含めない。

use crate::{model_listing::ListError, state::AppState};
use kotoyose_domain::{
    Connection, DiscoveredModel, DiscoveredModels, Driver, Placement, bundled_catalog,
    models::normalize_provider, resolve::provider_key,
};
use kotoyose_runtime::{AgentCatalog, RuntimeError};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const FRESH_SUCCESS: Duration = Duration::from_secs(60 * 60);
const FRESH_FAILURE: Duration = Duration::from_secs(5 * 60);
/// refresh が別の取得の終わりを待つ上限。agent 側の上限 (20 秒) より少し長い。
const WAIT_FOR_INFLIGHT: Duration = Duration::from_secs(25);

struct Entry {
    fingerprint: String,
    stored: Instant,
    provider: String,
    /// 最後に取れた一覧。後の失敗では消さない。
    models: Option<Vec<DiscoveredModel>>,
    /// 直近の試行の結果。
    result: Result<(), ListError>,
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

/// 接続名ごとの探索結果と、探索中の接続名。
#[derive(Default)]
pub(crate) struct AgentListing {
    entries: Mutex<HashMap<String, Entry>>,
    inflight: Mutex<HashSet<String>>,
}

impl AgentListing {
    /// 取得済みの model を provider ごとに合流する。
    pub(crate) fn discovered(&self) -> DiscoveredModels {
        let entries = self.entries.lock().expect("agent listing");
        let mut names: Vec<_> = entries.keys().collect();
        names.sort();
        let mut merged = DiscoveredModels::new();
        for name in names {
            let entry = &entries[name];
            let Some(models) = &entry.models else {
                continue;
            };
            let target = merged.entry(entry.provider.clone()).or_default();
            for model in models {
                if !target.iter().any(|known| known.id == model.id) {
                    target.push(model.clone());
                }
            }
        }
        merged
    }
}

/// 探索中の印。panic や中断でも外れる。
struct Slot {
    state: Arc<AppState>,
    name: String,
}

fn try_acquire(state: &Arc<AppState>, name: &str) -> Option<Slot> {
    state
        .model_listing
        .agents
        .inflight
        .lock()
        .expect("agent listing")
        .insert(name.to_owned())
        .then(|| Slot {
            state: state.clone(),
            name: name.to_owned(),
        })
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Ok(mut inflight) = self.state.model_listing.agents.inflight.lock() {
            inflight.remove(&self.name);
        }
    }
}

fn fingerprint(connection: &Connection) -> String {
    serde_json::to_string(connection).unwrap_or_default()
}

/// Host で動く ACP 接続だけを探索の対象にする。
fn listable(connection: &Connection) -> bool {
    connection.driver == Driver::Acp
        && matches!(connection.on, Placement::Local | Placement::Isolated)
}

async fn acp_connections(state: &AppState) -> Vec<(String, Connection)> {
    state
        .config
        .read()
        .await
        .connections
        .iter()
        .filter(|(_, connection)| listable(connection))
        .map(|(name, connection)| (name.clone(), connection.clone()))
        .collect()
}

/// 起動に使う model。宣言の argv が `{model}` を含む agent のため、同梱カタログの先頭を渡す。
fn model_hint(connection: &Connection) -> String {
    let provider = provider_key(connection);
    bundled_catalog()
        .iter()
        .find(|entry| normalize_provider(&entry.provider) == provider)
        .map(|entry| entry.model.clone())
        .unwrap_or_default()
}

fn classify(error: &RuntimeError) -> ListError {
    match error {
        RuntimeError::ProviderError(_) | RuntimeError::IsolationError(_) => {
            ListError::AgentUnavailable
        }
        _ => ListError::AgentFailed,
    }
}

fn to_discovered(catalog: &AgentCatalog) -> Vec<DiscoveredModel> {
    catalog
        .models
        .iter()
        .map(|model| DiscoveredModel {
            id: model.id.clone(),
            label: (model.label != model.id).then(|| model.label.clone()),
            efforts: catalog
                .thought_levels_for(&model.id)
                .iter()
                .map(|level| level.id.clone())
                .collect(),
        })
        .collect()
}

async fn discover(
    state: &AppState,
    connection: &Connection,
    name: &str,
) -> Result<Vec<DiscoveredModel>, ListError> {
    let isolated = connection.on == Placement::Isolated;
    let result = if let Some(driver) = state.drivers.get(name) {
        driver.discover(isolated).await
    } else {
        let mut connection = connection.clone();
        crate::routes::expand_host_auth_paths(&mut connection.auth);
        let declarations = state.declarations.read().await.clone();
        state
            .runtime
            .discover_with_declarations(&connection, &model_hint(&connection), &declarations)
            .await
    };
    match result {
        Ok(catalog) => Ok(to_discovered(&catalog)),
        Err(error) => {
            tracing::debug!(connection = %name, kind = ?classify(&error), "agent model discovery failed");
            Err(classify(&error))
        }
    }
}

async fn run(state: &AppState, name: &str, connection: &Connection) {
    let result = discover(state, connection, name).await;
    let print = fingerprint(connection);
    let agents = &state.model_listing.agents;
    {
        let mut entries = agents.entries.lock().expect("agent listing");
        // 失敗しても、同じ接続で取れていた一覧は捨てない。失敗は報告と再試行の間隔にだけ使う。
        let kept = match (&result, entries.get(name)) {
            (Err(_), Some(old)) if old.fingerprint == print => old.models.clone(),
            _ => None,
        };
        let models = match &result {
            Ok(models) => Some(models.clone()),
            Err(_) => kept,
        };
        entries.insert(
            name.to_owned(),
            Entry {
                fingerprint: print,
                stored: Instant::now(),
                provider: provider_key(connection).to_owned(),
                models,
                result: result.map(|_| ()),
            },
        );
    }
    apply(state).await;
}

/// 取得結果を設定へ差し込む。変わらないときは書かない。
pub(crate) async fn apply(state: &AppState) {
    let discovered = state.model_listing.agents.discovered();
    let mut config = state.config.write().await;
    if config.discovered != discovered {
        config.discovered = discovered;
    }
}

/// catalog の前に呼ぶ。取得済みの結果を設定へ反映し、無い・古い接続は裏で取り直す (待たない)。
pub(crate) async fn sync(state: &Arc<AppState>) {
    let connections = acp_connections(state).await;
    let mut stale = Vec::new();
    {
        let mut entries = state
            .model_listing
            .agents
            .entries
            .lock()
            .expect("agent listing");
        entries.retain(|name, entry| {
            connections.iter().any(|(known, connection)| {
                known == name && fingerprint(connection) == entry.fingerprint
            })
        });
        for (name, connection) in connections {
            if entries.get(&name).is_none_or(|entry| !entry.fresh()) {
                stale.push((name, connection));
            }
        }
    }
    apply(state).await;
    for (name, connection) in stale {
        let Some(slot) = try_acquire(state, &name) else {
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            let _slot = slot;
            run(&state, &name, &connection).await;
        });
    }
}

/// `POST /admin/models/refresh` から呼ぶ。取得済みを捨てて全 ACP 接続を今取り直す。
/// 戻りは provider ごとの model ID と、接続名ごとの失敗理由。
pub(crate) async fn refresh(
    state: &Arc<AppState>,
) -> (
    BTreeMap<String, Vec<String>>,
    serde_json::Map<String, serde_json::Value>,
) {
    let agents = &state.model_listing.agents;
    let connections = acp_connections(state).await;
    futures_util::future::join_all(connections.iter().map(|(name, connection)| async move {
        // 裏の取得が走っていれば、その終わりを待ってから取り直す。同じ接続を二重に起動しない。
        let deadline = Instant::now() + WAIT_FOR_INFLIGHT;
        let slot = loop {
            if let Some(slot) = try_acquire(state, name) {
                break Some(slot);
            }
            if Instant::now() >= deadline {
                break None;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        if let Some(_slot) = slot {
            run(state, name, connection).await;
        }
    }))
    .await;
    let mut ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut errors = serde_json::Map::new();
    {
        let entries = agents.entries.lock().expect("agent listing");
        for (name, _) in &connections {
            match entries.get(name) {
                Some(entry) => {
                    if let Some(models) = &entry.models {
                        let target = ids.entry(entry.provider.clone()).or_default();
                        for model in models {
                            if !target.contains(&model.id) {
                                target.push(model.id.clone());
                            }
                        }
                    }
                    if let Err(error) = &entry.result {
                        errors.insert(name.clone(), error.message().into());
                    }
                }
                None => {
                    errors.insert(name.clone(), ListError::AgentFailed.message().into());
                }
            }
        }
    }
    (ids, errors)
}
