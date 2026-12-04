//! 外部へ返す診断・出力の秘密値を除去する。
use regex::Regex;
use std::{collections::VecDeque, ops::Range, sync::LazyLock};

static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?-u:\b)(?:sk-(?:ant-|proj-)?[a-z0-9_-]+|xai-[a-z0-9_-]+|kys_[a-z0-9_-]{8,}|kyd_[a-z0-9_-]{8,}|gh[pos]_[a-z0-9_]+|github_pat_[a-z0-9_]+|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{35}|glpat-[0-9A-Za-z_-]{20,}|eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}|Bearer\s+[a-z0-9._~+/=-]{8,})")
        .expect("static token pattern")
});

static PRIVATE_KEYS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----")
        .expect("private key pattern")
});

static BEARER_FRAGMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?-u:\b)Bearer\s+[a-z0-9._~+/=-]*").expect("static bearer fragment")
});

const REDACTED: &str = "[REDACTED]";

fn ordered_secrets(secrets: &[String]) -> Vec<&str> {
    let mut values: Vec<_> = secrets
        .iter()
        .map(String::as_str)
        .filter(|value| value.chars().count() >= 8)
        .collect();
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    values
}

fn token_patterns() -> [&'static Regex; 2] {
    [&PRIVATE_KEYS, &TOKENS]
}

/// 8 文字以上の明示秘密値と既知形式の token を伏せる。短い一般語は置換しない。
pub fn redact(text: &str, secrets: &[String]) -> String {
    let text = ordered_secrets(secrets)
        .into_iter()
        .fold(text.to_owned(), |text, secret| {
            text.replace(secret, REDACTED)
        });
    let [private_keys, tokens] = token_patterns();
    let text = private_keys.replace_all(&text, REDACTED);
    tokens.replace_all(&text, REDACTED).into_owned()
}

/// 切断位置の直前に秘密値が収まりうる範囲 (既知形式の token 長の上限)。
const TOKEN_TAIL_WINDOW: usize = 2048;

const TOKEN_PREFIXES: [&str; 6] = ["akia", "aiza", "eyj", "glpat-", "kys_", "kyd_"];

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._~+/=-".contains(c)
}

// 末尾が token の途中で切れている場合だけ、その先頭位置を返す。
fn truncated_token_start(text: &str) -> Option<usize> {
    let window_start = text.len().saturating_sub(TOKEN_TAIL_WINDOW);
    let mut starts = Vec::new();
    // TOKENS の (?i) に合わせ、ASCII 小文字化 (バイト位置は不変) で接頭部を探す。
    let lowered = text.to_ascii_lowercase();
    for prefix in TOKEN_PREFIXES {
        if let Some(start) = lowered.rfind(prefix)
            && start >= window_start
            && text[start + prefix.len()..].chars().all(is_token_char)
        {
            starts.push(start);
        }
    }
    if let Some(m) = BEARER_FRAGMENT.find_iter(text).last()
        && m.end() == text.len()
        && m.start() >= window_start
    {
        starts.push(m.start());
    }
    // 秘密鍵は本文が長いので窓を使わず、フッタまで完結していない場合だけ対象にする。
    if let Some(start) = text.rfind("-----BEGIN ")
        && !PRIVATE_KEYS.is_match(&text[start..])
    {
        starts.push(start);
    }
    starts.into_iter().min()
}

/// 途中で切られた文字列の末尾に残った秘密値の接頭部を伏せる。
pub fn redact_truncated_suffix(text: &str, secrets: &[String]) -> String {
    let mut cut = text.len();
    for secret in ordered_secrets(secrets) {
        for (len, _) in secret.char_indices().rev() {
            if len > 0 && text.ends_with(&secret[..len]) {
                cut = cut.min(text.len() - len);
                break;
            }
        }
    }
    cut = cut.min(truncated_token_start(text).unwrap_or(text.len()));
    if cut == text.len() {
        text.to_owned()
    } else {
        format!("{}{REDACTED}", &text[..cut])
    }
}

/// Check の文字列フィールドを秘匿化する。1–2 文字の秘密値はフィールド全体の一致時だけ伏せる。
/// 通常の turn ストリームの閾値には影響しない。
pub fn redact_check(text: &str, secrets: &[String]) -> String {
    if secrets.iter().any(|s| !s.is_empty() && s == text) {
        return "[REDACTED]".into();
    }
    let mut secrets: Vec<_> = secrets.iter().filter(|s| s.chars().count() >= 3).collect();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let text = secrets.into_iter().fold(text.to_owned(), |text, secret| {
        text.replace(secret.as_str(), "[REDACTED]")
    });
    redact(&text, &[])
}

