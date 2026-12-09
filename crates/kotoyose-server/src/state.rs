use crate::{child_hub::ChildHub, error::AppError};
use kotoyose_runtime::{AgentDriver, ApprovalRegistry, RuntimeDispatcher};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub(crate) const DEFAULT_APPROVAL_TIMEOUT_SECONDS: u64 = 1800;

/// Pool 候補の直近の失敗・利用時刻。cooldown 中の候補は新規実行から除外する。
#[derive(Default, Clone, serde::Serialize)]
pub struct PoolRuntimeState {
    pub cooldown_until: Option<chrono::DateTime<chrono::Utc>>,
    pub last_error: Option<String>,
    pub last_used: Option<chrono::DateTime<chrono::Utc>>,
}

use kotoyose_domain::ConfigV2;
use kotoyose_protocol::ProviderDeclaration;
use kotoyose_storage::{
    ApiKeyStore, LibraryStore, ProjectStore, SecretStore, SessionRepository, SourceStore,
    StoragePool, TagStore,
};
use tokio::sync::RwLock;

use crate::auth::{AdminAuthConfig, AdminSessionStore};

/// プロセス内で共有するサーバ状態。
///
/// Runtime と transport の共有状態を保持する。
/// `RwLock` は async ハンドラから待つため tokio のロックを使う。
pub struct AppState {
    pub host_update: Arc<crate::host_update::HostUpdate>,
    pub work: Arc<crate::work_gauge::WorkGauge>,
    pub(crate) login_sessions: crate::routes::admin_login::LoginSessions,
    pub(crate) mcp_status: RwLock<crate::routes::mcp_status::StatusCache>,
    pub(crate) mcp_check_slots: tokio::sync::Semaphore,
    pub(crate) auth_failures: RwLock<HashMap<String, std::time::Instant>>,
    pub(crate) provider_cache: RwLock<crate::routes::probe_cache::ProbeCache>,
    /// 裏で確認中の接続キー。同じ確認の二重起動を防ぐ。
    pub(crate) probe_inflight: tokio::sync::Mutex<HashSet<String>>,
    /// API キー接続のモデル一覧 (接続ごとに 10 分キャッシュ)。
    pub(crate) model_listing: crate::model_listing::ModelListing,
    pub runtime: Arc<RuntimeDispatcher>,
    pub approvals: Arc<ApprovalRegistry>,
    pub(crate) approval_owners: std::sync::Mutex<HashMap<String, String>>,
    /// Child パッケージの公開先。起動前にテスト用ディレクトリへ差し替え可能。
    pub update_dir: PathBuf,
    pub child_hub: Arc<ChildHub>,
    /// TLS リスナーと管理 API が共有する v1 永続レジストリ。
    pub child_registry: std::sync::RwLock<Option<Arc<crate::child_registry::ChildRegistry>>>,
    pub pool_state: Arc<RwLock<HashMap<String, PoolRuntimeState>>>,
    pub drivers: HashMap<String, Arc<dyn AgentDriver>>,
    /// ブラウザー接続から独立したターンを保持する。
    pub turns: Arc<crate::turns::TurnRegistry>,
    /// 委譲の grant・子 turn・作業フォルダの排他。
    pub delegation: Arc<crate::delegation::Delegation>,
    /// 子 turn の CLI が自分へ届く `/v1/mcp` の URL。待ち受けが決まってから 1 度だけ設定する。
    /// 未設定なら orchestrator の turn に `kotoyose` MCP を渡さない。
    self_url: std::sync::OnceLock<String>,
    pub config: Arc<RwLock<ConfigV2>>,
    pub config_path: Option<PathBuf>,
    pub sessions: Arc<SessionRepository>,
    /// プロジェクト項目。セッションと同じ接続先・同じメモリを使い、削除時の紐付け解除を揃える。
    pub projects: Arc<ProjectStore>,
    /// 項目のタグ。項目の削除・改名と同じ接続先を使い、MCP/Prompt/Skill は改名でタグを移す。
    pub tags: Arc<TagStore>,
    pub api_keys: Arc<ApiKeyStore>,
    /// 管理型 Prompt / Skill の本文。PostgreSQL 未設定時はプロセス内にのみ保持する。
    pub library: Arc<LibraryStore>,
    pub source_store: Arc<SourceStore>,
    pub source_client: Arc<kotoyose_sources::SourceClient>,
    /// Host turn の skill 展開先 (`<dir>/<content-hash>/<skill>/`)。CLI の自動探索パスや作業場所の外に置く。
    pub skill_cache_dir: PathBuf,
    pub secrets: Arc<RwLock<Option<SecretStore>>>,
    pub auth: Arc<AdminAuthConfig>,
    pub admin_sessions: Arc<AdminSessionStore>,
    pub declarations_dir: PathBuf,
    pub declarations: Arc<RwLock<Vec<ProviderDeclaration>>>,
}

