use crate::{
    RuntimeError, TurnApprovals,
    drivers::{acp::AcpDriver, claude::ClaudeDriver, codex::CodexDriver, openai::OpenAiDriver},
};
use async_trait::async_trait;
use futures_util::{Stream, StreamExt};
use kotoyose_domain::{ApprovalMode, Connection, Driver, McpServer, Surface, TurnEvent};
use kotoyose_protocol::ChatMessage;
use std::{
    collections::{BTreeMap, HashMap},
    pin::Pin,
    sync::{Arc, Mutex},
};

/// 解決済みの turn 入力。秘密は Debug やイベントに出力しない。
#[derive(Clone)]
pub struct TurnRequest {
    pub conversation_key: String,
    pub alias_name: String,
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub cwd: Option<String>,
    pub reasoning_effort: Option<String>,
    pub surface: Surface,
    pub approval: ApprovalMode,
    pub timeout_seconds: u64,
    pub resume_session_id: Option<String>,
    pub system_prompt: Option<String>,
    pub mcps: BTreeMap<String, McpServer>,
    pub resolved_secret: Option<String>,
    pub approvals: Option<Arc<TurnApprovals>>,
    pub isolated: bool,
    /// 隔離実行で sandbox に読み取り専用で公開するディレクトリ (この turn の skill 展開先)。
    /// 隔離しない実行では使わない。
    pub read_only_mounts: Vec<crate::skills::ReadOnlyMount>,
}
/// 破棄すると実行中の turn を取り消すイベント列。
pub type TurnStream = Pin<Box<dyn Stream<Item = TurnEvent> + Send>>;
/// 外部 agent の 1 turn を開始する境界。
#[async_trait]
pub trait AgentDriver: Send + Sync {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError>;
}
/// 会話キーに対応する再開 ID を保持する。永続化は呼び出し側の責務。
#[derive(Default)]
pub struct SessionStateCache(Mutex<HashMap<String, String>>);
impl SessionStateCache {
    /// 未登録の会話は None。
    pub fn get(&self, key: &str) -> Option<String> {
        self.0.lock().expect("session mutex").get(key).cloned()
    }
    /// 正常完了で得た再開 ID を更新する。
    pub fn insert(&self, key: String, id: String) {
        self.0.lock().expect("session mutex").insert(key, id);
    }
    /// 明示リセット時に再開 ID を破棄する。
    pub fn remove(&self, key: &str) {
        self.0.lock().expect("session mutex").remove(key);
    }
}
/// Connection の driver を選び、正常完了時の ID を cache する。
#[derive(Default)]
pub struct RuntimeDispatcher {
    pub sessions: Arc<SessionStateCache>,
    /// provider ID ごとの検証済み managed command。
    pub acp_commands: BTreeMap<String, Vec<String>>,
}
impl RuntimeDispatcher {
    /// PATH と既定データディレクトリから ACP コマンドを探索して構築する。
    pub fn with_host_acp_discovery() -> Self {
        let mut dispatcher = Self::default();
        dispatcher.discover_host_acp_commands(None);
        dispatcher
    }

    /// PATH と tools/grok/*/grok を探索する。既存の provider 設定は保持する。
    pub fn discover_host_acp_commands(&mut self, kotoyose_data_dir: Option<&std::path::Path>) {
        for names in [
            &["cursor", "cursor-cli"][..],
            &["agy", "agy-cli", "antigravity", "antigravity-cli"][..],
            &["grok", "grok-cli", "grok-build"][..],
        ] {
            let found = names
                .iter()
                .find_map(|name| crate::isolation::find_executable(name));
            let found = found.or_else(|| {
                if names[0] != "grok" {
                    return None;
                }
                let dir = kotoyose_data_dir
                    .map(std::path::Path::to_path_buf)
                    .or_else(|| {
                        std::env::var_os("HOME").map(|home| {
                            std::path::PathBuf::from(home).join(".local/share/kotoyose")
                        })
                    })?;
                let mut entries: Vec<_> = std::fs::read_dir(dir.join("tools/grok"))
                    .ok()?
                    .filter_map(Result::ok)
                    .map(|entry| entry.path().join("grok"))
                    .collect();
                entries.sort();
                entries
                    .into_iter()
                    .find_map(|path| path.to_str().and_then(crate::isolation::find_executable))
            });
            if let Some(path) = found {
                for alias in names {
                    self.acp_commands
                        .entry((*alias).into())
                        .or_insert_with(|| vec![path.to_string_lossy().into_owned(), "acp".into()]);
                }
            }
        }
    }

    /// ローカル / 隔離接続を開始する。child は専用 executor へ委ねる。
    pub async fn run_turn(
        &self,
        connection: &Connection,
        mut req: TurnRequest,
    ) -> Result<TurnStream, RuntimeError> {
        if !matches!(
            connection.on,
            kotoyose_domain::Placement::Local | kotoyose_domain::Placement::Isolated
        ) {
            return Err(RuntimeError::IsolationError(
                "non-local placement requires an external executor".into(),
            ));
        }
        req.isolated |= connection.on == kotoyose_domain::Placement::Isolated;
        let driver: Box<dyn AgentDriver> = match connection.driver {
            Driver::Openai => Box::new(OpenAiDriver::new(connection.auth.clone())),
            Driver::Claude => Box::new(ClaudeDriver::new(connection.auth.clone())),
            Driver::Codex => Box::new(CodexDriver::new(connection.auth.clone())),
            Driver::Acp => Box::new(AcpDriver::with_auth(
                self.acp_commands
                    .get(connection.provider.as_deref().unwrap_or_default())
                    .cloned()
                    .ok_or_else(|| {
                        RuntimeError::ProviderError("ACP managed command is not configured".into())
                    })?,
                connection.auth.clone(),
            )),
        };
        self.run_with_driver(driver.as_ref(), req).await
    }
    /// 注入した driver で実行し、Done を消費した時点で再開 ID を保存する。
    pub async fn run_with_driver(
        &self,
        driver: &dyn AgentDriver,
        mut req: TurnRequest,
    ) -> Result<TurnStream, RuntimeError> {
        if req.resume_session_id.is_none() {
            req.resume_session_id = self.sessions.get(&req.conversation_key);
        }
        let key = req.conversation_key.clone();
        let cache = self.sessions.clone();
        let mut stream = driver.run_turn(req).await?;
        Ok(Box::pin(async_stream::stream! {
            while let Some(event) = stream.next().await {
                if let TurnEvent::Done { runtime_session_id: Some(id), .. } = &event {
                    cache.insert(key.clone(), id.clone());
                }
                yield event;
            }
        }))
    }
}
