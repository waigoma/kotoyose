//! 終了通知に応じて、直近の設定で親の会話を自動起床する。
use super::Delegation;
use crate::{
    ADMIN_OWNER, AppState,
    routes::chat_turn::{StartFailure, TurnOrigin, TurnStart, try_start_reserved_turn},
    turns::ConversationLease,
};
use kotoyose_domain::{BackgroundSettings, ConfigV2 as Config, Machine, Placement};
use kotoyose_storage::meta;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

/// 親のターンを同じ条件で再開するための設定の写し。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnSettings {
    pub model: String,
    pub selection: Option<Value>,
    pub reasoning_effort: Option<String>,
    pub cwd: Option<String>,
    pub approvals: bool,
}

impl TurnSettings {
    fn selected(&self, field: &str) -> Option<&str> {
        self.selection.as_ref()?.get(field)?.as_str()
    }

    fn alias<'a>(&self, config: &'a Config) -> Option<&'a kotoyose_domain::Alias> {
        self.selected("model")
            .and_then(|model| config.aliases.get(model))
            .or_else(|| config.aliases.get(&self.model))
    }
}

/// 組み合わせの toolset を優先し、得られない設定は alias と既定値で補う。
pub(crate) fn parent_background(config: &Config, settings: &TurnSettings) -> BackgroundSettings {
    settings
        .selected("toolset")
        .and_then(|name| config.toolsets.get(name))
        .and_then(|toolset| toolset.background.clone())
        .or_else(|| {
            settings
                .alias(config)
                .and_then(|alias| alias.background.clone())
        })
        .unwrap_or_default()
}

