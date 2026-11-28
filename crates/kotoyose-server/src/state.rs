use std::{path::PathBuf, sync::Arc};

use kotoyose_domain::ConfigV2;
use kotoyose_protocol::ProviderDeclaration;
use kotoyose_storage::{ApiKeyStore, SecretStore, SessionRepository, StoragePool};
use tokio::sync::RwLock;

use crate::auth::{AdminAuthConfig, AdminSessionStore};

/// プロセス内で共有するサーバ状態。
///
/// チャット実行と child hub は Phase 4B でここに足す。この層は runtime に依存しない。
/// `RwLock` は async ハンドラから待つため tokio のロックを使う。
pub struct AppState {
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
    /// メモリまたは渡された pool の上に状態を組む。宣言の提供リストは空で始まる。
    pub fn new(
        config: ConfigV2,
        config_path: Option<PathBuf>,
        pool: StoragePool,
        auth: AdminAuthConfig,
        secrets: Option<SecretStore>,
    ) -> Arc<Self> {
        Arc::new(Self {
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