impl AppState {
    /// 永続レジストリに登録済みの Child を取得する。
    pub(crate) fn registered_children(&self) -> Vec<serde_json::Value> {
        self.child_registry
            .read()
            .expect("child registry slot")
            .as_ref()
            .map(|registry| registry.children())
            .unwrap_or_default()
    }

    /// 待ち受けアドレスから、同じ機械の CLI が使う `/v1/mcp` の URL を決める。2 回目以降の設定は無視する。
    pub fn set_self_url(&self, bound: std::net::SocketAddr) {
        let _ = self.self_url.set(crate::routes::mcp_server::mcp_url(bound));
    }

    pub(crate) fn self_url(&self) -> Option<&str> {
        self.self_url.get().map(String::as_str)
    }

    /// 現在の設定を検証し、設定パスがあれば同じディレクトリ内で原子的に保存する。
    pub async fn persist_config(&self) -> Result<(), AppError> {
        let mut guard = self.config.write().await;
        *guard = self.commit_config(guard.clone()).await?;
        Ok(())
    }

    /// 呼び出し元が設定の書き込みロックを保持し、成功時に戻り値を公開する。
    pub(crate) async fn commit_config(&self, config: ConfigV2) -> Result<ConfigV2, AppError> {
        let (mut config, yaml) = config.into_materialized_yaml()?;
        // 保存しない取得結果は、設定を差し替えても消さない。
        config.discovered = self.model_listing.agents.discovered();
        if let Some(path) = &self.config_path {
            let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
            let result = async {
                let permissions = tokio::fs::metadata(path)
                    .await
                    .ok()
                    .map(|m| m.permissions());
                write_config_file(&temporary, yaml.as_bytes(), permissions).await?;
                if config.uses_components() {
                    backup_legacy_config(path).await?;
                }
                tokio::fs::rename(&temporary, path).await
            }
            .await;
            if result.is_err() {
                let _ = tokio::fs::remove_file(&temporary).await;
            }
            result.map_err(|_| {
                AppError::new(
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    "config write failed",
                )
            })?;
        }
        Ok(config)
    }
    /// メモリまたは渡された pool の上に状態を組む。Host の保存済み宣言も読み込む。
    pub fn new(
        config: ConfigV2,
        config_path: Option<PathBuf>,
        pool: StoragePool,
        auth: AdminAuthConfig,
        secrets: Option<SecretStore>,
    ) -> Arc<Self> {
        Self::with_drivers(config, config_path, pool, auth, secrets, HashMap::new())
    }

