use crate::{child_hub::ChildHub, error::AppError};
use kotoyose_runtime::{AgentDriver, ApprovalRegistry, RuntimeDispatcher};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

/// Pool 候補の直近の失敗・利用時刻。cooldown 中の候補は新規実行から除外する。
#[derive(Default, Clone, serde::Serialize)]
pub struct PoolRuntimeState {
    pub cooldown_until: Option<chrono::DateTime<chrono::Utc>>,
    pub last_error: Option<String>,
    pub last_used: Option<chrono::DateTime<chrono::Utc>>,
}

use kotoyose_domain::ConfigV2;
use kotoyose_protocol::ProviderDeclaration;
use kotoyose_storage::{ApiKeyStore, SecretStore, SessionRepository, StoragePool};
use tokio::sync::RwLock;

use crate::auth::{AdminAuthConfig, AdminSessionStore};

/// プロセス内で共有するサーバ状態。
///
/// Runtime と transport の共有状態を保持する。
/// `RwLock` は async ハンドラから待つため tokio のロックを使う。
pub struct AppState {
    pub runtime: Arc<RuntimeDispatcher>,
    pub approvals: Arc<ApprovalRegistry>,
    pub(crate) approval_owners: std::sync::Mutex<HashMap<String, String>>,
    pub child_hub: Arc<ChildHub>,
    pub pool_state: Arc<RwLock<HashMap<String, PoolRuntimeState>>>,
    pub drivers: HashMap<String, Arc<dyn AgentDriver>>,
    pub config: Arc<RwLock<ConfigV2>>,
    pub config_path: Option<PathBuf>,
    pub sessions: Arc<SessionRepository>,
    pub api_keys: Arc<ApiKeyStore>,
    pub secrets: Arc<RwLock<Option<SecretStore>>>,
    pub auth: Arc<AdminAuthConfig>,
    pub admin_sessions: Arc<AdminSessionStore>,
    pub declarations: Arc<RwLock<Vec<ProviderDeclaration>>>,
}

impl AppState {
    /// 現在の設定を検証し、設定パスがあれば同じディレクトリ内で原子的に保存する。
    pub async fn persist_config(&self) -> Result<(), AppError> {
        let config = self.config.read().await;
        self.write_config(&config).await
    }

    pub(crate) async fn write_config(&self, config: &ConfigV2) -> Result<(), AppError> {
        let yaml = config.to_yaml_string()?;
        if let Some(path) = &self.config_path {
            let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
            let result = async {
                use tokio::io::AsyncWriteExt;
                let mut options = tokio::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                options.mode(0o600);
                let mut file = options.open(&temporary).await?;
                if let Ok(metadata) = tokio::fs::metadata(path).await {
                    file.set_permissions(metadata.permissions()).await?;
                }
                file.write_all(yaml.as_bytes()).await?;
                file.sync_all().await?;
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
        Ok(())
    }
    /// メモリまたは渡された pool の上に状態を組む。宣言の提供リストは空で始まる。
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
        Arc::new(Self {
            runtime: Arc::new(RuntimeDispatcher::default()),
            approvals: Arc::new(ApprovalRegistry::default()),
            approval_owners: std::sync::Mutex::new(HashMap::new()),
            child_hub: Arc::new(ChildHub::default()),
            pool_state: Arc::new(RwLock::new(HashMap::new())),
            drivers,
            config: Arc::new(RwLock::new(config)),
            config_path,
            sessions: Arc::new(SessionRepository::new(pool.clone())),
            api_keys: Arc::new(ApiKeyStore::new(pool)),
            secrets: Arc::new(RwLock::new(secrets)),
            auth: Arc::new(auth),
            admin_sessions: Arc::new(AdminSessionStore::default()),
            declarations: Arc::new(RwLock::new(Vec::new())),
        })
    }
}
