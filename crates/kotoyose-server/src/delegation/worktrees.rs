//! 委譲の worktree を実行先で作成し、終了結果に付ける。
use super::{ToolError, target::Resolved};
use crate::{child_hub::ChildFeature, state::AppState};
use kotoyose_domain::{ClientPolicy, Machine, Place};
use kotoyose_protocol::{WORKTREE_FEATURE, WorktreeCreate, WorktreeFinish, worktree_kinds};
use kotoyose_runtime::worktree::{self, Created, Finished};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) struct Worktree {
    pub created: Created,
    machine: Machine,
}

pub(super) struct Request {
    place: Place,
    cwd: Option<String>,
    client_roots: Option<Vec<String>>,
}

impl Request {
    pub fn new(
        resolved: &Resolved,
        cwd: Option<String>,
        policy: Option<&ClientPolicy>,
    ) -> Result<Self, ToolError> {
        if resolved.workspaces.is_empty()
            || !resolved.workspaces.iter().all(|space| {
                space.writes()
                    && space.connection_allows_workspace
                    && policy.is_none_or(|policy| {
                        policy.places.contains(&space.placement)
                            && kotoyose_domain::policy::ceiling_allowed(policy, space.ceiling)
                    })
            })
        {
            return Err(ToolError("worktree needs an agent that can write".into()));
        }
        let place = resolved.place.clone().ok_or_else(|| {
            ToolError(format!(
                "{} has no place with folder roots; cwd is not accepted",
                resolved.label
            ))
        })?;
        let cwd = cwd.or_else(|| {
            resolved
                .workspaces
                .first()
                .and_then(|space| space.cwd.clone())
        });
        let mut place = place;
        let mut cwd = cwd;
        let mut client_roots = policy.map(|p| p.workspace_roots.clone());
        if place.on == Machine::Host {
            cwd.iter_mut()
                .chain(&mut place.roots)
                .chain(client_roots.iter_mut().flatten())
                .for_each(crate::routes::expand_home);
        }
        Ok(Self {
            place,
            cwd,
            client_roots,
        })
    }

    pub async fn create(self, state: &AppState, task_id: &str) -> Result<Worktree, ToolError> {
        let Self {
            mut place,
            cwd,
            client_roots,
        } = self;
        if let Some(client_roots) = client_roots {
            let on = place.on.clone();
            let place_roots = std::mem::take(&mut place.roots);
            place.roots = tokio::task::spawn_blocking(move || {
                intersect_roots(&on, place_roots, client_roots)
            })
            .await
            .map_err(|_| ToolError("Checking worktree roots failed".into()))?;
        }
        let created = match &place.on {
            Machine::Host => {
                let task_id = task_id.to_owned();
                tokio::task::spawn_blocking(move || {
                    let cwd = cwd
                        .map(PathBuf::from)
                        .map(Ok)
                        .unwrap_or_else(std::env::current_dir)
                        .map_err(|_| ToolError("cwd is unavailable".into()))?;
                    let roots: Vec<_> = place.roots.iter().map(PathBuf::from).collect();
                    worktree::create(&cwd, &task_id, &roots).map_err(safe_error)
                })
                .await
                .map_err(|_| ToolError("Creating worktree failed".into()))??
            }
            Machine::Child(name) => {
                match state.child_hub.child_feature(name, WORKTREE_FEATURE) {
                    ChildFeature::Offline => {
                        return Err(ToolError(format!("Child '{name}' is offline")));
                    }
                    ChildFeature::Unsupported => {
                        return Err(ToolError(format!(
                            "Child '{name}' must be updated to use worktrees"
                        )));
                    }
                    ChildFeature::Supported => {}
                }
                let cwd = cwd
                    .as_deref()
                    .map(|cwd| super::inside_roots(&place, cwd))
                    .transpose()
                    .map_err(ToolError)?
                    .map(|path| path.to_string_lossy().into_owned());
                child_call(
                    state,
                    name,
                    worktree_kinds::CREATE,
                    worktree_kinds::CREATE_RESULT,
                    json!(WorktreeCreate {
                        cwd,
                        task_id: task_id.into(),
                        roots: Some(place.roots)
                    }),
                    Some((worktree_kinds::CREATE_CANCEL, json!({"task_id": task_id}))),
                )
                .await?
            }
        };
        Ok(Worktree {
            created,
            machine: place.on,
        })
    }
}

