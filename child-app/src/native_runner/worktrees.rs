//! Child の許可 root と作成記録で、worktree 操作の範囲を制限する。
use super::folders::effective_roots;
use crate::{
    frame::{Frame, Operation},
    state::Policy,
};
use anyhow::{Result, anyhow, bail, ensure};
use kotoyose_protocol::{WorktreeCreate, WorktreeFinish, worktree_kinds};
use kotoyose_runtime::worktree::{self, Created};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

const CANCEL_RETENTION: Duration = Duration::from_secs(300);

#[derive(Default)]
struct Records {
    created: HashMap<PathBuf, (String, Created)>,
    active: HashSet<String>,
    cancelled: HashMap<String, Instant>,
}

static RECORDS: LazyLock<Mutex<Records>> = LazyLock::new(Mutex::default);

/// Host が応答待ちを打ち切った作成を取り消す。作成中なら Git が戻った側が後始末する。
pub(crate) fn cancel(task_id: &str) {
    let mut records = RECORDS.lock().unwrap();
    let Records {
        active, cancelled, ..
    } = &mut *records;
    cancelled.retain(|id, at| active.contains(id) || at.elapsed() < CANCEL_RETENTION);
    records.cancelled.insert(task_id.to_owned(), Instant::now());
    let path = records
        .created
        .iter()
        .find_map(|(path, (id, _))| (id == task_id).then(|| path.clone()));
    if let Some((_, created)) = path.and_then(|path| records.created.remove(&path)) {
        tokio::task::spawn_blocking(move || finish_cancelled(&created));
    }
}

fn finish_cancelled(created: &Created) {
    if let Err(error) = worktree::finish(created) {
        tracing::warn!(error = %kotoyose_runtime::redact::redact(&error, &[]), "cancelled worktree cleanup failed");
    }
}

fn create_registered(cwd: &std::path::Path, task_id: String, roots: &[PathBuf]) -> Result<Created> {
    {
        let mut records = RECORDS.lock().unwrap();
        ensure!(
            !records.cancelled.contains_key(&task_id),
            "worktree creation cancelled"
        );
        ensure!(
            records.active.insert(task_id.clone()),
            "worktree creation already active"
        );
    }
    let created = worktree::create(cwd, &task_id, roots).map_err(|e| anyhow!(e));
    match created {
        Ok(created) => remember_created(task_id, created),
        Err(error) => {
            RECORDS.lock().unwrap().active.remove(&task_id);
            Err(error)
        }
    }
}

fn remember_created(task_id: String, created: Created) -> Result<Created> {
    {
        let mut records = RECORDS.lock().unwrap();
        records.active.remove(&task_id);
        if !records.cancelled.contains_key(&task_id) {
            records
                .created
                .insert(created.path.clone(), (task_id, created.clone()));
            return Ok(created);
        }
    }
    finish_cancelled(&created);
    bail!("worktree creation cancelled")
}

