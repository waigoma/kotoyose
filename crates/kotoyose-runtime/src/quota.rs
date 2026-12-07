//! Host と Child で共有する、CLI の認証状態・使用量プローブ。
//! 外部出力は公開パーサーで解釈し、生の出力をエラーへ転記しない。

mod process;

use std::{collections::BTreeMap, path::PathBuf, sync::LazyLock, time::Duration};

use chrono::{DateTime, Datelike, FixedOffset, NaiveDateTime, NaiveTime, TimeZone, Utc};
use kotoyose_protocol::{QuotaResult, QuotaWindow};
use regex::Regex;
use serde_json::Value;

/// CLI の起動条件。環境変数は安全な基本環境に上書きされる。
#[derive(Debug, Clone)]
pub struct QuotaProbeRequest {
    /// provider 名。別名は実行時にも正規化する。
    pub provider: String,
    /// 実行ファイルまたは PATH 上のコマンド名。
    pub binary: PathBuf,
    /// 固定 quota 引数より前に渡す runner 等の引数。
    pub prefix_args: Vec<String>,
    /// 設定ディレクトリなど、呼び出し元が選別した環境変数。
    pub env: BTreeMap<String, String>,
    /// Codex JWT の期限だけを読み取る auth.json。未指定時は CODEX_HOME を使う。
    pub auth_file: Option<PathBuf>,
    /// false の場合は使用量の取得を省略する。
    pub fetch_quota: bool,
    /// 各プローブの上限時間。Claude auth status はさらに 15 秒に制限する。
    pub timeout: Duration,
}

/// provider 別の固定 quota コマンド。未知の provider は None。
pub fn pinned_quota_command(provider: &str) -> Option<&'static [&'static str]> {
    match provider {
        "claude" | "anthropic" | "antigravity" | "agy" | "agy-cli" | "antigravity-cli" => {
            Some(&["-p", "/usage", "--output-format", "json"])
        }
        "codex" | "openai" => Some(&["app-server", "--listen", "stdio://"]),
        "grok" | "grok-cli" | "grok-build" => Some(&["agent", "stdio"]),
        _ => None,
    }
}

/// 別名を共通 provider 名に変換する。未知の値は小文字化して返す。
pub fn normalize_provider(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "anthropic" | "claude" => "claude".into(),
        "openai" | "codex" => "codex".into(),
        "grok" | "grok-cli" | "grok-build" => "grok".into(),
        "agy" | "agy-cli" | "antigravity" | "antigravity-cli" => "antigravity".into(),
        "cursor" | "cursor-cli" => "cursor".into(),
        other => other.into(),
    }
}

fn cap(value: &str, limit: usize) -> String {
    value.trim().chars().take(limit).collect()
}

/// 有限な使用率と空でない名前だけを残し、上限・長さ・安定した表示順を適用する。
pub fn normalize_quota_windows(
    windows: Vec<QuotaWindow>,
    default_source: Option<&str>,
) -> Vec<QuotaWindow> {
    let mut windows: Vec<_> = windows
        .into_iter()
        .filter(|w| w.used_percent.is_finite() && !w.window.trim().is_empty())
        .map(|mut w| {
            w.window = cap(&w.window, 64);
            w.label = w.label.map(|s| cap(&s, 200));
            w.used_percent = (w.used_percent.clamp(0.0, 100.0) * 100.0).round() / 100.0;
            w.source = w.source.or_else(|| default_source.map(str::to_owned));
            w
        })
        .collect();
    windows.sort_by_key(|w| match w.window.as_str() {
        "5h" | "five_hour" => 0,
        "primary" => 1,
        "7d" | "seven_day" => 2,
        "seven_day_sonnet" => 3,
        "seven_day_opus" => 4,
        "seven_day_oauth_apps" => 5,
        "seven_day_cowork" => 6,
        "secondary" => 7,
        "overage" => 8,
        _ => 99,
    });
    windows
}

fn result(source: Option<&str>) -> QuotaResult {
    QuotaResult {
        auth: "unknown".into(),
        quota: vec![],
        quota_source: source.map(str::to_owned),
        plan: None,
        expires_at: None,
        last_error: None,
    }
}

fn unavailable(source: &str) -> QuotaResult {
    let mut r = result(Some(source));
    r.last_error = Some("Quota unavailable".into());
    r
}

fn field<'a>(v: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|k| v.get(k).filter(|v| !v.is_null()))
}

fn text(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .map(|s| cap(s, 128))
}

