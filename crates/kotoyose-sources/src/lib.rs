//! スキルと MCP のインポート元を扱う。

mod accounting;
pub mod archive;
pub mod bundle;
pub mod error;
pub mod github;
pub mod http;
pub mod local;
pub mod marketplace;
pub mod mcp_json;
pub mod model;
pub mod npm;
pub mod policy;
pub mod release;
pub mod service;
pub mod tree;

pub use service::{LocalReader, SourceClient};
pub use tree::skill_digest;
