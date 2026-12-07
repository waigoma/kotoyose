//! HTTP を介さずにデタッチ turn を開始する入口。委譲された子 turn がこれを使う。
use super::{chat::prepare, chat_execution::start_detached, chat_headers::Delivery};
use crate::{error::AppError, state::AppState, turns::LiveTurn};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use kotoyose_domain::ClientPolicy;
use kotoyose_protocol::ChatCompletionRequest;
use serde_json::{Value, json};
use std::sync::Arc;

/// turn を始めた経路。
#[derive(Debug, Clone)]
pub enum TurnOrigin {
    Direct,
    /// 通知を渡すための自動起床。
    Wake {
        chain: u32,
    },
    Delegated(DelegatedFrom),
    /// 作成済み worktree から始め、Child 上の場合は実パスを検証したマシンも保持する。
    DelegatedWorktree {
        from: DelegatedFrom,
        child: Option<String>,
        worktree: Value,
    },
}

/// 子 turn を委譲した親の情報。子の interactions.metadata に残る。
#[derive(Debug, Clone)]
pub struct DelegatedFrom {
    pub parent_conversation_key: String,
    pub parent_turn_id: String,
    pub parent_alias: String,
    pub task_id: String,
    pub mode: &'static str,
    pub scope: &'static str,
}

impl TurnOrigin {
    pub(crate) fn is_child(&self) -> bool {
        self.delegated_from().is_some()
    }

    pub(crate) fn delegated_from(&self) -> Option<&DelegatedFrom> {
        match self {
            Self::Direct | Self::Wake { .. } => None,
            Self::Delegated(from) | Self::DelegatedWorktree { from, .. } => Some(from),
        }
    }

    /// interactions.metadata に足すキー。サイドバーの絞り込みは `agent_origin` で子を隠す。
    pub(super) fn metadata(&self) -> Option<Value> {
        use kotoyose_storage::sessions::meta;

        if let Self::Wake { chain } = self {
            return Some(json!({ (meta::TURN_ORIGIN): "wake", (meta::WAKE_CHAIN): chain }));
        }
        self.delegated_from().map(|from| {
            let mut metadata = json!({
                "agent_origin": "subagent",
                "parent_conversation_key": from.parent_conversation_key,
                "parent_turn_id": from.parent_turn_id,
                "delegated_by": from.parent_alias,
                (meta::TASK_ID): from.task_id,
                (meta::MODE): from.mode,
                (meta::SCOPE): from.scope,
            });
            if let Self::DelegatedWorktree { worktree, .. } = self {
                metadata[meta::WORKTREE] = worktree.clone();
            }
            metadata
        })
    }
}

/// `start_turn` への入力。
pub struct TurnStart {
    pub policy: Option<ClientPolicy>,
    pub owner: String,
    pub conversation_key: String,
    pub body: ChatCompletionRequest,
    pub approvals: bool,
    pub origin: TurnOrigin,
    /// alias に指定がないときに使う実行時間の上限。
    pub default_timeout_seconds: Option<u64>,
}

/// デタッチ開始の結果。自動起床では通知なしを通常の終了として扱える。
#[derive(Debug)]
pub enum StartFailure {
    Busy,
    NothingToDeliver,
    Http(AppError),
}

impl From<AppError> for StartFailure {
    fn from(error: AppError) -> Self {
        Self::Http(error)
    }
}

/// HTTP の detached と同じ検査・会話の予約・記録を通して turn を開始する。
/// 組み合わせの指定 (`body.selection`) は管理側 (`policy` なし) だけが使える。
pub async fn start_turn(state: Arc<AppState>, start: TurnStart) -> Result<Arc<LiveTurn>, AppError> {
    try_start_turn(state, start)
        .await
        .map_err(|failure| match failure {
            StartFailure::Busy => AppError::new(
                StatusCode::CONFLICT,
                "A turn is already running in this conversation.",
            ),
            StartFailure::NothingToDeliver => {
                AppError::new(StatusCode::CONFLICT, "No notices to deliver.")
            }
            StartFailure::Http(error) => error,
        })
}

/// 会話の競合と通知なしを区別できるデタッチ開始口。
pub async fn try_start_turn(
    state: Arc<AppState>,
    start: TurnStart,
) -> Result<Arc<LiveTurn>, StartFailure> {
    try_start_reserved_turn(state, start, None).await
}

/// 直近の親設定を保護するために取得済みの会話予約を引き継ぐ。
pub(crate) async fn try_start_reserved_turn(
    state: Arc<AppState>,
    start: TurnStart,
    lease: Option<crate::turns::ConversationLease>,
) -> Result<Arc<LiveTurn>, StartFailure> {
    let TurnStart {
        policy,
        owner,
        conversation_key,
        body,
        approvals,
        origin,
        default_timeout_seconds,
    } = start;
    if policy.is_some() && body.selection.is_some() {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "selection is not available for API keys",
        )
        .into());
    }
    if conversation_key.is_empty() {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "conversation_key is required",
        )
        .into());
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-conversation-key",
        HeaderValue::from_str(&conversation_key).map_err(|_| {
            AppError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "conversation_key is not a valid header value",
            )
        })?,
    );
    if approvals {
        headers.insert("x-kotoyose-approvals", HeaderValue::from_static("1"));
    }
    let mut execution = prepare(
        state,
        policy,
        owner,
        headers,
        body,
        Delivery::Detached,
        origin,
    )
    .await?;
    execution.default_timeout_seconds = default_timeout_seconds;
    start_detached(execution, lease)
        .await
        .map(|launched| launched.turn)
}

#[cfg(test)]
mod delegation_tests {
    use super::*;

    #[test]
    fn delegated_metadata_records_task_id_mode_and_scope() {
        let origin = TurnOrigin::Delegated(DelegatedFrom {
            parent_conversation_key: "parent".into(),
            parent_turn_id: "turn".into(),
            parent_alias: "boss".into(),
            task_id: "task".into(),
            mode: "async",
            scope: "grant",
        });
        let metadata = origin.metadata().unwrap();
        assert_eq!(metadata["delegation_task_id"], "task");
        assert_eq!(metadata["delegation_mode"], "async");
        assert_eq!(metadata["delegation_scope"], "grant");
    }
}