fn plan(v: &Value) -> Option<String> {
    let p = field(
        v,
        &[
            "plan_type",
            "planType",
            "subscriptionType",
            "plan",
            "planTier",
        ],
    )?;
    text(p).or_else(|| field(p, &["value", "type", "name", "plan_type", "planType"]).and_then(text))
}

fn timestamp(v: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = v.as_str() {
        return DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|t| t.to_utc());
    }
    let n = v.as_f64()?;
    let seconds = if n.abs() > 1e11 { n / 1000.0 } else { n };
    if !seconds.is_finite() || seconds < i64::MIN as f64 || seconds >= i64::MAX as f64 {
        return None;
    }
    DateTime::from_timestamp(seconds.floor() as i64, 0)
}

fn expiry_auth(expires: Option<&str>, logged_in: bool, now: DateTime<Utc>) -> &'static str {
    let expiry = expires.and_then(|s| timestamp(&Value::String(s.into())));
    if expiry.is_some_and(|e| e <= now) {
        "expired"
    } else if !logged_in {
        "logged_out"
    } else if expiry.is_some_and(|e| e - now < chrono::Duration::hours(48)) {
        "expiring"
    } else {
        "ok"
    }
}

fn window(name: &str, percent: f64, source: &str) -> QuotaWindow {
    QuotaWindow {
        window: name.into(),
        used_percent: percent,
        label: None,
        resets_at: None,
        resets_text: None,
        source: Some(source.into()),
    }
}

/// Codex の rateLimits/read 応答、result、または snapshot を解釈する。
/// snake_case と camelCase を受け付け、認証状態は変更せず unknown を返す。
pub fn parse_codex_rate_limits(payload: &Value) -> QuotaResult {
    let mut r = result(Some("official_rpc"));
    let p = payload.get("result").unwrap_or(payload);
    let p = field(p, &["rateLimits", "rate_limits"]).unwrap_or(p);
    r.plan = plan(p);
    for key in ["primary", "secondary"] {
        let Some(v) = p.get(key) else { continue };
        let Some(used) = field(v, &["usedPercent", "used_percent"]).and_then(Value::as_f64) else {
            continue;
        };
        let mins =
            field(v, &["windowDurationMins", "window_duration_mins"]).and_then(Value::as_u64);
        let name = match mins {
            Some(n) if n > 0 && n % 1440 == 0 => format!("{}d", n / 1440),
            Some(n) if n > 0 && n % 60 == 0 => format!("{}h", n / 60),
            Some(n) if n > 0 => format!("{n}m"),
            _ => key.into(),
        };
        let mut w = window(&name, used, "official_rpc");
        w.resets_at = field(v, &["resetsAt", "resets_at"])
            .and_then(timestamp)
            .map(|t| t.to_rfc3339());
        r.quota.push(w);
    }
    r.quota = normalize_quota_windows(r.quota, r.quota_source.as_deref());
    r
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\))").unwrap()
});
fn clean(s: &str) -> String {
    ANSI.replace_all(s, "").into_owned()
}

/// Claude auth status の JSON を解釈する。loggedIn が bool でない場合は None。
/// 期限の判定には現在の UTC 時刻を使い、メール等の個人情報は返さない。
pub fn parse_claude_auth_status(stdout: &str) -> Option<QuotaResult> {
    let p: Value = serde_json::from_str(&clean(stdout)).ok()?;
    let logged_in = p.get("loggedIn")?.as_bool()?;
    let mut r = result(None);
    r.plan = plan(&p);
    r.expires_at = field(&p, &["loginExpiresAt", "expiresAt"])
        .and_then(timestamp)
        .map(|t| t.to_rfc3339());
    r.auth = if logged_in {
        expiry_auth(r.expires_at.as_deref(), true, Utc::now())
    } else {
        "logged_out"
    }
    .into();
    Some(r)
}

const LOGIN_MARKERS: &[&str] = &[
    "not logged in",
    "not authenticated",
    "unauthenticated",
    "unauthorized",
    "login required",
    "please log in",
    "please run /login",
    "login expired",
    "session expired",
    "re-authenticate",
    "reauthenticate",
    "oauth token has expired",
    "requires login",
    "logged out",
    "authentication_failed",
    "grok login",
    "sign in required",
    "sign-in required",
    "sign in is required",
    "sign-in is required",
    "please sign in",
    "not signed in",
    "requires sign-in",
];
pub(crate) fn login_required(s: &str) -> bool {
    let s = clean(s).to_lowercase();
    LOGIN_MARKERS.iter().any(|m| s.contains(m)) || has_status_401(&s)
}

