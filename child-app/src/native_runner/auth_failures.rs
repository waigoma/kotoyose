use serde_json::Value;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

static FAILURES: LazyLock<Mutex<HashSet<(PathBuf, String)>>> = LazyLock::new(Mutex::default);

fn key(home: &Path, provider: &str) -> (PathBuf, String) {
    let provider = if provider == "openai" {
        provider.into()
    } else {
        kotoyose_runtime::quota::normalize_provider(provider)
    };
    (home.to_owned(), provider)
}

pub(super) fn turn_provider(payload: &Value) -> &str {
    let route = &payload["route"];
    match route["driver"].as_str() {
        Some("claude" | "claude.agent-sdk") => "claude",
        Some("codex" | "codex.app-server") => "codex",
        Some("openai" | "openai.chat") => "openai",
        _ => route["provider"]
            .as_str()
            .or(payload["connection"]["provider"].as_str())
            .unwrap_or_default(),
    }
}

pub(crate) fn requires_login(home: &Path, provider: &str) -> bool {
    FAILURES.lock().unwrap().contains(&key(home, provider))
}

pub(super) fn clear(home: &Path, provider: &str) {
    FAILURES.lock().unwrap().remove(&key(home, provider));
}

pub(crate) fn observe_turn(home: &Path, provider: &str, kind: &str, body: &Value) {
    match kind {
        "error" if body["code"] == "authentication_failed" => {
            FAILURES.lock().unwrap().insert(key(home, provider));
        }
        "done" | "result" => clear(home, provider),
        _ => {}
    }
}