/// 選択した place または alias の実行先から Child 名を返す。
pub(crate) fn parent_child_machine(config: &Config, settings: &TurnSettings) -> Option<String> {
    let alias = settings.alias(config);
    let place = settings.selected("place").or_else(|| {
        alias?
            .compose
            .as_ref()
            .map(|compose| compose.place.as_str())
    });
    if let Some(place) = place.and_then(|name| config.places.get(name)) {
        return match &place.on {
            Machine::Host => None,
            Machine::Child(name) => Some(name.clone()),
        };
    }
    match &alias?.place {
        Placement::Child(name) => Some(name.clone()),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct WakeState {
    last: Option<(TurnSettings, u32)>,
    chain_stopped: bool,
    error: Option<String>,
}

impl Delegation {
    /// 管理者の親ターンが起動した時点で設定と連続回数を更新する。
    pub(crate) fn parent_started(
        &self,
        owner: &str,
        key: &str,
        settings: TurnSettings,
        chain: u32,
    ) -> Option<WakeState> {
        if self.is_forgotten(owner, key) {
            return None;
        }
        self.wakes.lock().unwrap().insert(
            (owner.into(), key.into()),
            WakeState {
                last: Some((settings, chain)),
                ..Default::default()
            },
        )
    }

    /// 起動に失敗した親ターンの設定を、会話予約の保持中に元へ戻す。
    pub(crate) fn restore_parent(&self, owner: &str, key: &str, previous: Option<WakeState>) {
        let mut wakes = self.wakes.lock().unwrap();
        let conversation = (owner.into(), key.into());
        if let Some(previous) = previous {
            wakes.insert(conversation, previous);
        } else {
            wakes.remove(&conversation);
        }
    }

    /// 次の送信まで表示する連続上限と起動失敗の状態を返す。
    pub fn wake_status(&self, owner: &str, key: &str) -> (bool, Option<String>) {
        self.wakes
            .lock()
            .unwrap()
            .get(&(owner.into(), key.into()))
            .map(|wake| (wake.chain_stopped, wake.error.clone()))
            .unwrap_or_default()
    }

    pub(super) fn record_wake_error(&self, owner: &str, key: &str, error: String) {
        self.wakes
            .lock()
            .unwrap()
            .entry((owner.into(), key.into()))
            .or_default()
            .error = Some(error);
    }

    /// 何も保留せず失敗も残さない会話の設定を忘れる。次の起床は保存済みの行から読む。
    pub(super) fn prune_wake(&self, owner: &str, key: &str) {
        let conversation = (owner.into(), key.into());
        if self
            .notices
            .lock()
            .unwrap()
            .pending
            .contains_key(&conversation)
        {
            return;
        }
        let mut wakes = self.wakes.lock().unwrap();
        if wakes
            .get(&conversation)
            .is_some_and(|wake| wake.error.is_none() && !wake.chain_stopped)
        {
            wakes.remove(&conversation);
        }
    }

    /// 管理者の会話に起床対象があれば、デタッチ起動を試みる。
    pub fn try_wake(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        owner: &str,
        key: &str,
    ) -> Option<tokio::task::JoinHandle<()>> {
        if owner != ADMIN_OWNER || state.work.is_draining() || !self.should_wake(owner, key) {
            return None;
        }
        let (delegation, state, owner, key) = (
            self.clone(),
            state.clone(),
            owner.to_owned(),
            key.to_owned(),
        );
        Some(tokio::spawn(async move {
            // 設定を読んでから起動するまで送信や削除を防ぐ。
            if let Ok(lease) = state.turns.reserve(&owner, &key) {
                delegation.wake_reserved(state, &owner, &key, lease).await;
            }
        }))
    }

    pub(super) async fn wake_reserved(
        &self,
        state: Arc<AppState>,
        owner: &str,
        key: &str,
        lease: ConversationLease,
    ) {
        if state.work.is_draining() || !self.should_wake(owner, key) {
            return;
        }
        let conversation = (owner.to_owned(), key.to_owned());
        let (settings, chain) = match self.last_parent(owner, key).await {
            Ok(last) => last,
            Err(error) => {
                self.record_wake_error(owner, key, error);
                return;
            }
        };
        let (limit, child) = {
            let config = state.config.read().await;
            (
                parent_background(&config, &settings).auto_wake,
                parent_child_machine(&config, &settings),
            )
        };
        if limit == 0 {
            return;
        }
        if chain >= limit {
            self.wakes
                .lock()
                .unwrap()
                .entry(conversation)
                .or_default()
                .chain_stopped = true;
            return;
        }
        let body = serde_json::from_value(json!({
            "model": settings.model,
            "selection": settings.selection,
            "cwd": settings.cwd,
            "reasoning_effort": settings.reasoning_effort,
            "stream": true,
            "messages": [{"role": "user", "content": ""}],
        }));
        let body = match body {
            Ok(body) => body,
            Err(error) => {
                self.record_wake_error(owner, key, error.to_string());
                return;
            }
        };
        let start = TurnStart {
            policy: None,
            owner: owner.into(),
            conversation_key: key.into(),
            body,
            approvals: settings.approvals,
            origin: TurnOrigin::Wake { chain: chain + 1 },
            default_timeout_seconds: None,
        };
        // 起動前の失敗を書き込むまで、次の送信や削除を防ぐ。
        if let Err(StartFailure::Http(error)) =
            try_start_reserved_turn(state, start, Some(lease.clone())).await
        {
            tracing::debug!(?child, reason = %error.detail, "parent wake could not start");
            self.record_wake_error(owner, key, error.detail);
        }
    }

    pub(super) async fn last_parent(
        &self,
        owner: &str,
        key: &str,
    ) -> Result<(TurnSettings, u32), String> {
        if let Some(last) = self
            .wakes
            .lock()
            .unwrap()
            .get(&(owner.into(), key.into()))
            .and_then(|wake| wake.last.clone())
        {
            return Ok(last);
        }
        let row = self
            .sessions
            .latest_parent_turn(owner, key)
            .await
            .map_err(|error| error.to_string())?
            .ok_or("No previous parent turn.")?;
        settings_from_record(&row)
    }
}

/// 保存した起床ターンだけが直前の連続回数を引き継ぐ。
pub(super) fn settings_from_record(
    row: &kotoyose_storage::InteractionRecord,
) -> Result<(TurnSettings, u32), String> {
    let settings = serde_json::from_value(row.metadata[meta::TURN_SETTINGS].clone())
        .map_err(|error| format!("Invalid parent turn settings: {error}"))?;
    let chain = if row.metadata[meta::TURN_ORIGIN] == "wake" {
        row.metadata[meta::WAKE_CHAIN].as_u64().unwrap_or(0)
    } else {
        0
    };
    Ok((settings, u32::try_from(chain).unwrap_or(u32::MAX)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> TurnSettings {
        TurnSettings {
            model: "boss".into(),
            selection: None,
            reasoning_effort: None,
            cwd: None,
            approvals: false,
        }
    }

    #[test]
    fn an_idle_conversation_keeps_no_wake_entry() {
        let delegation = Delegation::default();
        let notice = |id: &str| crate::delegation::Notice {
            task_id: id.into(),
            label: "worker".into(),
            conversation_id: "child".into(),
            status: crate::delegation::TaskStatus::Completed,
            text: String::new(),
            error: None,
            worktree: None,
            wake: true,
        };
        delegation.parent_started("admin", "idle", settings(), 0);
        delegation.prune_wake("admin", "idle");
        assert!(delegation.wakes.lock().unwrap().is_empty());

        delegation.parent_started("admin", "pending", settings(), 0);
        delegation.notify("admin", "pending", notice("a"));
        delegation.prune_wake("admin", "pending");
        delegation.parent_started("admin", "failed", settings(), 0);
        delegation.record_wake_error("admin", "failed", "boom".into());
        delegation.prune_wake("admin", "failed");
        assert_eq!(delegation.wakes.lock().unwrap().len(), 2);
    }

    #[test]
    fn compose_parent_honours_its_toolset_background() {
        let mut config = Config::default();
        config.toolsets.insert(
            "manual".into(),
            kotoyose_domain::Toolset {
                background: Some(BackgroundSettings {
                    auto_wake: 0,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        config.places.insert(
            "remote".into(),
            serde_json::from_value(json!({"on": "child:worker"})).unwrap(),
        );
        let settings = TurnSettings {
            model: "adhoc:test".into(),
            selection: Some(json!({"model": "combo", "toolset": "manual", "place": "remote"})),
            reasoning_effort: None,
            cwd: None,
            approvals: false,
        };
        assert_eq!(parent_background(&config, &settings).auto_wake, 0);
        assert_eq!(
            parent_child_machine(&config, &settings).as_deref(),
            Some("worker")
        );
    }
}
