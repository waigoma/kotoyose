//! Kotoyose v2 の HTTP サーバ。
//!
//! 管理コンソール、管理 API、API キーで絞った読み取りを提供する。
//! Runtime と ChildHub を通じたチャット、承認、セッション継続を提供する。

mod agent_listing;
mod auth;
mod child_delegation;
pub mod child_hub;
mod child_hub_folders;
mod child_hub_skills;
pub mod child_mtls;
pub mod child_registry;
mod child_relay;
mod child_update;
mod console;
pub mod delegation;
pub mod error;
pub mod host_update;
mod library;
mod linked_paths;
mod mcp;
pub mod mcp_bridge;
mod model_listing;
mod router;
mod routes;
mod sources;
mod state;
pub mod turns;
pub mod work_gauge;

/// 委譲など、HTTP を介さない turn の開始口。
pub mod turn_start {
    pub use crate::routes::chat_turn::{
        DelegatedFrom, StartFailure, TurnOrigin, TurnStart, start_turn, try_start_turn,
    };
}

pub use auth::AdminAuthConfig;
pub use child_hub::ChildHub;
pub use child_hub_folders::ChildFolderError;
pub use child_hub_skills::ChildSkillError;
pub use console::console_version;
pub use router::build_router;
pub use routes::admin_providers::warm_provider_cache;
/// 起動時に 1 度呼ぶ。ACP 接続のモデル探索を裏で始める (待たない)。
pub async fn warm_agent_models(state: std::sync::Arc<AppState>) {
    agent_listing::sync(&state).await;
}
pub use state::{AppState, PoolRuntimeState};

pub(crate) const ADMIN_OWNER: &str = "admin";
