//! Kotoyose v2 の HTTP サーバ。
//!
//! 管理コンソール、管理 API、API キーで絞った読み取りを提供する。
//! チャット実行と child hub は Phase 4B で `AppState` に接続する。

mod auth;
mod console;
mod error;
mod router;
mod routes;
mod state;

pub use auth::AdminAuthConfig;
pub use console::console_version;
pub use router::build_router;
pub use state::AppState;
