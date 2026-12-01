//! 宣言 JSON の字句・URL・引数の検証と、重複キーの拒否。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::{DeclarationError, InstallerShell};

const UNIX_BINARY_PREFIXES: &[&str] = &["$HOME/"];
const WINDOWS_BINARY_PREFIXES: &[&str] = &["%USERPROFILE%/", "%LOCALAPPDATA%/", "%APPDATA%/"];

static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9-]{0,47}$").expect("id"));
static SHA256_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{64}$").expect("sha256"));
static LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$").expect("label"));
static PATH_SEGMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_-][a-zA-Z0-9._-]{0,127}$").expect("path segment"));
static ENV_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Z][A-Z0-9_]{0,63}$").expect("env"));
static VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[a-zA-Z0-9]+)*$").expect("version"));
pub(super) static EXE_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9-]{0,47}\.exe$").expect("exe"));
pub(super) static RESERVED_EXE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:aux|con|nul|prn|com[0-9]|lpt[0-9])\.exe$").expect("reserved exe")
});
static SHELL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(sh|bash|dash|zsh|ksh|cmd(?:\.exe)?|powershell(?:\.exe)?|pwsh(?:\.exe)?|python\d*(?:\.exe)?|node(?:\.exe)?|perl|ruby|busybox)$",
    )
    .expect("shell")
});
static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(api[_-]?key|token|secret|password|credential)").expect("credential")
});
static PROMPT_FLAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^--[a-z0-9][a-z0-9-]*=\{prompt\}$").expect("prompt flag"));
static PCT_CONTROL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)%(?:0[0-9a-f]|1[0-9a-f]|7f|7b|7d|5c)").expect("percent control")
});
static PCT_DOT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)%(?:25)*2[ef]").expect("percent dot"));

pub(super) fn object<'a>(
    value: &'a Value,
    required: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>, DeclarationError> {
    let Some(map) = value.as_object() else {
        return Err(missing_fields());
    };
    let unknown = map
        .keys()
        .any(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()));
    let missing = required.iter().any(|key| !map.contains_key(*key));
    if unknown || missing {
        Err(missing_fields())
    } else {
        Ok(map)
    }
}

pub(super) fn missing_fields() -> DeclarationError {
    DeclarationError::new("declaration has missing or unknown fields")
}

pub(super) fn array<T>(
    value: &Value,
    limit: usize,
    minimum: usize,
    parse: impl Fn(&Value) -> Result<T, DeclarationError>,
) -> Result<Vec<T>, DeclarationError>
where
    T: PartialEq,
{
    let Some(items) = value.as_array() else {
        return Err(DeclarationError::new("invalid declaration list size"));
    };
    if items.len() < minimum || items.len() > limit {
        return Err(DeclarationError::new("invalid declaration list size"));
    }
    let mut parsed = Vec::with_capacity(items.len());
    for item in items {
        parsed.push(parse(item)?);
    }
    if parsed
        .iter()
        .enumerate()
        .any(|(index, item)| parsed[..index].contains(item))
    {
        return Err(DeclarationError::new("duplicate declaration list item"));
    }
    Ok(parsed)
}

pub(super) fn text(value: &Value, limit: usize) -> Result<String, DeclarationError> {
    let Some(text) = value.as_str() else {
        return Err(DeclarationError::new("invalid declaration text"));
    };
    let invalid = text.is_empty()
        || text.chars().count() > limit
        || text.trim().is_empty()
        || text.chars().any(|ch| {
            let code = ch as u32;
            code < 32 || (0x7F..=0x9F).contains(&code)
        });
    if invalid {
        Err(DeclarationError::new("invalid declaration text"))
    } else {
        Ok(text.to_owned())
    }
}

pub(super) fn display_text(value: &Value) -> Result<String, DeclarationError> {
    let text = text(value, 120)?;
    if text.chars().any(spoofing_char) {
        Err(DeclarationError::new(
            "display name contains unsupported characters",
        ))
    } else {
        Ok(text)
    }
}

/// 承認画面を偽装できる書式文字。汎用カテゴリ表は依存に無いので、Cf / Co と行区切りだけを拒む。
pub(super) fn spoofing_char(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{2028}' | '\u{2029}')
        || matches!(
            ch,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{06DD}'
                | '\u{070F}'
                | '\u{180E}'
                | '\u{FEFF}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E000}'..='\u{F8FF}'
        )
}

