use super::emit;
use crate::{frame::Frame, runner::Event, state::Policy};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use kotoyose_storage::importer::{self, ImportedTurn};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::mpsc;

const SOURCES: &[(&str, &str)] = &[
    ("claude", ".claude/projects"),
    ("codex", ".codex/sessions"),
    ("cursor", ".cursor/chats"),
    ("grok", ".grok/sessions"),
];
const MAX_BATCH: usize = 256 * 1024;

struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(super) async fn run(
    sender: &mpsc::Sender<Event>,
    id: u32,
    policy: &Policy,
    payload: &Value,
    user_home: &Path,
) -> Result<()> {
    let source = payload["source_kind"].as_str().unwrap_or("all");
    ensure!(
        source == "all" || SOURCES.iter().any(|(s, _)| *s == source),
        "unsupported session source"
    );
    let sources: Vec<_> = SOURCES
        .iter()
        .filter(|(s, _)| {
            (source == "all" || source == *s)
                && policy
                    .session_import_sources
                    .iter()
                    .any(|allowed| allowed == "all" || allowed == s)
        })
        .copied()
        .collect();
    ensure!(
        !sources.is_empty() && (source == "all" || sources.iter().any(|(s, _)| *s == source)),
        "session collection refused by child policy"
    );
    let max_files = limit(payload, "max_files", 200, 2000)?;
    let max_turns = limit(payload, "max_turns", 2000, 10000)?;
    let since = payload
        .get("since")
        .filter(|v| !v.is_null())
        .map(|s| {
            DateTime::parse_from_rfc3339(s.as_str().context("invalid since")?)
                .map(|d| d.with_timezone(&Utc))
                .map_err(anyhow::Error::from)
        })
        .transpose()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let _guard = Cancel(cancelled.clone());
    let user_home = user_home.to_owned();
    let known = payload["known_files"].clone();
    let mut files_scanned = 0;
    let mut skipped = 0;
    let mut turns_emitted = 0;
    let mut errors = Vec::new();
    let mut redactions = 0;
    let mut skipped_since = 0;
    for (source, relative) in sources {
        let root = user_home.join(relative);
        let root_copy = root.clone();
        let stop = cancelled.clone();
        let paths =
            tokio::task::spawn_blocking(move || discover(&root_copy, source, &stop, max_files))
                .await??;
        for path in paths {
            if files_scanned >= max_files || turns_emitted >= max_turns {
                break;
            }
            files_scanned += 1;
            let hash = format!("sha256:{}", super::hash(path.to_string_lossy().as_bytes()));
            let metadata = std::fs::metadata(&path)?;
            let nanos = metadata
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos();
            let size = metadata.len();
            if known[&hash] == json!([nanos as u64, size]) {
                skipped += 1;
                continue;
            }
            let stop = cancelled.clone();
            let parsed = tokio::task::spawn_blocking(move || {
                ensure!(!stop.load(Ordering::Relaxed), "collection cancelled");
                parse(source, &path)
            })
            .await?;
            let turns = match parsed {
                Ok(turns) => turns,
                Err(_) => {
                    errors.push(format!("{source}:{hash}: parse failed"));
                    continue;
                }
            };
            let last = turns.last().map(|t| t.turn_index);
            let file_skipped = turns
                .iter()
                .filter(|t| since.is_some_and(|s| t.completed_at < s))
                .count();
            skipped_since += file_skipped;
            let mut selected = turns
                .into_iter()
                .filter(|t| since.is_none_or(|s| t.completed_at >= s));
            let base = json!({"source_kind":source,"source_path_hash":hash,"file_mtime_ns":nanos as u64,"file_size":size,"last_turn_index":last,"file_skipped_since":file_skipped});
            let mut batch = base.clone();
            batch["turns"] = json!([]);
            while turns_emitted < max_turns {
                let Some(turn) = selected.next() else {
                    break;
                };
                let mut value = serde_json::to_value(turn)?;
                redact_value(&mut value);
                ensure!(
                    serde_json::to_vec(&value)?.len() < MAX_BATCH / 2,
                    "session turn exceeds batch capacity"
                );
                let redacted = serde_json::to_string(&value)?.contains("[REDACTED]");
                redactions += usize::from(redacted);
                value["redacted"] = json!(redacted);
                value["truncated"] = json!(false);
                if serde_json::to_vec(&batch)?.len() + serde_json::to_vec(&value)?.len() > MAX_BATCH
                {
                    emit(sender, Frame::try_new(id, "session_collect_batch", batch)?).await?;
                    batch = base.clone();
                    batch["turns"] = json!([]);
                }
                batch["turns"]
                    .as_array_mut()
                    .expect("batch turns")
                    .push(value);
                turns_emitted += 1;
            }
            if selected.next().is_some() {
                batch["file_skipped_since"] = json!(file_skipped + 1);
            }
            emit(sender, Frame::try_new(id, "session_collect_batch", batch)?).await?;
        }
    }
    emit(sender, Frame::new(id,"session_collect_done",json!({"files_scanned":files_scanned,"files_skipped_unchanged":skipped,"turns_collected":turns_emitted,"turns_skipped_since":skipped_since,"redactions_count":redactions,"truncations_count":0,"errors":errors,"child_origin_hint":policy.session_import_origin_hint}))).await
}