/// HTTP の 401 を、数字や小数の一部ではない単独の数としてだけ認める。
/// 利用枠の値 (例: 0.9790962934494019) に含まれる "401" をログアウトと誤認しないため。
pub(crate) fn has_status_401(s: &str) -> bool {
    let bytes = s.as_bytes();
    s.match_indices("401").any(|(i, _)| {
        let part_of_number = |b: u8| b.is_ascii_digit() || b == b'.';
        let before = i.checked_sub(1).map(|j| bytes[j]);
        let after = bytes.get(i + 3).copied();
        !before.is_some_and(part_of_number) && !after.is_some_and(part_of_number)
    })
}

fn reset_time(raw: &str, now: DateTime<Utc>) -> Option<String> {
    if let Some(t) = timestamp(&Value::String(raw.into())) {
        return Some(t.to_rfc3339());
    }
    let (body, zone) = if let Some((body, tz)) = raw.rsplit_once('(') {
        (body.trim(), tz.strip_suffix(')')?.trim())
    } else {
        (raw.trim(), "UTC")
    };
    let offset = match zone {
        "UTC" | "Etc/UTC" | "GMT" => FixedOffset::east_opt(0)?,
        "Asia/Tokyo" | "JST" => FixedOffset::east_opt(9 * 3600)?,
        other => {
            let normalized = other.strip_prefix("UTC").unwrap_or(other);
            let normalized =
                if normalized.len() == 5 && normalized.is_ascii() && !normalized.contains(':') {
                    format!("{}:{}", &normalized[..3], &normalized[3..])
                } else {
                    normalized.into()
                };
            // chrono の %:z に任せ、不明な地域名を誤った時差で解釈しない。
            DateTime::parse_from_str(
                &format!("2000-01-01 00:00 {normalized}"),
                "%Y-%m-%d %H:%M %:z",
            )
            .ok()?
            .offset()
            .to_owned()
        }
    };
    let body = body
        .to_uppercase()
        .replace(" AM", "AM")
        .replace(" PM", "PM");
    let local = now.with_timezone(&offset);
    for fmt in [
        "%b %d, %Y, %I:%M%p",
        "%b %d, %Y %I:%M%p",
        "%b %d, %Y, %H:%M",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(&body, fmt) {
            return offset
                .from_local_datetime(&t)
                .single()
                .map(|t| t.to_utc().to_rfc3339());
        }
    }
    for fmt in ["%Y %b %d, %I:%M%p", "%Y %b %d %I:%M%p", "%Y %b %d, %H:%M"] {
        for year in [local.year(), local.year() + 1] {
            if let Ok(t) = NaiveDateTime::parse_from_str(&format!("{year} {body}"), fmt) {
                let t = offset.from_local_datetime(&t).single()?;
                if t >= local - chrono::Duration::hours(24) {
                    return Some(t.to_utc().to_rfc3339());
                }
            }
        }
    }
    for fmt in ["%I:%M%p", "%I%p", "%H:%M"] {
        if let Ok(time) = NaiveTime::parse_from_str(&body, fmt) {
            let t = local.date_naive().and_time(time);
            let mut t = offset.from_local_datetime(&t).single()?;
            if t < local - chrono::Duration::hours(1) {
                t += chrono::Duration::days(1);
            }
            return Some(t.to_utc().to_rfc3339());
        }
    }
    None
}

static USAGE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?P<label>.+?):\s*(?P<percent>\d+(?:\.\d+)?)%\s*used\s*[·•]\s*resets\s+(?P<resets>.+?)\s*$").unwrap()
});

/// Claude /usage の JSON と stderr を解釈する。曖昧なリセット時刻は原文だけを保持する。
/// now は日付を持たない時刻の補完と年・日の繰り上がりに使う。
pub fn parse_claude_usage_output(stdout: &str, stderr: &str, now: DateTime<Utc>) -> QuotaResult {
    let mut r = unavailable("claude_cli_usage");
    let p: Value = serde_json::from_str(&clean(stdout)).unwrap_or(Value::Null);
    let output = ["result", "message", "error"]
        .iter()
        .find_map(|key| p.get(key).and_then(Value::as_str))
        .map(clean)
        .unwrap_or_default();
    if login_required(&format!("{output}\n{stderr}")) {
        r.auth = "login_required".into();
        r.last_error = Some("Claude CLI login required or expired".into());
        return r;
    }
    if p.get("is_error").and_then(Value::as_bool) == Some(true) {
        return r;
    }
    for line in output.lines() {
        let Some(c) = USAGE_LINE.captures(line) else {
            continue;
        };
        let Ok(percent) = c["percent"].parse() else {
            continue;
        };
        let label = c["label"].trim();
        let resets = c["resets"].split_whitespace().collect::<Vec<_>>().join(" ");
        let mut w = window(label, percent, "claude_cli_usage");
        w.label = Some(label.into());
        w.resets_at = reset_time(&resets, now);
        w.resets_text = Some(resets);
        r.quota.push(w);
    }
    r.quota = normalize_quota_windows(r.quota, r.quota_source.as_deref());
    if !r.quota.is_empty() {
        r.auth = "ok".into();
        r.last_error = None;
    }
    r
}

