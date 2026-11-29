//! 外部へ返す診断・出力の秘密値を除去する。
use regex::Regex;
use std::sync::LazyLock;

static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?-u:\b)(?:sk-(?:ant-|proj-)?[a-z0-9_-]+|xai-[a-z0-9_-]+|gh[po]_[a-z0-9_]+|Bearer\s+[a-z0-9._~+/=-]{8,})")
        .expect("static token pattern")
});

static BEARER_FRAGMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?-u:\b)Bearer\s+[a-z0-9._~+/=-]*").expect("static bearer fragment")
});

/// 8 文字以上の明示秘密値と既知形式の token を伏せる。短い一般語は置換しない。
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut secrets: Vec<_> = secrets.iter().filter(|s| s.chars().count() >= 8).collect();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let text = secrets.into_iter().fold(text.to_owned(), |text, secret| {
        text.replace(secret.as_str(), "[REDACTED]")
    });
    TOKENS.replace_all(&text, "[REDACTED]").into_owned()
}

/// 値に含まれる文字列を再帰的に秘匿化する。構造・数値は保持する。
pub fn redact_value(value: &mut serde_json::Value, secrets: &[String]) {
    match value {
        serde_json::Value::String(text) => *text = redact(text, secrets),
        serde_json::Value::Array(values) => {
            values.iter_mut().for_each(|v| redact_value(v, secrets))
        }
        serde_json::Value::Object(values) => {
            values.values_mut().for_each(|v| redact_value(v, secrets))
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tokens_and_explicit_secrets() {
        let secrets = vec!["private-value".into(), "tiny".into()];
        assert_eq!(
            redact(
                "private-value tiny sk-ant-abc sk-proj-abc sk-abc xai-abc ghp_abc gho_abc Bearer abcdefghijk",
                &secrets
            ),
            "[REDACTED] tiny [REDACTED] [REDACTED] [REDACTED] [REDACTED] [REDACTED] [REDACTED] [REDACTED]"
        );
        assert_eq!(redact("普通の文章", &secrets), "普通の文章");
        assert_eq!(redact("鍵はsk-ant-tokenです", &[]), "鍵は[REDACTED]です");
    }
}

/// 分割 delta の末尾を保留し、秘密値や token の途中を配信しない。
#[derive(Default)]
pub struct OutputGuard {
    pending: String,
    secrets: Vec<String>,
}
impl OutputGuard {
    /// 同じ出力ストリームに適用する秘密値を設定する。
    pub fn new(secrets: Vec<String>) -> Self {
        Self {
            pending: String::new(),
            secrets,
        }
    }
    /// 完結した安全な接頭部分を返す。未完の token と明示秘密値の最大長は保留する。
    pub fn push(&mut self, delta: &str) -> String {
        self.pending.push_str(delta);
        let reserve = self
            .secrets
            .iter()
            .filter(|s| s.chars().count() >= 8)
            .map(String::len)
            .max()
            .unwrap_or(0)
            .max(8);
        let limit = self.pending.len().saturating_sub(reserve);
        let mut cut = self.pending.floor_char_boundary(limit);
        // token の途中は伏せ字の判定が確定しない。通常文は空白がなくても配信する。
        for matched in TOKENS
            .find_iter(&self.pending)
            .chain(BEARER_FRAGMENT.find_iter(&self.pending))
        {
            if matched.start() < cut && matched.end() > cut {
                cut = matched.start();
            }
        }
        for secret in self.secrets.iter().filter(|s| s.chars().count() >= 8) {
            if let Some(start) = self.pending.find(secret.as_str())
                && start < cut
                && start + secret.len() > cut
            {
                cut = start;
            }
        }
        let tail = self.pending.split_off(cut);
        let ready = std::mem::replace(&mut self.pending, tail);
        redact(&ready, &self.secrets)
    }
    /// 終端で保留部分を秘匿化して返す。
    pub fn finish(&mut self) -> String {
        redact(&std::mem::take(&mut self.pending), &self.secrets)
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    #[test]
    fn split_tokens_and_explicit_secrets_never_escape() {
        let input = "hello private long value and sk-ant-token_12345 Bearer abcdefghijklmnop end of ordinary output";
        for size in 1..input.len() {
            let mut guard = OutputGuard::new(vec!["private long value".into()]);
            let mut output = String::new();
            for chunk in input.as_bytes().chunks(size) {
                output.push_str(&guard.push(std::str::from_utf8(chunk).unwrap()));
            }
            output.push_str(&guard.finish());
            assert_eq!(
                output,
                redact(input, &["private long value".into()]),
                "chunk size {size}"
            );
        }
    }
    #[test]
    fn ordinary_text_streams_before_completion() {
        let mut japanese = OutputGuard::default();
        assert!(
            !japanese
                .push("空白のない日本語も完了前から配信します")
                .is_empty()
        );
        let mut guard = OutputGuard::default();
        assert!(
            !guard
                .push("ordinary output continues over several words")
                .is_empty()
        );
    }
}