// Client と Place の双方が許可する範囲に絞る。Child の実パスは Child が確かめる。
fn intersect_roots(machine: &Machine, places: Vec<String>, clients: Vec<String>) -> Vec<String> {
    let normalized = |root: String| match machine {
        Machine::Host => std::fs::canonicalize(root)
            .ok()
            .map(|p| p.to_string_lossy().into_owned()),
        Machine::Child(_) => kotoyose_domain::policy::normalize_path(&root).ok(),
    };
    let places: Vec<_> = places.into_iter().filter_map(normalized).collect();
    let clients: Vec<_> = clients.into_iter().filter_map(normalized).collect();
    let mut roots = Vec::new();
    for place in &places {
        for client in &clients {
            use kotoyose_domain::policy::path_within;
            if path_within(place, client).unwrap_or(false) {
                roots.push(place.clone());
            } else if path_within(client, place).unwrap_or(false) {
                roots.push(client.clone());
            }
        }
    }
    roots
}

impl Worktree {
    pub fn child(&self) -> Option<&str> {
        match &self.machine {
            Machine::Child(name) => Some(name),
            Machine::Host => None,
        }
    }

    /// 終了処理前に保存できる、作成済み worktree の情報。
    pub(super) fn record(&self) -> Value {
        let mut value = json!({
            "path": self.created.path, "branch": self.created.branch, "base": self.created.base,
        });
        kotoyose_runtime::redact::redact_value(&mut value, &[]);
        value
    }

    pub async fn finish(self, state: &AppState) -> Value {
        let mut value = self.record();
        let created = self.created;
        let result: Result<Finished, ToolError> = match self.machine {
            Machine::Host => {
                let record = created.clone();
                match tokio::task::spawn_blocking(move || worktree::finish(&record)).await {
                    Ok(result) => result.map_err(safe_error),
                    Err(_) => Err(ToolError("Finishing worktree failed".into())),
                }
            }
            Machine::Child(name) => {
                child_call(
                    state,
                    &name,
                    worktree_kinds::FINISH,
                    worktree_kinds::FINISH_RESULT,
                    json!(WorktreeFinish {
                        path: created.path.clone(),
                        branch: created.branch.clone(),
                        base: created.base.clone()
                    }),
                    None,
                )
                .await
            }
        };
        match result {
            Ok(finished) => {
                value["changed"] = json!(finished.changed);
                value["removed"] = json!(finished.removed);
            }
            Err(error) => {
                value["changed"] = Value::Null;
                value["removed"] = json!(false);
                value["error"] = json!(error.0);
            }
        }
        kotoyose_runtime::redact::redact_value(&mut value, &[]);
        value
    }
}

async fn child_call<T: serde::de::DeserializeOwned>(
    state: &AppState,
    name: &str,
    request: &str,
    expected: &str,
    payload: Value,
    cancel: Option<(&str, Value)>,
) -> Result<T, ToolError> {
    let (kind, reply) = state
        .child_hub
        .request_control_with_cancel(name, request, payload, CONTROL_TIMEOUT, cancel)
        .await
        .map_err(|error| ToolError(error.to_string()))?;
    if kind != expected {
        return Err(safe_error(
            reply["message"]
                .as_str()
                .unwrap_or("Child worktree operation failed")
                .to_owned(),
        ));
    }
    serde_json::from_value(reply).map_err(|_| ToolError("Invalid Child worktree result".into()))
}

fn safe_error(message: String) -> ToolError {
    ToolError(kotoyose_runtime::redact::redact(&message, &[]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::child_hub::ChildHub;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn create_timeout_sends_task_id_on_the_original_stream() {
        let hub = Arc::new(ChildHub::default());
        let (outbox, mut frames) = mpsc::channel(2);
        hub.register_child("worker", outbox);
        let cancel = json!({"task_id": "task"});
        let result = hub
            .request_control_with_cancel(
                "worker",
                worktree_kinds::CREATE,
                json!({"task_id": "task", "cwd": "/repo"}),
                Duration::from_millis(1),
                Some((worktree_kinds::CREATE_CANCEL, cancel.clone())),
            )
            .await;
        assert!(matches!(
            result,
            Err(kotoyose_runtime::RuntimeError::Timeout)
        ));
        let create = frames.try_recv().unwrap();
        let cancelled = frames.try_recv().unwrap();
        assert_eq!(cancelled.stream, create.stream);
        assert_eq!(cancelled.kind, worktree_kinds::CREATE_CANCEL);
        assert_eq!(cancelled.payload, cancel);
    }
}