pub(super) fn identifier(value: &Value) -> Result<String, DeclarationError> {
    let text = text(value, 48)?;
    if ID.is_match(&text) {
        Ok(text)
    } else {
        Err(DeclarationError::new("invalid declaration identifier"))
    }
}

pub(super) fn sha256_hex(value: &Value) -> Result<String, DeclarationError> {
    let text = text(value, 64)?;
    if SHA256_RE.is_match(&text) {
        Ok(text)
    } else {
        Err(DeclarationError::new("expected a lowercase SHA-256"))
    }
}

pub(super) fn hostname(value: &Value) -> Result<String, DeclarationError> {
    let name = text(value, 253)?;
    let labels: Vec<&str> = name.split('.').collect();
    let tld = labels.last().copied().unwrap_or("");
    let denied = matches!(
        tld,
        "local" | "localhost" | "localdomain" | "internal" | "lan" | "home" | "onion"
    );
    if labels.len() < 2
        || denied
        || !labels.iter().all(|label| LABEL.is_match(label))
        || !tld.chars().all(|ch| ch.is_ascii_alphabetic())
    {
        return Err(DeclarationError::new(
            "expected a public, exact DNS hostname",
        ));
    }
    Ok(name)
}

pub(super) fn install_url(value: &Value, hosts: &[String]) -> Result<String, DeclarationError> {
    let url = text(value, 2048)?;
    check_url(&url, hosts)?;
    Ok(url)
}

pub(super) fn check_url(url: &str, hosts: &[String]) -> Result<(), DeclarationError> {
    let bad_char = url.chars().any(|ch| {
        ch.is_whitespace() || matches!(ch, '\\' | '{' | '}' | '#' | '?') || !ch.is_ascii()
    });
    let Some(after) = url.strip_prefix("https://") else {
        return Err(url_error());
    };
    let Some((netloc, _)) = after.split_once('/') else {
        return Err(url_error());
    };
    let parsed = url::Url::parse(url).map_err(|_| url_error())?;
    if bad_char
        || PCT_CONTROL.is_match(url)
        || PCT_DOT.is_match(url)
        || !hosts.iter().any(|host| host == netloc)
        || parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(url_error());
    }
    Ok(())
}

pub(super) fn url_error() -> DeclarationError {
    DeclarationError::new("URL must be literal HTTPS on a declared host")
}

pub(super) fn official_installer_url(
    value: &Value,
    hosts: &[String],
) -> Result<String, DeclarationError> {
    let url = text(value, 2048)?;
    if url.chars().any(|ch| {
        !ch.is_ascii()
            || ch.is_whitespace()
            || matches!(
                ch,
                '\'' | '"' | ';' | '|' | '&' | '$' | '`' | '<' | '>' | '\\' | '[' | ']' | '{' | '}'
            )
    }) {
        return Err(url_error());
    }
    let authority = url
        .strip_prefix("https://")
        .ok_or_else(url_error)?
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let parsed = url::Url::parse(&url).map_err(|_| url_error())?;
    let host = parsed.host_str().ok_or_else(url_error)?;
    // URL パーサーによる正規化前の authority も確認し、空の userinfo などを拒否する。
    if authority.strip_suffix(":443").unwrap_or(authority) != host
        || !hosts.iter().any(|allowed| allowed == host)
        || parsed.fragment().is_some()
        || PCT_CONTROL.is_match(&url)
        || PCT_DOT.is_match(&url)
    {
        return Err(url_error());
    }
    Ok(url)
}

pub(super) fn official_binary_name(value: &Value) -> Result<String, DeclarationError> {
    let name = text(value, 128)?;
    if !PATH_SEGMENT.is_match(&name)
        || name.starts_with('-')
        || name.ends_with('.')
        || name.contains("..")
        || RESERVED_EXE.is_match(&name.to_ascii_lowercase())
    {
        return Err(DeclarationError::new(
            "invalid official installer binary name",
        ));
    }
    Ok(name)
}

pub(super) fn official_binary_path(
    value: &Value,
    shell: InstallerShell,
) -> Result<String, DeclarationError> {
    let path = text(value, 200)?;
    let prefixes = match shell {
        InstallerShell::Powershell => WINDOWS_BINARY_PREFIXES,
        InstallerShell::Bash => UNIX_BINARY_PREFIXES,
    };
    let relative = prefixes.iter().find_map(|prefix| path.strip_prefix(prefix));
    let valid = relative.is_some_and(|path| {
        !path.contains("..")
            && path.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'-' | b'_' | b' ')
            })
            && path
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part.trim() == part)
    });
    if !valid {
        return Err(DeclarationError::new(
            "invalid official installer binary path",
        ));
    }
    Ok(path)
}