/// Check 応答の文字列フィールドを再帰的に伏せる。
pub fn redact_check_value(value: &mut serde_json::Value, secrets: &[String]) {
    match value {
        serde_json::Value::String(text) => *text = redact_check(text, secrets),
        serde_json::Value::Array(values) => values
            .iter_mut()
            .for_each(|v| redact_check_value(v, secrets)),
        serde_json::Value::Object(values) => values
            .values_mut()
            .for_each(|v| redact_check_value(v, secrets)),
        _ => {}
    }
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
    fn check_redacts_short_secrets_without_corrupting_ordinary_fields() {
        let secrets = vec!["a".into(), "ab".into(), "abc".into(), "tiny".into()];
        let mut value =
            serde_json::json!(["a", "ab", "abc", "value=abc", "tiny value", "table", ""]);
        redact_check_value(&mut value, &secrets);
        assert_eq!(
            value,
            serde_json::json!([
                "[REDACTED]",
                "[REDACTED]",
                "[REDACTED]",
                "value=[REDACTED]",
                "[REDACTED] value",
                "table",
                ""
            ])
        );
    }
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
        assert_eq!(
            redact("token kyd_0123456789abcdef end", &[]),
            "token [REDACTED] end"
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
        let ready = self.take_ready(delta);
        redact(&ready, &self.secrets)
    }

    fn take_ready(&mut self, delta: &str) -> String {
        self.pending.push_str(delta);
        let reserve = self
            .secrets
            .iter()
            .filter(|s| s.chars().count() >= 8)
            .map(String::len)
            .max()
            .unwrap_or(0)
            .max(16);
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
        for secret in ordered_secrets(&self.secrets) {
            for (start, _) in self.pending.match_indices(secret) {
                if start < cut && start + secret.len() > cut {
                    cut = start;
                }
            }
        }
        for prefix in [
            "eyJ",
            "github_pat_",
            "ghs_",
            "AKIA",
            "AIza",
            "glpat-",
            "kys_",
            "kyd_",
            "-----BEGIN ",
        ] {
            for (start, _) in self.pending.match_indices(prefix) {
                let end = if prefix == "-----BEGIN " {
                    PRIVATE_KEYS.find_at(&self.pending, start).map(|m| m.end())
                } else {
                    self.pending[start..]
                        .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '.'))
                        .map(|n| start + n)
                };
                if end.is_none_or(|end| end > cut) {
                    cut = cut.min(start);
                }
            }
        }
        let tail = self.pending.split_off(cut);
        std::mem::replace(&mut self.pending, tail)
    }
    /// 終端で保留部分を秘匿化して返す。
    pub fn finish(&mut self) -> String {
        redact(&std::mem::take(&mut self.pending), &self.secrets)
    }
}

/// テキストの境界を保持しながら、境界をまたぐ秘密値も同じストリームとして伏せる。
pub struct BlockOutputGuard {
    guard: OutputGuard,
    spans: VecDeque<(Option<String>, usize)>,
}

impl BlockOutputGuard {
    pub fn new(secrets: Vec<String>) -> Self {
        Self {
            guard: OutputGuard::new(secrets),
            spans: VecDeque::new(),
        }
    }

    /// 末尾を保留し、確定したブロック別のテキストを返す。
    pub fn push(&mut self, delta: &str, block: Option<&str>) -> Vec<(Option<String>, String)> {
        if !delta.is_empty() {
            if let Some((last, len)) = self.spans.back_mut()
                && last.as_deref() == block
            {
                *len += delta.len();
            } else {
                self.spans
                    .push_back((block.map(str::to_owned), delta.len()));
            }
        }
        let ready = self.guard.take_ready(delta);
        self.redact_ready(&ready)
    }

    /// 終端で保留部分を秘匿化し、ブロック別に返す。
    pub fn finish(&mut self) -> Vec<(Option<String>, String)> {
        let ready = std::mem::take(&mut self.guard.pending);
        self.redact_ready(&ready)
    }

    fn redact_ready(&mut self, mut ready: &str) -> Vec<(Option<String>, String)> {
        let mut parts = Vec::new();
        while !ready.is_empty() {
            let (block, len) = self.spans.front_mut().expect("pending text span");
            let size = ready.len().min(*len);
            let (part, rest) = ready.split_at(size);
            parts.push((block.clone(), part.to_owned()));
            ready = rest;
            *len -= size;
            if *len == 0 {
                self.spans.pop_front();
            }
        }
        let secrets = &self.guard.secrets;
        let mut text: Vec<_> = parts.iter_mut().map(|(_, text)| text).collect();
        if let [single] = &mut text[..] {
            **single = redact(single, secrets);
        } else if !text.is_empty() {
            redact_blocks(&mut text, secrets);
        }
        parts.retain(|(_, text)| !text.is_empty());
        parts
    }
}

fn redact_blocks(parts: &mut [&mut String], secrets: &[String]) {
    for secret in ordered_secrets(secrets) {
        replace_block_matches(parts, |text| {
            text.match_indices(secret)
                .map(|(start, found)| start..start + found.len())
                .collect()
        });
    }
    for pattern in token_patterns() {
        replace_block_matches(parts, |text| {
            pattern.find_iter(text).map(|m| m.range()).collect()
        });
    }
}

