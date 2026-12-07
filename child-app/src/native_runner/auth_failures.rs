use serde_json::Value;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Default)]
pub(crate) struct AuthFailures(Mutex<HashSet<(PathBuf, String)>>);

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

impl AuthFailures {
    pub(crate) fn requires_login(&self, home: &Path, provider: &str) -> bool {
        self.0.lock().unwrap().contains(&key(home, provider))
    }

    pub(super) fn clear(&self, home: &Path, provider: &str) {
        self.0.lock().unwrap().remove(&key(home, provider));
    }

    pub(crate) fn observe_turn(&self, home: &Path, provider: &str, kind: &str, body: &Value) {
        match kind {
            "error" if body["code"] == "authentication_failed" => {
                self.0.lock().unwrap().insert(key(home, provider));
            }
            "done" | "result" => self.clear(home, provider),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn turn_auth_failure_is_scoped_to_provider_until_success() {
        let home = tempfile::tempdir().unwrap();
        let provider = turn_provider(&json!({"route":{"driver":"claude.agent-sdk"}})).to_owned();
        let auth_failures = AuthFailures::default();
        auth_failures.observe_turn(
            home.path(),
            &provider,
            "error",
            &json!({"code":"authentication_failed"}),
        );
        auth_failures.observe_turn(home.path(), "codex", "done", &Value::Null);
        assert!(auth_failures.requires_login(home.path(), "claude"));
        assert!(!AuthFailures::default().requires_login(home.path(), "claude"));
        assert!(!auth_failures.requires_login(home.path(), "codex"));
        auth_failures.observe_turn(home.path(), &provider, "done", &Value::Null);
        assert!(!auth_failures.requires_login(home.path(), "claude"));
    }
}