    /// 接続名をキーに driver を注入する。未指定の接続は標準 dispatcher を使う。
    pub fn with_drivers(
        config: ConfigV2,
        config_path: Option<PathBuf>,
        pool: StoragePool,
        auth: AdminAuthConfig,
        secrets: Option<SecretStore>,
        drivers: HashMap<String, Arc<dyn AgentDriver>>,
    ) -> Arc<Self> {
        let declarations_dir = host_declarations_dir();
        let approval_timeout_seconds = match config.approval_timeout_seconds() {
            Ok(seconds) => seconds.unwrap_or(DEFAULT_APPROVAL_TIMEOUT_SECONDS),
            Err(_) => {
                // 不正な値を受け取ったら、承認待ちを延長せず期限切れにする。
                tracing::warn!("invalid approval_timeout_seconds; using zero seconds");
                0
            }
        };
        let approvals = Arc::new(ApprovalRegistry::new(Duration::from_secs(
            approval_timeout_seconds,
        )));
        let sessions = Arc::new(SessionRepository::new(pool.clone()));
        Arc::new(Self {
            host_update: Arc::new(crate::host_update::HostUpdate::new(
                crate::host_update::executable(),
                kotoyose_sources::http::SourceHttp::new(
                    kotoyose_sources::policy::Endpoints::releases(),
                    kotoyose_sources::policy::Limits::DEFAULT,
                ),
                crate::host_update::REPOSITORY.into(),
                std::env::var_os("INVOCATION_ID").is_some()
                    || std::env::var("KOTOYOSE_SUPERVISED").as_deref() == Ok("1"),
            )),
            work: Arc::default(),
            login_sessions: Default::default(),
            mcp_status: Default::default(),
            mcp_check_slots: tokio::sync::Semaphore::new(4),
            auth_failures: Default::default(),
            provider_cache: Default::default(),
            probe_inflight: Default::default(),
            model_listing: Default::default(),
            runtime: Arc::new(RuntimeDispatcher::with_host_acp_discovery()),
            approvals: approvals.clone(),
            approval_owners: std::sync::Mutex::new(HashMap::new()),
            update_dir: crate::child_update::directory(),
            child_hub: Arc::new(ChildHub::default()),
            child_registry: std::sync::RwLock::new(None),
            pool_state: Arc::new(RwLock::new(HashMap::new())),
            drivers,
            turns: Arc::new(crate::turns::TurnRegistry::with_approvals(approvals)),
            delegation: Arc::new(crate::delegation::Delegation::new(sessions.clone())),
            self_url: std::sync::OnceLock::new(),
            config: Arc::new(RwLock::new(config)),
            config_path,
            projects: Arc::new(ProjectStore::new((*sessions).clone())),
            tags: Arc::new(TagStore::new(pool.clone())),
            sessions,
            library: Arc::new(LibraryStore::new(pool.clone())),
            source_store: Arc::new(SourceStore::new(pool.clone())),
            source_client: Arc::new(kotoyose_sources::SourceClient::new(
                kotoyose_sources::policy::Endpoints::public(),
            )),
            skill_cache_dir: skill_cache_dir(),
            api_keys: Arc::new(ApiKeyStore::new(pool)),
            secrets: Arc::new(RwLock::new(secrets)),
            auth: Arc::new(auth),
            admin_sessions: Arc::new(AdminSessionStore::default()),
            declarations: Arc::new(RwLock::new(load_declarations_from(&declarations_dir))),
            declarations_dir,
        })
    }
}

async fn write_config_file(
    path: &Path,
    bytes: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).await?;
    let result = async {
        if let Some(permissions) = permissions {
            file.set_permissions(permissions).await?;
        }
        file.write_all(bytes).await?;
        file.sync_all().await
    }
    .await;
    if result.is_err() {
        drop(file);
        let _ = tokio::fs::remove_file(path).await;
    }
    result
}

async fn backup_legacy_config(path: &Path) -> std::io::Result<()> {
    use std::io::ErrorKind;

    let mut backup = path.as_os_str().to_owned();
    backup.push(".v2.1.bak");
    let backup = PathBuf::from(backup);
    match tokio::fs::symlink_metadata(&backup).await {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let original = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let already_components = std::str::from_utf8(&original)
        .ok()
        .and_then(|yaml| ConfigV2::from_yaml_str(yaml).ok())
        .is_some_and(|config| config.uses_components());
    if already_components {
        return Ok(());
    }

    let temporary = backup.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = async {
        write_config_file(&temporary, &original, None).await?;
        publish_config_backup(&temporary, &backup, &original).await
    }
    .await;
    let _ = tokio::fs::remove_file(&temporary).await;
    result
}

async fn publish_config_backup(
    temporary: &Path,
    backup: &Path,
    original: &[u8],
) -> std::io::Result<()> {
    use std::io::ErrorKind;

    // ハードリンクを使えない場合も、排他的に作成して既存の退避を保持する。
    match tokio::fs::hard_link(temporary, backup).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(_) => match write_config_file(backup, original, None).await {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
            result => result,
        },
    }
}

/// `KOTOYOSE_SKILL_CACHE_DIR` を優先し、既定は他の Host 状態と同じ `~/.local/share/kotoyose/skill-cache`。
fn skill_cache_dir() -> PathBuf {
    std::env::var_os("KOTOYOSE_SKILL_CACHE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local/share/kotoyose/skill-cache")
        })
}

fn host_declarations_dir() -> PathBuf {
    std::env::var_os("KOTOYOSE_PROVIDER_DECLARATIONS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local/share/kotoyose/provider-declarations")
        })
}

pub(crate) fn load_declarations_from(path: &std::path::Path) -> Vec<ProviderDeclaration> {
    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "cannot read provider declarations");
            return Vec::new();
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) if entry.path().extension().is_some_and(|ext| ext == "json") => {
                paths.push(entry.path())
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "cannot read provider declaration entry"),
        }
    }
    paths.sort();
    let mut declarations: Vec<ProviderDeclaration> = Vec::new();
    for path in paths {
        let parsed = std::fs::read(&path)
            .map_err(anyhow::Error::from)
            .and_then(|raw| {
                kotoyose_protocol::parse_declaration(&raw).map_err(anyhow::Error::from)
            });
        match parsed {
            Ok(row)
                if !declarations
                    .iter()
                    .any(|old| old.id == row.id || old.profile_id == row.profile_id) =>
            {
                declarations.push(row)
            }
            Ok(_) => tracing::warn!(path = %path.display(), "duplicate provider declaration"),
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "invalid provider declaration")
            }
        }
    }
    declarations
}