// 一致部分の先頭のブロックに伏せ字を置く。末尾から置換して元のオフセットを保つ。
fn replace_block_matches(
    parts: &mut [&mut String],
    ranges: impl FnOnce(&str) -> Vec<Range<usize>>,
) {
    let mut joined = String::new();
    let ends: Vec<_> = parts
        .iter()
        .map(|part| {
            joined.push_str(part);
            joined.len()
        })
        .collect();
    for range in ranges(&joined).into_iter().rev() {
        let first = ends.partition_point(|&end| end <= range.start);
        let last = ends.partition_point(|&end| end < range.end);
        for index in first..=last {
            let start = if index == 0 { 0 } else { ends[index - 1] };
            let begin = range.start.saturating_sub(start);
            let end = range.end.min(ends[index]) - start;
            let replacement = if index == first { REDACTED } else { "" };
            parts[index].replace_range(begin..end, replacement);
        }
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
    fn block_guard_redacts_every_chunk_size_and_boundary() {
        let input = "hello private long value and sk-ant-token_12345 Bearer abcdefghijklmnop, private long value. End.";
        let secrets = vec!["private long value".into()];
        let expected = redact(input, &secrets);
        for size in 1..=input.len() {
            for boundary in 0..=input.len() {
                let mut guard = BlockOutputGuard::new(secrets.clone());
                let mut parts = Vec::new();
                for (text, block) in [
                    (&input[..boundary], "first"),
                    (&input[boundary..], "second"),
                ] {
                    for chunk in text.as_bytes().chunks(size) {
                        parts.extend(guard.push(std::str::from_utf8(chunk).unwrap(), Some(block)));
                    }
                }
                parts.extend(guard.finish());
                let actual: String = parts.iter().map(|(_, text)| text.as_str()).collect();
                assert_eq!(actual, expected, "chunk size {size}, boundary {boundary}");
                assert!(
                    parts
                        .iter()
                        .all(|(block, _)| matches!(block.as_deref(), Some("first" | "second")))
                );
                assert!(parts.windows(2).all(|pair| pair[0].0 <= pair[1].0));
            }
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

#[cfg(test)]
mod audit_tests {
    use super::*;

    #[test]
    fn truncated_suffix_keeps_early_harmless_prefixes() {
        let text = format!("see eyJ and Bearer ${{token}} then {}", "x".repeat(5000));
        assert_eq!(redact_truncated_suffix(&text, &[]), text);
    }

    #[test]
    fn truncated_suffix_handles_private_key_blocks() {
        let begin = concat!("-----BEGIN ", "RSA PRIVATE KEY-----\nMIIEsecretbody\n");
        for cut in [
            format!("ok {begin}-----END RSA PRIV"),
            format!("ok {begin}MIIEmore"),
        ] {
            let out = redact_truncated_suffix(&cut, &[]);
            assert_eq!(out, "ok [REDACTED]", "{cut}");
        }
        let full = format!("{begin}-----END RSA PRIVATE KEY-----\nharmless tail");
        assert_eq!(redact_truncated_suffix(&full, &[]), full);
        assert_eq!(redact(&full, &[]), "[REDACTED]\nharmless tail");
    }

    #[test]
    fn truncated_suffix_prefixes_are_case_insensitive() {
        for tail in ["akiaAB", "GLPAT-ab", "EYJabc", "KYS_ab", "KYD_ab"] {
            let text = format!("{} {tail}", "x".repeat(50));
            assert_eq!(
                redact_truncated_suffix(&text, &[]),
                format!("{} [REDACTED]", "x".repeat(50)),
                "{tail}"
            );
        }
    }

    #[test]
    fn truncated_suffix_trims_token_cut_at_the_boundary() {
        for tail in [
            "eyJabcdefgh",
            "kys_abc",
            "kyd_abc",
            "BEARER   abcdef",
            "bearer\tabc",
            "AKIAAB",
            "glpat-ab",
        ] {
            let text = format!("{} {tail}", "x".repeat(100));
            assert_eq!(
                redact_truncated_suffix(&text, &[]),
                format!("{} [REDACTED]", "x".repeat(100)),
                "{tail}"
            );
        }
    }

    #[test]
    fn additional_secret_formats_and_split_output() {
        for token in [
            "eyJabcdefghijk.abcdefghijk.abcdefghijk".to_owned(),
            "github_pat_ABC_def123".into(),
            "ghs_ABC123".into(),
            format!("AKIA{}", "A".repeat(16)),
            format!("AIza{}", "a".repeat(35)),
            format!("glpat-{}", "a".repeat(20)),
            format!("kys_{}", "x".repeat(16)),
            format!(
                "{}{}\nabc\ndef\n{}{}",
                "-----BEGIN ", "RSA PRIVATE KEY-----", "-----END ", "RSA PRIVATE KEY-----"
            ),
        ] {
            assert_eq!(redact(&token, &[]), "[REDACTED]", "{token}");
            let mut guard = OutputGuard::default();
            let mut output = String::new();
            for c in token.chars() {
                output.push_str(&guard.push(&c.to_string()));
            }
            output.push_str(&guard.finish());
            assert_eq!(output, "[REDACTED]", "{token}");
        }
    }
}