fn limit(payload: &Value, name: &str, default: usize, maximum: usize) -> Result<usize> {
    let Some(value) = payload.get(name) else {
        return Ok(default);
    };
    Ok(value
        .as_u64()
        .context("collection limits must be nonnegative integers")?
        .min(maximum as u64) as usize)
}

fn discover(root: &Path, source: &str, stop: &AtomicBool, max: usize) -> Result<Vec<PathBuf>> {
    if !root.exists() {
        return Ok(vec![]);
    }
    for ancestor in root.ancestors() {
        ensure!(
            !std::fs::symlink_metadata(ancestor)?
                .file_type()
                .is_symlink(),
            "symlinked session root refused"
        );
    }
    let mut stack = vec![root.to_owned()];
    let mut files = Vec::new();
    let mut visited = 0;
    while let Some(directory) = stack.pop() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        for entry in std::fs::read_dir(directory)? {
            visited += 1;
            ensure!(visited <= 20000, "session directory limit exceeded");
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let matches = match source {
                    "cursor" => name == "store.db",
                    "grok" => name == "chat_history.jsonl",
                    "codex" => name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"),
                    _ => name.ends_with(".jsonl"),
                };
                if matches {
                    files.push(entry.path());
                }
            }
        }
    }
    files.sort_by_cached_key(|p| {
        (
            std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()),
            p.clone(),
        )
    });
    files.truncate(max);
    Ok(files)
}

fn parse(source: &str, path: &Path) -> Result<Vec<ImportedTurn>> {
    Ok(match source {
        "claude" => importer::parse_claude(path)?,
        "codex" => importer::parse_codex(path)?,
        "cursor" => importer::parse_cursor(path)?,
        "grok" => importer::parse_grok(path)?,
        _ => unreachable!(),
    })
}

fn redact_value(value: &mut Value) {
    match value {
        Value::String(text) => *text = importer::redact(text),
        Value::Array(values) => values.iter_mut().for_each(redact_value),
        Value::Object(values) => values.values_mut().for_each(redact_value),
        _ => {}
    }
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    #[test]
    fn newest_files_are_selected_before_limit() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for (name, seconds) in [("a.jsonl", 1), ("z.jsonl", 3), ("m.jsonl", 2)] {
            let path = root.join(name);
            let file = std::fs::File::create(path).unwrap();
            file.set_times(
                std::fs::FileTimes::new()
                    .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)),
            )
            .unwrap();
        }
        let selected = discover(root, "claude", &AtomicBool::new(false), 2).unwrap();
        assert_eq!(selected, vec![root.join("z.jsonl"), root.join("m.jsonl")]);
    }
}