pub(crate) fn persist_declaration(
    dir: &std::path::Path,
    id: &str,
    declaration: Option<&ProviderDeclaration>,
) -> Result<(), crate::error::AppError> {
    let save = || -> std::io::Result<()> {
        use std::io::Write;
        if id.is_empty() || id.contains('/') || id.contains('\\') || id == "." || id == ".." {
            return Err(std::io::Error::other("invalid declaration id"));
        }
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir)?;
        let target = dir.join(format!("{id}.json"));
        let mut stale = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path == target {
                continue;
            }
            if let Ok(raw) = std::fs::read(&path)
                && let Ok(row) = kotoyose_protocol::parse_declaration(&raw)
                && (row.id == id || declaration.is_some_and(|new| new.profile_id == row.profile_id))
            {
                stale.push(path);
            }
        }
        // Keep originals so a failed cleanup can restore the prior disk state.
        let mut originals = Vec::new();
        for path in stale.iter().chain(std::iter::once(&target)) {
            match std::fs::read(path) {
                Ok(raw) => originals.push((path.clone(), raw)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        let atomic_write = |path: &std::path::Path, raw: &[u8]| -> std::io::Result<()> {
            let temp = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
            let result = (|| {
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = options.open(&temp)?;
                file.write_all(raw)?;
                file.sync_all()?;
                std::fs::rename(&temp, path)
            })();
            let _ = std::fs::remove_file(temp);
            result
        };
        let result = (|| {
            if let Some(row) = declaration {
                atomic_write(&target, row.document.as_bytes())?;
            } else {
                stale.push(target.clone());
            }
            for path in &stale {
                match std::fs::remove_file(path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        })();
        if result.is_err() {
            for (path, raw) in originals {
                atomic_write(&path, &raw)?;
            }
        }
        result
    };
    save().map_err(|e| {
        crate::error::AppError::new(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to persist provider declaration: {e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn host_declarations_load_original_documents_and_skip_invalid_files() {
        let directory = tempfile::tempdir().unwrap();
        let expected = kotoyose_protocol::bundled_declarations().remove(0);
        std::fs::write(directory.path().join("valid.json"), &expected.document).unwrap();
        std::fs::write(directory.path().join("broken.json"), b"{}").unwrap();
        std::fs::write(directory.path().join("ignored.txt"), b"{}").unwrap();
        super::persist_declaration(directory.path(), &expected.id, Some(&expected)).unwrap();
        assert!(!directory.path().join("valid.json").exists());
        let loaded = super::load_declarations_from(directory.path());
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, expected.id);
        assert_eq!(loaded[0].sha256, expected.sha256);
        assert_eq!(loaded[0].document, expected.document);
        super::persist_declaration(directory.path(), &expected.id, None).unwrap();
        assert!(super::load_declarations_from(directory.path()).is_empty());
        assert!(super::load_declarations_from(&directory.path().join("missing")).is_empty());
    }
}

#[cfg(test)]
mod config_backup_tests {
    use super::publish_config_backup;

    #[tokio::test]
    async fn backup_link_collision_keeps_existing_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let temporary = dir.path().join("temporary");
        let backup = dir.path().join("config.yml.v2.1.bak");
        std::fs::write(&temporary, b"candidate").unwrap();
        std::fs::write(&backup, b"existing backup").unwrap();
        publish_config_backup(&temporary, &backup, b"candidate")
            .await
            .unwrap();
        assert_eq!(std::fs::read(&backup).unwrap(), b"existing backup");
    }

    #[tokio::test]
    async fn backup_uses_exclusive_copy_when_link_fails() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        let backup = dir.path().join("config.yml.v2.1.bak");
        publish_config_backup(&missing, &backup, b"candidate")
            .await
            .unwrap();
        assert_eq!(std::fs::read(&backup).unwrap(), b"candidate");
        publish_config_backup(&missing, &backup, b"later candidate")
            .await
            .unwrap();
        assert_eq!(std::fs::read(&backup).unwrap(), b"candidate");
    }
}