pub(super) fn artifact_path(value: &Value) -> Result<String, DeclarationError> {
    let path = text(value, 240)?;
    let ok = !path.is_empty()
        && path
            .split('/')
            .all(|part| PATH_SEGMENT.is_match(part) && !part.ends_with('.'));
    if ok {
        Ok(path)
    } else {
        Err(DeclarationError::new("invalid artifact member"))
    }
}

pub(super) fn optional_path(
    map: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, DeclarationError> {
    match map.get(key) {
        Some(value) => artifact_path(value).map(Some),
        None => Ok(None),
    }
}

pub(super) fn release_version(value: &Value) -> Result<String, DeclarationError> {
    let version = text(value, 64)?;
    if VERSION_RE.is_match(&version) && semver::Version::parse(&version).is_ok() {
        Ok(version)
    } else {
        Err(DeclarationError::new(
            "CLI installation requires an exact version",
        ))
    }
}

pub(super) fn timeout(
    operation: &str,
    value: &Value,
    maximum: u64,
) -> Result<u32, DeclarationError> {
    let Some(number) = strict_u64(value) else {
        return Err(DeclarationError::new(format!(
            "invalid {operation} timeout"
        )));
    };
    if (1..=maximum).contains(&number) {
        u32::try_from(number)
            .map_err(|_| DeclarationError::new(format!("invalid {operation} timeout")))
    } else {
        Err(DeclarationError::new(format!(
            "invalid {operation} timeout"
        )))
    }
}

pub(super) fn strict_u64(value: &Value) -> Option<u64> {
    let number = value.as_number()?;
    if number.is_u64() {
        number.as_u64()
    } else {
        None
    }
}

pub(super) fn env_name(value: &Value) -> Result<String, DeclarationError> {
    let name = text(value, 64)?;
    if ENV_NAME.is_match(&name)
        && !matches!(name.as_str(), "PATH" | "HOME" | "USERPROFILE" | "SHELL")
        && !CREDENTIAL.is_match(&name)
    {
        Ok(name)
    } else {
        Err(DeclarationError::new(
            "invalid output guard environment name",
        ))
    }
}

pub(super) fn exact_argv(
    value: &Value,
    allowed: &[&[&str]],
    placeholders: &[&str],
) -> Result<Vec<String>, DeclarationError> {
    let Some(items) = value.as_array() else {
        return Err(DeclarationError::new("unsupported declaration arguments"));
    };
    let tokens = items
        .iter()
        .map(|item| text(item, 120))
        .collect::<Result<Vec<_>, _>>()?;
    if allowed.iter().any(|row| same_argv(&tokens, row)) {
        return Ok(tokens);
    }
    for token in &tokens {
        argv_token(token, placeholders)?;
    }
    Err(DeclarationError::new("unsupported declaration arguments"))
}

pub(super) fn optional_argv(
    map: &Map<String, Value>,
    key: &str,
    allowed: &[&[&str]],
) -> Result<Option<Vec<String>>, DeclarationError> {
    match map.get(key) {
        Some(value) => exact_argv(value, allowed, &["{model}"]).map(Some),
        None => Ok(None),
    }
}

pub(super) fn argv_token(token: &str, placeholders: &[&str]) -> Result<(), DeclarationError> {
    if placeholders.contains(&token) {
        return Ok(());
    }
    if placeholders.contains(&"{prompt}") && PROMPT_FLAG.is_match(token) {
        return Ok(());
    }
    let lower = token.to_ascii_lowercase();
    let script = [".sh", ".py", ".js", ".ps1", ".bat", ".cmd"]
        .iter()
        .any(|suffix| lower.ends_with(suffix));
    let shell_char = token.chars().any(|ch| {
        matches!(
            ch,
            '|' | ';' | '&' | '<' | '>' | '`' | '$' | '(' | ')' | '{' | '}'
        )
    });
    if shell_char
        || token.starts_with("-c")
        || token.contains('/')
        || token.contains('\\')
        || SHELL.is_match(token)
        || script
        || CREDENTIAL.is_match(token)
        || matches!(token, "HOME" | "USERPROFILE" | "env")
    {
        return Err(DeclarationError::new(
            "declaration arguments cannot launch a shell, script, or credential read",
        ));
    }
    Ok(())
}

pub(super) fn print_arguments(value: &Value, stdin: bool) -> Result<Vec<String>, DeclarationError> {
    let Some(items) = value.as_array() else {
        return Err(DeclarationError::new("unsupported declaration arguments"));
    };
    if stdin {
        return if items.is_empty() {
            Ok(Vec::new())
        } else {
            Err(DeclarationError::new("stdin prompts cannot also be argv"))
        };
    }
    let tokens = items
        .iter()
        .map(|item| text(item, 120))
        .collect::<Result<Vec<_>, _>>()?;
    for token in &tokens {
        argv_token(token, &["{prompt}"])?;
    }
    let mut saw_prompt = false;
    for (index, token) in tokens.iter().enumerate() {
        if token == "{prompt}" {
            if index == 0 || tokens[index - 1] != "--" {
                return Err(DeclarationError::new("prompt can become an option"));
            }
            saw_prompt = true;
        } else if token.contains("{prompt}") {
            if !PROMPT_FLAG.is_match(token) {
                return Err(DeclarationError::new("prompt can become an option"));
            }
            saw_prompt = true;
        }
    }
    if !saw_prompt || !super::PRINT_ARGV.iter().any(|row| same_argv(&tokens, row)) {
        return Err(DeclarationError::new(if saw_prompt {
            "unsupported declaration arguments"
        } else {
            "prompt can become an option"
        }));
    }
    Ok(tokens)
}

pub(super) fn same_argv(tokens: &[String], expected: &[&str]) -> bool {
    tokens.len() == expected.len()
        && tokens
            .iter()
            .zip(expected)
            .all(|(token, expected)| token == expected)
}

pub(super) fn exactly(value: Option<&Value>, expected: &[&str]) -> bool {
    value.and_then(Value::as_array).is_some_and(|items| {
        items.len() == expected.len()
            && items
                .iter()
                .zip(expected)
                .all(|(item, expected)| item.as_str() == Some(*expected))
    })
}

pub(super) fn owned_strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect()
}