pub(super) async fn run(
    id: u32,
    policy: &Policy,
    operation: Operation,
    payload: Value,
) -> Result<Frame> {
    match operation {
        Operation::WorktreeCreate => {
            let request: WorktreeCreate = serde_json::from_value(payload)?;
            let roots = match request.roots {
                Some(roots) => effective_roots(&roots, policy)?,
                None => policy.workspace_roots.clone(),
            };
            let cwd = match request.cwd {
                Some(path) => PathBuf::from(path),
                None => policy
                    .workspace_roots
                    .first()
                    .cloned()
                    .ok_or_else(|| anyhow!("cwd requires an allowed workspace root"))?,
            };
            let created = tokio::task::spawn_blocking(move || {
                create_registered(&cwd, request.task_id, &roots)
            })
            .await??;
            Ok(Frame::new(
                id,
                worktree_kinds::CREATE_RESULT,
                serde_json::to_value(created)?,
            ))
        }
        Operation::WorktreeFinish => {
            let request: WorktreeFinish = serde_json::from_value(payload)?;
            let roots = policy.workspace_roots.clone();
            let finished = tokio::task::spawn_blocking(move || {
                let created = {
                    let mut records = RECORDS.lock().unwrap();
                    let (_, created) = records
                        .created
                        .get(&request.path)
                        .ok_or_else(|| anyhow!("unknown worktree"))?;
                    ensure!(
                        created.branch == request.branch && created.base == request.base,
                        "worktree record does not match"
                    );
                    ensure!(
                        kotoyose_runtime::folders::contains(&created.path, &roots),
                        "worktree is outside the place roots"
                    );
                    records
                        .created
                        .remove(&request.path)
                        .expect("checked record")
                };
                let finished = worktree::finish(&created.1).map_err(|e| anyhow!(e))?;
                Ok::<_, anyhow::Error>(finished)
            })
            .await??;
            Ok(Frame::new(
                id,
                worktree_kinds::FINISH_RESULT,
                serde_json::to_value(finished)?,
            ))
        }
        _ => bail!("not a worktree operation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::process::Command;

    #[tokio::test]
    async fn creates_and_finishes_only_a_recorded_worktree_inside_policy_roots() {
        let directory = tempfile::tempdir().unwrap();
        let repo = directory.path().canonicalize().unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init"]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "--allow-empty",
            "-m",
            "base",
        ]);
        let request =
            json!({ "cwd": repo, "roots": [repo], "task_id": "12345678901234567890123456789012" });
        let denied = run(
            1,
            &Policy::default(),
            Operation::WorktreeCreate,
            request.clone(),
        )
        .await
        .unwrap_err();
        assert!(denied.to_string().contains("outside the place roots"));
        let policy = Policy {
            workspace_roots: vec![repo],
            ..Policy::default()
        };
        let frame = run(1, &policy, Operation::WorktreeCreate, request)
            .await
            .unwrap();
        assert_eq!(frame.envelope.kind, worktree_kinds::CREATE_RESULT);
        let record = frame.payload().unwrap();
        let mut finish =
            json!({ "path": record["path"], "branch": record["branch"], "base": "wrong" });
        assert!(
            run(2, &policy, Operation::WorktreeFinish, finish.clone())
                .await
                .is_err()
        );
        finish["base"] = record["base"].clone();
        let frame = run(2, &policy, Operation::WorktreeFinish, finish)
            .await
            .unwrap();
        assert_eq!(frame.envelope.kind, worktree_kinds::FINISH_RESULT);
        assert_eq!(
            frame.payload().unwrap(),
            json!({"changed":false,"removed":true})
        );
        assert!(
            super::super::features("linux-x64", false)
                .contains(&kotoyose_protocol::WORKTREE_FEATURE)
        );
    }
    #[tokio::test]
    async fn cancels_registered_and_in_flight_creates_but_preserves_edits() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().canonicalize().unwrap();
        if Command::new("git").arg("--version").output().is_err() {
            eprintln!("skipping worktree test: git is unavailable");
            return;
        }
        for args in [
            &["init"][..],
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "commit",
                "--allow-empty",
                "-m",
                "base",
            ],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&repo)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        let roots = [repo.clone()];
        cancel("cancel-before");
        assert!(create_registered(&repo, "cancel-before".into(), &roots).is_err());

        let late = worktree::create(&repo, "cancel-late", &roots).unwrap();
        let path = late.path.clone();
        cancel("cancel-late");
        assert!(remember_created("cancel-late".into(), late).is_err());
        assert!(!path.exists());

        let ready = create_registered(&repo, "cancel-ready".into(), &roots).unwrap();
        cancel("cancel-ready");
        tokio::time::timeout(Duration::from_secs(5), async {
            while ready.path.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let dirty = create_registered(&repo, "cancel-dirty".into(), &roots).unwrap();
        std::fs::write(dirty.cwd.join("output"), "saved").unwrap();
        cancel("cancel-dirty");
        tokio::time::timeout(Duration::from_secs(5), async {
            // Git 終了処理と同じ mutable lock を使い、非同期の掃除と競合しても変更を残す。
            tokio::task::spawn_blocking(move || {
                assert!(worktree::finish(&dirty).unwrap().changed);
                assert!(dirty.cwd.join("output").exists());
            })
            .await
            .unwrap();
        })
        .await
        .unwrap();
    }
}
