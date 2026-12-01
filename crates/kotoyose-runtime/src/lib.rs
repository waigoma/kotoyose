//! 外部 agent、承認、provider 配布物を扱う Rust runtime。
pub mod approvals;
pub mod drivers;
pub mod error;
mod host_acp;
pub mod installer;
pub mod isolation;
pub mod login;
pub mod quota;
pub mod redact;
pub mod sandbox_prompt;
pub mod secure_files;
pub mod skills;
pub mod types;
pub use approvals::{ApprovalRegistry, TurnApprovals};
pub use drivers::{acp::AcpDriver, claude::ClaudeDriver, codex::CodexDriver, openai::OpenAiDriver};
pub use error::RuntimeError;
pub use kotoyose_domain::{ApprovalDecision, TurnEvent};
pub use types::{AgentDriver, RuntimeDispatcher, SessionStateCache, TurnRequest, TurnStream};
