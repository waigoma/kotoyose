//! orchestrator の turn と委譲の接続。`kotoyose` MCP を渡す条件、grant の発行、親 turn への結び付け、
//! どの経路でも grant を残さない失効をまとめる。
use super::{
    chat_context::ExecutionContext, chat_headers::Delivery, chat_selection::Composition,
    chat_turn::TurnOrigin,
};
use crate::{
    delegation::{Delegation, Grant, GrantSpec},
    turns::LiveTurn,
};
use kotoyose_domain::{
    Alias, McpServer, Placement,
    delegation::{ComposeRequest, RESERVED_MCP},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};

/// turn が委譲の呼び出し元になれるか。委譲先か team を持ち、Host で動き (bwrap は host の
/// ネットワークを共有する)、孫を作らない (深さ 1) 直接の turn で、`LiveTurn` を持つ detached だけ。
/// 子機の orchestrator は v2.3 で扱う。
pub(super) fn orchestrates(
    alias: &Alias,
    origin: &TurnOrigin,
    delivery: Delivery,
    restricted: bool,
) -> bool {
    (!alias.delegates.is_empty() || alias.team.is_some())
        && !matches!(alias.place, Placement::Child(_))
        && !origin.is_child()
        && delivery == Delivery::Detached
        && !restricted
}

/// 一時的な組み合わせで動く親の指定。保存された alias が無い親の `delegates` と `team` を引き直すのに使う。
/// combo の候補は、その候補 (モデル参照と effort) の組み合わせとして返す。
pub(super) fn parent_compose(execution: &ExecutionContext, name: &str) -> Option<ComposeRequest> {
    let approval = execution
        .body
        .selection
        .as_ref()
        .and_then(|selection| selection.approval);
    if let Some(target) = execution
        .combo
        .as_ref()
        .and_then(|run| run.targets.get(name))
    {
        return Some(ComposeRequest {
            approval: approval.or(target.request.approval),
            ..target.request.clone()
        });
    }
    match &execution.composition {
        Composition::Named => None,
        Composition::Adhoc {
            model,
            toolset,
            place,
            ..
        } => Some(ComposeRequest {
            model: model.clone(),
            effort: execution
                .body
                .selection
                .as_ref()
                .and_then(|selection| selection.effort.clone())
                .or_else(|| execution.body.reasoning_effort.clone()),
            toolset: toolset.clone(),
            place: place.clone(),
            approval,
        }),
    }
}

/// 渡す `kotoyose` MCP の定義。
pub(super) fn mcp_entry(url: &str, grant: &Grant) -> (String, McpServer) {
    (
        RESERVED_MCP.to_owned(),
        McpServer::Http {
            url: url.to_owned(),
            headers: BTreeMap::from([(
                "Authorization".to_owned(),
                format!("Bearer {}", grant.token),
            )]),
        },
    )
}

enum Binding {
    /// 親の `LiveTurn` がまだ無い。発行した grant はここで待つ。
    Waiting(Vec<Arc<Grant>>),
    Bound(Weak<LiveTurn>),
}

/// 1 回の実行 (pool の複数候補を含む) が発行した grant。`LiveTurn` の作成時に親へ結び付け、
/// 結び付く前に実行が捨てられたら、待っていた grant をすべて失効させる。
/// 結び付いた grant は親が終わった時に `Delegation::attach` が失効させる。
pub(super) struct TurnGrants {
    service: Arc<Delegation>,
    binding: Mutex<Binding>,
}

impl TurnGrants {
    pub(super) fn new(service: Arc<Delegation>) -> Arc<Self> {
        Arc::new(Self {
            service,
            binding: Mutex::new(Binding::Waiting(Vec::new())),
        })
    }

    /// 子 turn には発行しない (`None`)。親が決まっていれば、すぐ結び付ける。
    pub(super) fn issue(&self, spec: GrantSpec) -> Option<Arc<Grant>> {
        let grant = self.service.issue(spec)?;
        match &mut *self.binding.lock().unwrap() {
            Binding::Waiting(waiting) => waiting.push(grant.clone()),
            Binding::Bound(parent) => match parent.upgrade() {
                Some(parent) => self.service.attach(&grant, parent),
                None => self.service.revoke(&grant.token),
            },
        }
        Some(grant)
    }

    /// 親の `LiveTurn` が作られたら、待っている grant を結び付ける。
    pub(super) fn bind(&self, parent: &Arc<LiveTurn>) {
        let mut binding = self.binding.lock().unwrap();
        if matches!(*binding, Binding::Bound(_)) {
            return;
        }
        let Binding::Waiting(waiting) =
            std::mem::replace(&mut *binding, Binding::Bound(Arc::downgrade(parent)))
        else {
            return;
        };
        for grant in waiting {
            self.service.attach(&grant, parent.clone());
        }
    }
}

