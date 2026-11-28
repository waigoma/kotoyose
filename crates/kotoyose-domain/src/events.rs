use serde::{Deserialize, Serialize};

/// Runtime と streaming transport が共有するイベント。I/O や配信処理は含まない。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TurnEvent {
    TextDelta {
        text: String,
    },
    ThinkingDelta {
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        kind: String,
        title: String,
        status: String,
    },
    ToolResult {
        id: String,
        is_error: bool,
        summary: String,
    },
    PermissionRequest {
        request_id: String,
        tool_call_id: String,
        title: String,
        tool_kind: String,
    },
    SubagentProgress {
        id: String,
        alias: String,
        status: String,
        summary: Option<String>,
    },
    Usage {
        prompt_tokens: u64,
        completion_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
        cost_usd: Option<f64>,
    },
    Done {
        runtime_session_id: Option<String>,
        finish_reason: String,
    },
    Error {
        code: String,
        message: String,
        retryable: bool,
    },
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
/// 1 回の permission request にだけ適用する承認結果。
pub enum ApprovalDecision {
    AllowOnce,
    RejectOnce,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
/// 会話の再利用・生成の状態。永続化や通知自体は担当しない。
pub enum SessionEvent {
    CacheHit,
    Resumed,
    Created,
    First,
}