pub(super) fn present_not(map: &Map<String, Value>, key: &str, expected: &str) -> bool {
    map.get(key)
        .is_some_and(|value| value.as_str() != Some(expected))
}

pub(super) fn string_map(value: &Value) -> Result<BTreeMap<String, String>, DeclarationError> {
    let Some(map) = value.as_object() else {
        return Err(DeclarationError::new("unsupported declaration isolation"));
    };
    let mut env = BTreeMap::new();
    for (key, item) in map {
        let Some(text) = item.as_str() else {
            return Err(DeclarationError::new("unsupported declaration isolation"));
        };
        env.insert(key.clone(), text.to_owned());
    }
    Ok(env)
}

pub(super) fn check_depth(value: &Value, depth: usize) -> Result<(), DeclarationError> {
    if depth > 10 {
        return Err(DeclarationError::new("declaration exceeds depth limit"));
    }
    match value {
        Value::Array(items) => {
            for item in items {
                check_depth(item, depth + 1)?;
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                check_depth(item, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn reject_duplicate_keys(document: &str) -> Result<(), DeclarationError> {
    let mut scan = Scan {
        chars: document.chars(),
        peeked: None,
    };
    scan.value()?;
    scan.skip_ws();
    if scan.peek().is_some() {
        return Err(DeclarationError::new("invalid declaration JSON"));
    }
    Ok(())
}

struct Scan<'a> {
    chars: std::str::Chars<'a>,
    peeked: Option<Option<char>>,
}

impl Scan<'_> {
    fn peek(&mut self) -> Option<char> {
        if self.peeked.is_none() {
            self.peeked = Some(self.chars.next());
        }
        self.peeked.flatten()
    }

    fn bump(&mut self) -> Option<char> {
        let next = self.peek();
        self.peeked = None;
        next
    }

    fn skip_ws(&mut self) {
        while self
            .peek()
            .is_some_and(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r'))
        {
            self.bump();
        }
    }

    fn value(&mut self) -> Result<(), DeclarationError> {
        self.skip_ws();
        match self.peek() {
            Some('{') => self.object(),
            Some('[') => self.array(),
            Some('"') => self.string().map(|_| ()),
            Some('t') => self.literal("true"),
            Some('f') => self.literal("false"),
            Some('n') => self.literal("null"),
            Some('-') | Some('0'..='9') => self.number(),
            _ => Err(DeclarationError::new("invalid declaration JSON")),
        }
    }

    fn object(&mut self) -> Result<(), DeclarationError> {
        self.bump();
        self.skip_ws();
        if self.peek() == Some('}') {
            self.bump();
            return Ok(());
        }
        let mut keys = BTreeSet::new();
        loop {
            self.skip_ws();
            let key = self.string()?;
            if !keys.insert(key) {
                return Err(DeclarationError::new("duplicate JSON key"));
            }
            self.skip_ws();
            if self.bump() != Some(':') {
                return Err(DeclarationError::new("invalid declaration JSON"));
            }
            self.value()?;
            self.skip_ws();
            match self.bump() {
                Some(',') => continue,
                Some('}') => return Ok(()),
                _ => return Err(DeclarationError::new("invalid declaration JSON")),
            }
        }
    }

    fn array(&mut self) -> Result<(), DeclarationError> {
        self.bump();
        self.skip_ws();
        if self.peek() == Some(']') {
            self.bump();
            return Ok(());
        }
        loop {
            self.value()?;
            self.skip_ws();
            match self.bump() {
                Some(',') => continue,
                Some(']') => return Ok(()),
                _ => return Err(DeclarationError::new("invalid declaration JSON")),
            }
        }
    }

    fn literal(&mut self, expected: &str) -> Result<(), DeclarationError> {
        for ch in expected.chars() {
            if self.bump() != Some(ch) {
                return Err(DeclarationError::new("invalid declaration JSON"));
            }
        }
        Ok(())
    }

    fn number(&mut self) -> Result<(), DeclarationError> {
        if self.peek() == Some('-') {
            self.bump();
        }
        match self.bump() {
            Some('0') => {}
            Some('1'..='9') => {
                while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                    self.bump();
                }
            }
            _ => return Err(DeclarationError::new("invalid declaration JSON")),
        }
        if self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
            return Err(DeclarationError::new("invalid declaration JSON"));
        }
        if self.peek() == Some('.') {
            self.bump();
            if !self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                return Err(DeclarationError::new("invalid declaration JSON"));
            }
            while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                self.bump();
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.bump();
            if matches!(self.peek(), Some('+' | '-')) {
                self.bump();
            }
            if !self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                return Err(DeclarationError::new("invalid declaration JSON"));
            }
            while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                self.bump();
            }
        }
        Ok(())
    }

    fn string(&mut self) -> Result<String, DeclarationError> {
        if self.bump() != Some('"') {
            return Err(DeclarationError::new("invalid declaration JSON"));
        }
        let mut out = String::new();
        loop {
            match self.bump() {
                Some('"') => return Ok(out),
                Some('\\') => out.push(self.escape()?),
                Some(ch) if (ch as u32) >= 0x20 => out.push(ch),
                _ => return Err(DeclarationError::new("invalid declaration JSON")),
            }
        }
    }

    fn escape(&mut self) -> Result<char, DeclarationError> {
        match self.bump() {
            Some('"') => Ok('"'),
            Some('\\') => Ok('\\'),
            Some('/') => Ok('/'),
            Some('b') => Ok('\u{0008}'),
            Some('f') => Ok('\u{000c}'),
            Some('n') => Ok('\n'),
            Some('r') => Ok('\r'),
            Some('t') => Ok('\t'),
            Some('u') => self.unicode_escape(),
            _ => Err(DeclarationError::new("invalid declaration JSON")),
        }
    }

    fn unicode_escape(&mut self) -> Result<char, DeclarationError> {
        let unit = self.hex4()?;
        if (0xD800..=0xDBFF).contains(&unit) {
            if self.bump() != Some('\\') || self.bump() != Some('u') {
                return Err(DeclarationError::new("invalid declaration JSON"));
            }
            let low = self.hex4()?;
            if !(0xDC00..=0xDFFF).contains(&low) {
                return Err(DeclarationError::new("invalid declaration JSON"));
            }
            let code = 0x10000 + (((unit - 0xD800) << 10) | (low - 0xDC00));
            return char::from_u32(code)
                .ok_or_else(|| DeclarationError::new("invalid declaration JSON"));
        }
        if (0xDC00..=0xDFFF).contains(&unit) {
            return Err(DeclarationError::new("invalid declaration JSON"));
        }
        char::from_u32(unit).ok_or_else(|| DeclarationError::new("invalid declaration JSON"))
    }

    fn hex4(&mut self) -> Result<u32, DeclarationError> {
        let mut value = 0;
        for _ in 0..4 {
            let Some(ch) = self.bump() else {
                return Err(DeclarationError::new("invalid declaration JSON"));
            };
            let Some(digit) = ch.to_digit(16) else {
                return Err(DeclarationError::new("invalid declaration JSON"));
            };
            value = (value << 4) | digit;
        }
        Ok(value)
    }
}