impl Drop for TurnGrants {
    fn drop(&mut self) {
        if let Binding::Waiting(waiting) = &*self.binding.lock().unwrap() {
            for grant in waiting {
                self.service.revoke(&grant.token);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::turns::{TurnMeta, TurnRegistry};
    use kotoyose_domain::TurnEvent;

    fn spec(origin: TurnOrigin) -> GrantSpec {
        GrantSpec {
            owner: "admin".into(),
            policy: None,
            parent_alias: "boss".into(),
            parent_conversation_key: "conversation".into(),
            approvals: false,
            parent_compose: None,
            origin,
        }
    }

    fn orchestrator() -> Alias {
        Alias {
            delegates: vec!["worker".into()],
            ..Default::default()
        }
    }

    #[test]
    fn only_direct_detached_host_orchestrators_get_the_mcp() {
        let direct = TurnOrigin::Direct;
        assert!(orchestrates(
            &orchestrator(),
            &direct,
            Delivery::Detached,
            false
        ));
        assert!(!orchestrates(
            &Alias::default(),
            &direct,
            Delivery::Detached,
            false
        ));
        let team = Alias {
            team: Some(kotoyose_domain::TeamFrame {
                models: Vec::new(),
                toolsets: Vec::new(),
                places: Vec::new(),
                max_approval: kotoyose_domain::approval::DEFAULT_PRESET,
            }),
            ..Default::default()
        };
        assert!(orchestrates(&team, &direct, Delivery::Detached, false));
        let on_child = Alias {
            place: Placement::Child("gpu".into()),
            ..orchestrator()
        };
        assert!(!orchestrates(&on_child, &direct, Delivery::Detached, false));
        let isolated = Alias {
            place: Placement::Isolated,
            ..orchestrator()
        };
        assert!(orchestrates(&isolated, &direct, Delivery::Detached, false));
        assert!(!orchestrates(
            &orchestrator(),
            &direct,
            Delivery::Attached,
            false
        ));
        assert!(!orchestrates(
            &orchestrator(),
            &direct,
            Delivery::Detached,
            true
        ));
        let child = TurnOrigin::Delegated(crate::routes::chat_turn::DelegatedFrom {
            parent_conversation_key: "p".into(),
            parent_turn_id: "t".into(),
            parent_alias: "boss".into(),
        });
        assert!(!orchestrates(
            &orchestrator(),
            &child,
            Delivery::Detached,
            false
        ));
    }

    #[tokio::test]
    async fn a_dropped_run_revokes_grants_that_never_found_a_parent() {
        let service = Arc::new(Delegation::default());
        let grants = TurnGrants::new(service.clone());
        let grant = grants.issue(spec(TurnOrigin::Direct)).unwrap();
        assert!(service.caller_for_token(&grant.token).is_some());
        drop(grants);
        assert!(service.caller_for_token(&grant.token).is_none());
    }

    #[tokio::test]
    async fn a_bound_grant_ends_with_its_parent_turn_and_a_child_run_gets_none() {
        let service = Arc::new(Delegation::default());
        let registry = TurnRegistry::default();
        let lease = registry.reserve("admin", "conversation").unwrap();
        let parent = registry.start_reserved(
            TurnMeta {
                owner: "admin".into(),
                conversation_key: "conversation".into(),
                interaction_id: 1,
                model: "boss".into(),
                request_id: "request".into(),
                context_breakdown: None,
                requested_pool: None,
                origin_child: false,
            },
            lease,
            |_, _| {
                Box::pin(futures_util::stream::iter([TurnEvent::Done {
                    runtime_session_id: None,
                    finish_reason: "stop".into(),
                }]))
            },
        );
        let grants = TurnGrants::new(service.clone());
        let early = grants.issue(spec(TurnOrigin::Direct)).unwrap();
        grants.bind(&parent);
        // 結び付いた後に発行した grant (pool の後続候補) もすぐ親に結び付く。
        let late = grants.issue(spec(TurnOrigin::Direct)).unwrap();
        drop(grants);
        parent.wait_end().await;
        for grant in [&early, &late] {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while service.caller_for_token(&grant.token).is_some() {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("revoked once the parent turn ended");
        }
        let child = TurnOrigin::Delegated(crate::routes::chat_turn::DelegatedFrom {
            parent_conversation_key: "p".into(),
            parent_turn_id: "t".into(),
            parent_alias: "boss".into(),
        });
        let grants = TurnGrants::new(service);
        assert!(grants.issue(spec(child)).is_none());
    }
}
