use serde::{Deserialize, Serialize};

/// Runtime と streaming transport が共有するイベント。I/O や配信処理は含まない。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TurnEvent {
    TextDelta {
        text: String,
        /// ドライバーが識別できるときのメッセージ内テキストブロック。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        block: Option<String>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<serde_json::Value>,
    },
    ToolResult {
        id: String,
        is_error: bool,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<ToolOutput>,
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
        /// 委譲した子の実行方式。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        /// 委譲した子会話のキー。委譲以外の進捗では付かない。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation_key: Option<String>,
        /// 子が一時的な組み合わせで動いたときの指定。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compose: Option<crate::delegation::ComposeRequest>,
    },
    /// 実際に動かす候補が決まった時点で 1 回出る。combo のときは `combo` に combo 名が入る。
    RunTarget {
        model_ref: String,
        connection: String,
        #[serde(default)]
        combo: Option<String>,
    },
    Usage {
        prompt_tokens: u64,
        completion_tokens: u64,
        cache_read_tokens: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        input_includes_cache: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        cache_read_unknown: bool,
        cache_write_tokens: u64,
        cost_usd: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_window: Option<u64>,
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
/// ツールの実行結果。取得できない詳細は省略する。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ToolOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diffs: Vec<FileDiff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    /// サイズ上限によって詳細の一部が省略されたかを示す。
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
}

/// ファイル単位の変更。取得できた差分形式だけを格納する。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct FileDiff {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unified: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
/// 1 回の permission request にだけ適用する承認結果。
pub enum ApprovalDecision {
    AllowOnce,
    /// 同じ分類の以後の要求を、このターンの間だけ許可する。
    AllowForSession,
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
