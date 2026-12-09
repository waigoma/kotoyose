//! 委譲の権限。`kyd_` の grant は親 turn 1 件に結び付き、API キーは名前で呼べる範囲に限る。
use super::tasks::Mode;
use crate::{routes::chat_turn::DelegatedFrom, routes::chat_turn::TurnOrigin, turns::LiveTurn};
use kotoyose_domain::{ClientPolicy, delegation::ComposeRequest};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

/// grant のトークン接頭辞。伏せ字の対象にもする。
pub const GRANT_PREFIX: &str = "kyd_";

/// grant を提示できる MCP の経路。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GrantChannel {
    Loopback,
    ChildRelay,
}

/// 親 turn に結び付いた委譲の権限。owner と policy は親 turn から決め、ツール入力では受けない。
pub struct Grant {
    pub token: String,
    pub(crate) channel: GrantChannel,
    pub owner: String,
    pub policy: Option<ClientPolicy>,
    pub parent_alias: String,
    pub parent_conversation_key: String,
    pub approvals: bool,
    /// 親が一時的な組み合わせで動いているとき、その指定。保存された alias が無い親の `delegates` と
    /// `team` を現在の設定から引き直すのに使う。
    pub parent_compose: Option<ComposeRequest>,
    parent: OnceLock<Arc<LiveTurn>>,
    revoked: AtomicBool,
}

/// grant の発行に必要な、親 turn から決まる値。
pub struct GrantSpec {
    pub owner: String,
    pub policy: Option<ClientPolicy>,
    pub parent_alias: String,
    pub parent_conversation_key: String,
    pub approvals: bool,
    pub parent_compose: Option<ComposeRequest>,
    /// 委譲された子 turn には grant を発行しない (深さ 1)。
    pub origin: TurnOrigin,
}

impl Grant {
    pub(super) fn issue(spec: GrantSpec, channel: GrantChannel) -> Option<Arc<Self>> {
        if spec.origin.is_child() {
            return None;
        }
        Some(Arc::new(Self {
            token: format!("{GRANT_PREFIX}{}", uuid::Uuid::new_v4().simple()),
            channel,
            owner: spec.owner,
            policy: spec.policy,
            parent_alias: spec.parent_alias,
            parent_conversation_key: spec.parent_conversation_key,
            approvals: spec.approvals,
            parent_compose: spec.parent_compose,
            parent: OnceLock::new(),
            revoked: AtomicBool::new(false),
        }))
    }

    pub(super) fn bind(&self, parent: Arc<LiveTurn>) -> bool {
        self.parent.set(parent).is_ok()
    }

    pub(super) fn parent(&self) -> Option<&Arc<LiveTurn>> {
        self.parent.get()
    }

    /// 親 turn の ID。親に結び付く前は空。
    pub fn parent_turn_id(&self) -> &str {
        self.parent
            .get()
            .map_or("", |parent| parent.turn_id.as_str())
    }

    pub(super) fn revoke(&self) {
        self.revoked.store(true, Ordering::SeqCst);
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked.load(Ordering::SeqCst)
    }
}

/// 呼び出し主体。ツール入力ではなく認証の結果から作る。
#[derive(Clone)]
pub enum Caller {
    Grant(Arc<Grant>),
    ApiKey { name: String, policy: ClientPolicy },
}

/// 子・会話・上限を数える単位。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Scope {
    Conversation { owner: String, key: String },
    Key(String),
}

impl Caller {
    pub(super) fn scope(&self) -> Scope {
        match self {
            Self::Grant(grant) => Scope::Conversation {
                owner: grant.owner.clone(),
                key: grant.parent_conversation_key.clone(),
            },
            Self::ApiKey { name, .. } => Scope::Key(name.clone()),
        }
    }

    pub(super) fn owner(&self) -> &str {
        match self {
            Self::Grant(grant) => &grant.owner,
            Self::ApiKey { name, .. } => name,
        }
    }

    pub(super) fn policy(&self) -> Option<&ClientPolicy> {
        match self {
            Self::Grant(grant) => grant.policy.as_ref(),
            Self::ApiKey { policy, .. } => Some(policy),
        }
    }

    pub(super) fn approvals(&self) -> bool {
        match self {
            Self::Grant(grant) => grant.approvals,
            Self::ApiKey { .. } => false,
        }
    }

    /// 子の interactions.metadata に残す親の情報。API キーには親 turn が無いので、キー名を示す。
    pub(super) fn delegated_from(&self, task_id: String, mode: Mode) -> DelegatedFrom {
        match self {
            Self::Grant(grant) => DelegatedFrom {
                parent_conversation_key: grant.parent_conversation_key.clone(),
                parent_turn_id: grant.parent_turn_id().to_owned(),
                parent_alias: grant.parent_alias.clone(),
                task_id,
                mode: mode.as_str(),
                scope: "grant",
            },
            Self::ApiKey { name, .. } => DelegatedFrom {
                parent_conversation_key: format!("api-key:{name}"),
                parent_turn_id: String::new(),
                parent_alias: name.clone(),
                task_id,
                mode: mode.as_str(),
                scope: "api_key",
            },
        }
    }
}