/// Grok billing の result オブジェクトを解釈する。creditUsagePercent の数値と val 形式に対応する。
pub fn parse_grok_billing(payload: &Value) -> QuotaResult {
    let mut r = unavailable("grok_acp_billing");
    if !payload.is_object() {
        return r;
    }
    r.auth = "ok".into();
    r.last_error = None;
    r.plan = payload.get("subscription_tier").and_then(text);
    if let Some(config) = payload.get("config") {
        let percent = match config.get("creditUsagePercent") {
            Some(p) => p.as_f64().or_else(|| p.get("val").and_then(Value::as_f64)),
            // Grok は週次使用率が 0% のときキーを省略するため、currentPeriod があれば 0% とみなす。
            None => config.get("currentPeriod").map(|_| 0.0),
        };
        if let Some(n) = percent {
            let mut w = window("7d", n, "grok_acp_billing");
            w.label = Some("Weekly".into());
            w.resets_at = config
                .pointer("/currentPeriod/end")
                .and_then(timestamp)
                .map(|t| t.to_rfc3339());
            r.quota.push(w);
        }
    }
    r.quota = normalize_quota_windows(r.quota, r.quota_source.as_deref());
    r
}

/// Antigravity /usage の JSON を解釈する。command.data、data、直下の groups に対応する。
pub fn parse_antigravity_usage_output(stdout: &str, stderr: &str) -> QuotaResult {
    let mut r = unavailable("agy_cli_usage");
    let cleaned = clean(stdout);
    let p: Value = serde_json::from_str(&cleaned).unwrap_or(Value::Null);
    let succeeded = p
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("SUCCESS"))
        && p.get("is_error").and_then(Value::as_bool) != Some(true);
    // 成功した応答の本文 (利用枠の説明や数値) は、ログインの要否の判定に使わない。
    if !succeeded && login_required(&format!("{cleaned}\n{stderr}")) {
        r.auth = "logged_out".into();
        r.last_error = None;
        return r;
    }
    if p.get("is_error").and_then(Value::as_bool) == Some(true)
        || p.get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("SUCCESS"))
    {
        return r;
    }
    let groups = p
        .pointer("/command/data/groups")
        .or_else(|| p.pointer("/data/groups"))
        .or_else(|| p.get("groups"))
        .and_then(Value::as_array);
    let Some(groups) = groups else { return r };
    r.auth = "ok".into();
    r.last_error = None;
    for group in groups {
        let name = group
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let short = match name.to_lowercase().as_str() {
            "gemini models" => "Gemini",
            "claude and gpt models" => "Claude & GPT",
            "gemini 4 argon" => "Argon",
            _ => name,
        };
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for b in buckets {
            let Some(id) = field(b, &["id", "window"]).and_then(Value::as_str) else {
                continue;
            };
            let Some(rem) = b.get("remaining_fraction").and_then(Value::as_f64) else {
                continue;
            };
            let raw_window = b
                .get("window")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let label = match raw_window.as_str() {
                "weekly" | "7d" | "seven_day" => "Weekly",
                "5h" | "five_hour" | "session" => "Session (5h)",
                _ => b
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(if raw_window.is_empty() {
                        "Quota"
                    } else {
                        &raw_window
                    }),
            };
            let mut w = window(id, (1.0 - rem) * 100.0, "agy_cli_usage");
            w.label = Some(if short.is_empty() {
                label.into()
            } else {
                format!("{short} · {label}")
            });
            w.resets_at = field(b, &["reset_time", "resets_at"])
                .and_then(timestamp)
                .map(|t| t.to_rfc3339());
            r.quota.push(w);
        }
    }
    r.quota = normalize_quota_windows(r.quota, r.quota_source.as_deref());
    r
}

/// 一時ディレクトリで CLI を実行し、有効な v1 認証状態だけを返す。
/// タイムアウト・起動失敗も結果として返し、生の出力や token はエラーへ含めない。
pub async fn probe_quota(req: &QuotaProbeRequest) -> QuotaResult {
    process::probe(req).await
}
