use std::{collections::BTreeMap, path::PathBuf, time::Duration};

use chrono::{DateTime, Utc};
use kotoyose_protocol::QuotaWindow;
use kotoyose_runtime::quota::*;
use serde_json::{Value, json};

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-31T10:00:00Z")
        .unwrap()
        .to_utc()
}

fn w(name: &str, used: f64) -> QuotaWindow {
    QuotaWindow {
        window: name.into(),
        used_percent: used,
        label: None,
        resets_at: None,
        resets_text: None,
        source: None,
    }
}

#[test]
fn providers_and_pinned_commands() {
    for (aliases, canonical, args) in [
        (
            &["anthropic", "claude"][..],
            "claude",
            &["-p", "/usage", "--output-format", "json"][..],
        ),
        (
            &["openai", "codex"][..],
            "codex",
            &["app-server", "--listen", "stdio://"][..],
        ),
        (
            &["grok", "grok-cli", "grok-build"][..],
            "grok",
            &["agent", "stdio"][..],
        ),
        (
            &["agy", "agy-cli", "antigravity", "antigravity-cli"][..],
            "antigravity",
            &["-p", "/usage", "--output-format", "json"][..],
        ),
    ] {
        for alias in aliases {
            assert_eq!(normalize_provider(&alias.to_uppercase()), canonical);
            assert_eq!(pinned_quota_command(alias), Some(args));
        }
    }
    assert_eq!(normalize_provider("cursor-cli"), "cursor");
    assert_eq!(normalize_provider("OTHER"), "other");
    assert_eq!(pinned_quota_command("other"), None);
}

#[test]
fn normalization_boundaries_lengths_and_stable_order() {
    let mut long = w(&"界".repeat(65), 12.3456);
    long.label = Some("語".repeat(201));
    let mut explicit = w("5h", 120.0);
    explicit.source = Some("existing".into());
    let mut windows = vec![
        w("other1", -1.0),
        w("secondary", 10.0),
        w("7d", 1.0),
        explicit,
        w("five_hour", 2.0),
        w("primary", 0.0),
        w("seven_day", 3.0),
        w("seven_day_sonnet", 4.0),
        w("seven_day_opus", 5.0),
        w("seven_day_oauth_apps", 6.0),
        w("seven_day_cowork", 7.0),
        w("overage", 100.0),
        w("other2", 5.0),
        long,
    ];
    windows.extend([
        w(" ", 0.0),
        w("nan", f64::NAN),
        w("inf", f64::INFINITY),
        w("negative-inf", f64::NEG_INFINITY),
    ]);
    let got = normalize_quota_windows(windows, Some("default"));
    assert_eq!(
        got.iter()
            .map(|w| w.window.as_str())
            .take(13)
            .collect::<Vec<_>>(),
        [
            "5h",
            "five_hour",
            "primary",
            "7d",
            "seven_day",
            "seven_day_sonnet",
            "seven_day_opus",
            "seven_day_oauth_apps",
            "seven_day_cowork",
            "secondary",
            "overage",
            "other1",
            "other2"
        ]
    );
    assert_eq!(got.len(), 14);
    assert_eq!(got[0].used_percent, 100.0);
    assert_eq!(got[0].source.as_deref(), Some("existing"));
    assert_eq!(got[11].used_percent, 0.0);
    assert_eq!(got[11].source.as_deref(), Some("default"));
    assert_eq!(got[13].window.chars().count(), 64);
    assert_eq!(got[13].label.as_ref().unwrap().chars().count(), 200);
    assert_eq!(got[13].used_percent, 12.35);
    assert!(
        normalize_quota_windows(vec![w("x", 0.0)], None)[0]
            .source
            .is_none()
    );
}

#[test]
fn codex_snake_and_camel_case_and_nested_plan() {
    for p in [
        json!({"result":{"rateLimits":{"planType":{"value":"plus"},"primary":{"usedPercent":25.123,"resetsAt":1800000000,"windowDurationMins":300},"secondary":{"usedPercent":90,"windowDurationMins":10080}}}}),
        json!({"rate_limits":{"plan_type":"plus","primary":{"used_percent":25.123,"resets_at":1800000000,"window_duration_mins":300},"secondary":{"used_percent":90,"window_duration_mins":10080}}}),
    ] {
        let r = parse_codex_rate_limits(&p);
        assert_eq!(r.plan.as_deref(), Some("plus"));
        assert_eq!(r.quota.len(), 2);
        assert_eq!(r.quota[0].window, "5h");
        assert_eq!(r.quota[0].used_percent, 25.12);
        assert_eq!(
            r.quota[0].resets_at.as_deref(),
            Some("2027-01-15T08:00:00+00:00")
        );
        assert_eq!(r.quota[1].window, "7d");
        assert_eq!(r.quota_source.as_deref(), Some("official_rpc"));
    }
}

#[test]
fn codex_missing_invalid_and_arbitrary_durations() {
    assert!(parse_codex_rate_limits(&Value::Null).quota.is_empty());
    for (mins, expected) in [(0, "primary"), (45, "45m"), (60, "1h"), (1440, "1d")] {
        let r = parse_codex_rate_limits(
            &json!({"primary":{"used_percent":150,"window_duration_mins":mins},"secondary":{"used_percent":true}}),
        );
        assert_eq!(r.quota.len(), 1);
        assert_eq!(r.quota[0].window, expected);
        assert_eq!(r.quota[0].used_percent, 100.0);
    }
}

#[test]
fn claude_auth_status_plans_expiry_formats_and_invalid() {
    for p in [
        json!({"loggedIn":true,"subscriptionType":" max ","loginExpiresAt":"2099-01-01T00:00:00Z"}),
        json!({"loggedIn":true,"plan":"max","expiresAt":4070908800_i64}),
        json!({"loggedIn":true,"planTier":"max","loginExpiresAt":4070908800000_i64}),
    ] {
        let r = parse_claude_auth_status(&format!("\x1b[32m{p}\x1b[0m")).unwrap();
        assert_eq!(r.auth, "ok");
        assert_eq!(r.plan.as_deref(), Some("max"));
        assert_eq!(r.expires_at.as_deref(), Some("2099-01-01T00:00:00+00:00"));
    }
    let soon = Utc::now() + chrono::Duration::hours(1);
    assert_eq!(
        parse_claude_auth_status(
            &json!({"loggedIn":true,"expiresAt":soon.to_rfc3339()}).to_string()
        )
        .unwrap()
        .auth,
        "expiring"
    );
    assert_eq!(
        parse_claude_auth_status(r#"{"loggedIn":true,"expiresAt":1}"#)
            .unwrap()
            .auth,
        "expired"
    );
    assert_eq!(
        parse_claude_auth_status(r#"{"loggedIn":false,"expiresAt":1}"#)
            .unwrap()
            .auth,
        "logged_out"
    );
    assert_eq!(
        parse_claude_auth_status(r#"{"loggedIn":true,"expiresAt":true}"#)
            .unwrap()
            .expires_at,
        None
    );
    for input in ["", "secret invalid", "[]", r#"{"loggedIn":"true"}"#] {
        assert!(parse_claude_auth_status(input).is_none());
    }
}

#[test]
fn claude_usage_formats_timezones_rollovers_and_fallback() {
    for (resets, expected) in [
        ("2027-01-01T00:00:00Z", Some("2027-01-01T00:00:00+00:00")),
        (
            "Dec 31, 8:30pm (Asia/Tokyo)",
            Some("2026-12-31T11:30:00+00:00"),
        ),
        ("Jan 01, 1:30am (UTC)", Some("2027-01-01T01:30:00+00:00")),
        ("9:00am (UTC)", Some("2026-12-31T09:00:00+00:00")),
        ("8:00am (UTC)", Some("2027-01-01T08:00:00+00:00")),
        ("11:30pm (+09:00)", Some("2026-12-31T14:30:00+00:00")),
        ("11:30pm (+0900)", Some("2026-12-31T14:30:00+00:00")),
        ("unknown time (Unknown/Zone)", None),
        ("11:30pm (aあb)", None),
    ] {
        for key in ["result", "message", "error"] {
            let payload =
                json!({key:format!("\u{1b}[32mSession: 12.345% used • resets {resets}\u{1b}[0m")});
            let r = parse_claude_usage_output(&payload.to_string(), "", now());
            assert_eq!(r.auth, "ok", "{resets}");
            assert_eq!(r.quota[0].used_percent, 12.35);
            assert_eq!(r.quota[0].label.as_deref(), Some("Session"));
            assert_eq!(r.quota[0].resets_at.as_deref(), expected, "{resets}");
            assert_eq!(r.quota[0].resets_text.as_deref(), Some(resets));
        }
    }
}

#[test]
fn claude_usage_errors_and_login_markers_do_not_leak() {
    for marker in [
        "not logged in",
        "please run /login",
        "OAuth token has expired",
        "authentication_failed",
        "login required",
    ] {
        let r = parse_claude_usage_output(
            &json!({"is_error":true,"error":format!("{marker} SECRET_TOKEN")}).to_string(),
            "",
            now(),
        );
        assert_eq!(r.auth, "login_required");
        assert!(!r.last_error.unwrap().contains("SECRET_TOKEN"));
    }
    assert_eq!(
        parse_claude_usage_output("{}", "not logged in SECRET", now()).auth,
        "login_required"
    );
    for input in [
        "invalid SECRET",
        "{}",
        r#"{"is_error":true,"result":"Session: 5% used · resets unknown"}"#,
    ] {
        let r = parse_claude_usage_output(input, "SECRET", now());
        assert_eq!(r.auth, "unknown");
        assert!(r.quota.is_empty());
        assert!(!r.last_error.unwrap().contains("SECRET"));
    }
}

#[test]
fn grok_billing_without_usage_percent_reads_as_zero_for_the_current_period() {
    let r = parse_grok_billing(&json!({"subscription_tier":"SuperGrok Lite","config":{
        "currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2027-01-01T09:00:00+09:00"},
        "prepaidBalance":{"val":0}}}));
    assert_eq!(r.quota.len(), 1);
    assert_eq!(r.quota[0].window, "7d");
    assert_eq!(r.quota[0].used_percent, 0.0);
    assert_eq!(
        r.quota[0].resets_at.as_deref(),
        Some("2027-01-01T00:00:00+00:00")
    );
}

#[test]
fn grok_billing_with_invalid_usage_percent_and_current_period_has_no_window() {
    let r = parse_grok_billing(&json!({"config":{
        "creditUsagePercent":true,
        "currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2027-01-01T09:00:00+09:00"}
    }}));
    assert!(r.quota.is_empty());
}

#[test]
fn grok_number_and_val_billing_and_invalid_percent() {
    for percent in [json!(31.125), json!({"val":31.125})] {
        let r = parse_grok_billing(
            &json!({"subscription_tier":" SuperGrok ","config":{"creditUsagePercent":percent,"currentPeriod":{"end":"2027-01-01T09:00:00+09:00"}}}),
        );
        assert_eq!(r.auth, "ok");
        assert_eq!(r.plan.as_deref(), Some("SuperGrok"));
        assert_eq!(r.quota[0].window, "7d");
        assert_eq!(r.quota[0].used_percent, 31.13);
        assert_eq!(
            r.quota[0].resets_at.as_deref(),
            Some("2027-01-01T00:00:00+00:00")
        );
        assert_eq!(r.quota[0].label.as_deref(), Some("Weekly"));
        assert_eq!(r.quota_source.as_deref(), Some("grok_acp_billing"));
    }
    for percent in [json!(true), json!("90"), json!({"val":null})] {
        assert!(
            parse_grok_billing(&json!({"config":{"creditUsagePercent":percent}}))
                .quota
                .is_empty()
        );
    }
    for (percent, expected) in [(-1.0, 0.0), (150.0, 100.0)] {
        assert_eq!(
            parse_grok_billing(&json!({"config":{"creditUsagePercent":percent}})).quota[0]
                .used_percent,
            expected
        );
    }
    assert_eq!(parse_grok_billing(&Value::Null).auth, "unknown");
    assert_eq!(
        parse_grok_billing(&json!({"subscription_tier":"a".repeat(129)}))
            .plan
            .unwrap()
            .len(),
        128
    );
}

#[test]
fn antigravity_group_paths_labels_buckets_and_bad_data() {
    let groups = json!([
        {"name":"Gemini models","buckets":[{"id":"gemini-week","window":"weekly","remaining_fraction":0.8,"reset_time":"2027-01-01T00:00:00Z"}]},
        {"name":"claude and gpt models","buckets":[{"window":"5h","remaining_fraction":-0.2,"resets_at":"2027-01-02T00:00:00Z"}]},
        {"name":"Gemini 4 Argon","buckets":[{"id":"argon","window":"session","remaining_fraction":2}]},
        {"name":"Custom","buckets":[{"id":"custom","name":"Daily","remaining_fraction":0.25},{"id":"bad","remaining_fraction":true},{"remaining_fraction":0.2}]},
        null, {"name":"no buckets"}
    ]);
    for p in [
        json!({"command":{"data":{"groups":groups}}}),
        json!({"data":{"groups":groups}}),
        json!({"groups":groups}),
    ] {
        let r = parse_antigravity_usage_output(&format!("\x1b[32m{p}\x1b[0m"), "");
        assert_eq!(r.auth, "ok");
        assert_eq!(r.quota.len(), 4);
        assert_eq!(
            r.quota[0].label.as_deref(),
            Some("Claude & GPT · Session (5h)")
        );
        assert_eq!(r.quota[0].used_percent, 100.0);
        assert_eq!(r.quota[1].label.as_deref(), Some("Gemini · Weekly"));
        assert_eq!(r.quota[1].used_percent, 20.0);
        assert_eq!(r.quota[2].label.as_deref(), Some("Argon · Session (5h)"));
        assert_eq!(r.quota[2].used_percent, 0.0);
        assert_eq!(r.quota[3].label.as_deref(), Some("Custom · Daily"));
        assert_eq!(r.quota_source.as_deref(), Some("agy_cli_usage"));
    }
    assert_eq!(
        parse_antigravity_usage_output(r#"{"groups":[]}"#, "").auth,
        "ok"
    );
    // 利用枠の小数に "401" が含まれても、成功した応答はログアウト扱いにしない。
    let success = json!({
        "status": "SUCCESS",
        "command": {"data": {"groups": [{"name": "Claude and GPT models", "buckets": [
            {"id": "3p-weekly", "name": "Weekly Limit Remaining", "window": "weekly",
             "remaining_fraction": 0.9790962934494019}
        ]}]}}
    });
    let r = parse_antigravity_usage_output(&success.to_string(), "");
    assert_eq!(r.auth, "ok");
    assert_eq!(r.quota.len(), 1);
    // 成功していない応答でも、数の一部の "401" はログインの要否に使わない。
    assert_ne!(
        parse_antigravity_usage_output(r#"{"remaining_fraction":0.9790962934494019}"#, "").auth,
        "logged_out"
    );
    assert_ne!(
        parse_antigravity_usage_output("{}", "request id 14012").auth,
        "logged_out"
    );
    assert_eq!(
        parse_antigravity_usage_output("{}", "HTTP 401 Unauthorized").auth,
        "logged_out"
    );
    assert_eq!(
        parse_antigravity_usage_output("{}", "status: 401").auth,
        "logged_out"
    );
    for marker in [
        "not logged in",
        "unauthenticated",
        "login required",
        "401",
        "please log in",
        "sign-in required",
    ] {
        assert_eq!(
            parse_antigravity_usage_output("{}", marker).auth,
            "logged_out"
        );
    }
    assert_eq!(
        parse_antigravity_usage_output("INVALID SECRET", "").auth,
        "unknown"
    );
    assert_eq!(
        parse_antigravity_usage_output(r#"{"status":"ERROR","groups":[]}"#, "").auth,
        "unknown"
    );
}

fn request(provider: &str) -> QuotaProbeRequest {
    QuotaProbeRequest {
        provider: provider.into(),
        binary: PathBuf::from("missing-quota-test-binary"),
        prefix_args: vec![],
        env: BTreeMap::new(),
        auth_file: None,
        fetch_quota: true,
        timeout: Duration::from_secs(3),
    }
}

#[tokio::test]
async fn unsupported_missing_binary_and_skip_heavy_calls() {
    assert_eq!(probe_quota(&request("other")).await.auth, "unknown");
    for provider in ["codex", "claude", "grok", "antigravity"] {
        let r = probe_quota(&request(provider)).await;
        assert_eq!(r.auth, "unknown");
        assert!(r.last_error.as_ref().is_some_and(|s| s.len() <= 200));
        if provider != "codex" {
            let mut req = request(provider);
            req.fetch_quota = false;
            let r = probe_quota(&req).await;
            assert!(r.quota.is_empty());
            assert!(r.last_error.is_none());
        }
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use chrono::Timelike;

    fn script(provider: &str, body: &str) -> (tempfile::TempDir, QuotaProbeRequest) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake CLI.sh");
        std::fs::write(&path, format!("set -eu\n{body}\n")).unwrap();
        let mut req = request(provider);
        req.binary = "/bin/sh".into();
        req.prefix_args = vec![path.to_string_lossy().into_owned()];
        req.env
            .insert("EXPECTED_HOME".into(), dir.path().display().to_string());
        (dir, req)
    }

    const CODEX: &str = r#"
[ "$*" = 'app-server --listen stdio://' ]
[ "$PWD" != "$EXPECTED_HOME" ]
IFS= read -r init
case "$init" in *'kotoyose-quota-probe'*) ;; *) exit 2;; esac
printf '%s\n' '{"method":"notification"}' '{"id":1,"result":{}}'
IFS= read -r initialized
case "$initialized" in *'"method":"initialized"'*) ;; *) exit 3;; esac
IFS= read -r account
case "$account" in *'"refreshToken":'"${EXPECT_REFRESH:-false}"*) ;; *) exit 4;; esac
printf '%s\n' '{"id":2,"result":{"account":{"planType":{"value":"plus"}}}}'
IFS= read -r rates
case "$rates" in *'account/rateLimits/read'*) ;; *) exit 5;; esac
printf '%s\n' '{"id":3,"result":{"rateLimits":{"primary":{"usedPercent":42,"windowDurationMins":300}}}}'
IFS= read -r ignored || :
"#;

    #[tokio::test]
    async fn codex_stdio_notifications_and_jwt_expiry() {
        let (dir, mut req) = script("openai", CODEX);
        let auth = dir.path().join("auth.json");
        for (expiry, expected) in [
            (Utc::now() + chrono::Duration::hours(100), "ok"),
            (Utc::now() + chrono::Duration::hours(60), "ok"),
            (Utc::now() + chrono::Duration::hours(1), "expiring"),
            (Utc::now() - chrono::Duration::hours(1), "ok"),
        ] {
            let jwt = format!(
                "head.{}.SECRET",
                URL_SAFE_NO_PAD.encode(json!({"exp":expiry.timestamp()}).to_string())
            );
            std::fs::write(
                &auth,
                json!({"tokens":{"id_token":"invalid","access_token":jwt}}).to_string(),
            )
            .unwrap();
            req.auth_file = Some(auth.clone());
            req.env.insert(
                "EXPECT_REFRESH".into(),
                (expiry <= Utc::now() + chrono::Duration::days(3)).to_string(),
            );
            let r = probe_quota(&req).await;
            assert_eq!(r.auth, expected, "{r:?}");
            assert_eq!(r.plan.as_deref(), Some("plus"));
            assert_eq!(r.quota[0].used_percent, 42.0);
            assert_eq!(r.expires_at.is_some(), expiry > Utc::now());
            assert!(r.last_error.is_none());
        }
        req.auth_file = None;
        req.env
            .insert("CODEX_HOME".into(), dir.path().display().to_string());
        assert_eq!(probe_quota(&req).await.auth, "ok");
    }

    fn jwt(expiry: DateTime<Utc>) -> String {
        format!(
            "head.{}.signature",
            URL_SAFE_NO_PAD.encode(json!({"exp":expiry.timestamp()}).to_string())
        )
    }

    #[tokio::test]
    async fn codex_uses_latest_token_expiry() {
        let (dir, mut req) = script("codex", CODEX);
        let later = Utc::now() + chrono::Duration::days(10);
        let earlier = Utc::now() - chrono::Duration::days(1);
        let auth = dir.path().join("auth.json");
        req.auth_file = Some(auth.clone());
        for (id, access) in [(earlier, later), (later, earlier)] {
            std::fs::write(
                &auth,
                json!({"tokens":{"id_token":jwt(id),"access_token":jwt(access)}}).to_string(),
            )
            .unwrap();
            let r = probe_quota(&req).await;
            assert_eq!(r.auth, "ok", "{r:?}");
            assert_eq!(
                r.expires_at,
                Some(later.with_nanosecond(0).unwrap().to_rfc3339())
            );
            assert!(r.last_error.is_none());
        }
    }

    #[tokio::test]
    async fn codex_rereads_persisted_refresh_expiry() {
        let refreshed = Utc::now() + chrono::Duration::days(10);
        let body = CODEX.replace(
            "printf '%s\\n' '{\"id\":2,\"result\":{\"account\":{\"planType\":{\"value\":\"plus\"}}}}'",
            &format!(
                "printf '%s\\n' '{}' > \"$EXPECTED_HOME/auth.json\"\nprintf '%s\\n' '{{\"id\":2,\"result\":{{\"account\":{{\"planType\":{{\"value\":\"plus\"}}}}}}}}'",
                json!({"tokens":{"access_token":jwt(refreshed)}})
            ),
        );
        assert_ne!(body, CODEX);
        let (dir, mut req) = script("codex", &body);
        let auth = dir.path().join("auth.json");
        std::fs::write(
            &auth,
            json!({"tokens":{"access_token":jwt(Utc::now() - chrono::Duration::hours(1))}})
                .to_string(),
        )
        .unwrap();
        req.auth_file = Some(auth);
        req.env.insert("EXPECT_REFRESH".into(), "true".into());
        let r = probe_quota(&req).await;
        assert_eq!(r.auth, "ok", "{r:?}");
        assert_eq!(
            r.expires_at,
            Some(refreshed.with_nanosecond(0).unwrap().to_rfc3339())
        );
        assert!(r.last_error.is_none());
    }

    #[tokio::test]
    async fn codex_stale_expiry_is_preserved_without_successful_quota_rpc() {
        for fetch_quota in [false, true] {
            let body = CODEX.replace(
                r#"{"id":3,"result":{"rateLimits":{"primary":{"usedPercent":42,"windowDurationMins":300}}}}"#,
                r#"{"id":3,"error":{"message":"unavailable"}}"#,
            );
            let (dir, mut req) = script("codex", &body);
            let auth = dir.path().join("auth.json");
            std::fs::write(
                &auth,
                json!({"tokens":{"access_token":jwt(Utc::now() - chrono::Duration::hours(1))}})
                    .to_string(),
            )
            .unwrap();
            req.auth_file = Some(auth);
            req.fetch_quota = fetch_quota;
            req.env.insert("EXPECT_REFRESH".into(), "true".into());
            let r = probe_quota(&req).await;
            assert_eq!(r.auth, "expired", "{r:?}");
            assert!(r.expires_at.is_some());
            assert_eq!(r.last_error.is_some(), fetch_quota);
        }
    }

    #[tokio::test]
    async fn codex_logged_out_and_fetch_disabled() {
        for (account, expected) in [("null", "logged_out"), (r#"{"plan_type":"team"}"#, "ok")] {
            let body = format!(
                r#"
read -r a
printf '%s\n' '{{"id":1,"result":{{}}}}'
read -r a
read -r a
printf '%s\n' '{{"id":2,"result":{{"account":{account}}}}}'
read -r a && exit 10
"#
            );
            let (_dir, mut req) = script("codex", &body);
            req.fetch_quota = false;
            let r = probe_quota(&req).await;
            assert_eq!(r.auth, expected);
            assert!(r.quota.is_empty());
            assert!(r.last_error.is_none());
        }
    }

    #[tokio::test]
    async fn grok_waits_for_initialize_before_billing() {
        let (_dir, mut req) = script(
            "grok",
            r#"
import json, os, select
assert json.loads(os.read(0, 4096))["id"] == 1
assert not select.select([0], [], [], 0.1)[0], "billing arrived before initialize completed"
print(json.dumps({"id": 1, "result": {}}), flush=True)
assert json.loads(os.read(0, 4096))["id"] == 2
print(json.dumps({"method": "progress"}), flush=True)
print(json.dumps({"id": 2, "result": {"subscription_tier": "pro"}}), flush=True)
os.read(0, 4096)
"#,
        );
        let path = PathBuf::from(&req.prefix_args[0]);
        let body = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, body.strip_prefix("set -eu\n").unwrap()).unwrap();
        req.binary = "/usr/bin/python3".into();
        let r = probe_quota(&req).await;
        assert_eq!(r.auth, "ok", "{r:?}");
        assert!(r.last_error.is_none());
    }

    #[tokio::test]
    async fn grok_stdio_billing_and_auth_error() {
        let (_dir, req) = script(
            "grok",
            r#"
[ "$*" = 'agent stdio' ]
read -r init
case "$init" in *'"protocolVersion":1'*) ;; *) exit 2;; esac
printf '%s\n' '{"id":1,"result":{}}'
read -r billing
case "$billing" in *'_x.ai/billing'*) ;; *) exit 3;; esac
printf '%s\n' '{"method":"progress"}' '{"id":2,"result":{"subscription_tier":"pro","config":{"creditUsagePercent":{"val":37}}}}'
read -r a || :
"#,
        );
        let r = probe_quota(&req).await;
        assert_eq!(r.auth, "ok", "{r:?}");
        assert_eq!(r.quota[0].used_percent, 37.0);
        for output in [
            "printf '%s\\n' '{\"id\":1,\"result\":{}}'\nread -r a\nprintf '%s\\n' '{\"id\":2,\"error\":{\"message\":\"unauthorized SECRET_TOKEN\"}}'",
            "printf '%s\\n' '{\"id\":1,\"error\":{\"message\":\"not authenticated SECRET_TOKEN\"}}'",
            "printf '%s\\n' 'not logged in SECRET_TOKEN' >&2",
        ] {
            let (_dir, req) = script("grok", &format!("read -r a\n{output}"));
            let r = probe_quota(&req).await;
            assert_eq!(r.auth, "logged_out", "{r:?}");
            assert!(r.last_error.is_none());
        }
    }

    #[tokio::test]
    async fn grok_initialize_failure_stops_before_billing() {
        let (_dir, req) = script(
            "grok",
            r#"
read -r init
printf '%s\n' '{"id":1,"error":{"message":"initialize failed SECRET_TOKEN"}}'
read -r billing && exit 2
"#,
        );
        let r = probe_quota(&req).await;
        assert_eq!(r.auth, "unknown");
        assert_eq!(r.last_error.as_deref(), Some("Quota probe failed"));
        assert!(r.quota.is_empty());
    }

    #[tokio::test]
    async fn claude_auth_short_circuit_merge_and_usage_fallback() {
        for (status, fetch, expected, count) in [
            (r#"{"loggedIn":false}"#, true, "logged_out", 0),
            (
                r#"{"loggedIn":true,"plan":"max","expiresAt":"2099-01-01T00:00:00Z"}"#,
                false,
                "ok",
                0,
            ),
            (
                r#"{"loggedIn":true,"plan":"max","expiresAt":1}"#,
                true,
                "expired",
                1,
            ),
            ("invalid", true, "ok", 1),
        ] {
            let body = format!(
                r#"
if [ "$*" = 'auth status' ]; then
 printf '%s\n' '{status}'
else
 [ "$*" = '-p /usage --output-format json' ]
 printf '%s\n' '{{"result":"Session: 40% used · resets unknown"}}'
fi
"#
            );
            let (_dir, mut req) = script("claude", &body);
            req.fetch_quota = fetch;
            let r = probe_quota(&req).await;
            assert_eq!(r.auth, expected, "{r:?}");
            assert_eq!(r.quota.len(), count);
            if status.contains("max") {
                assert_eq!(r.plan.as_deref(), Some("max"));
            }
        }
    }

    #[tokio::test]
    async fn antigravity_command_and_auth_failure() {
        let (_dir, req) = script(
            "agy",
            r#"
[ "$*" = '-p /usage --output-format json' ]
printf '%s\n' '{"groups":[{"name":"Gemini models","buckets":[{"id":"7d","remaining_fraction":0.5}]}]}'
"#,
        );
        assert_eq!(probe_quota(&req).await.quota[0].used_percent, 50.0);
        let (_dir, req) = script("agy", "printf '%s\\n' 'please log in SECRET' >&2\nexit 1");
        assert_eq!(probe_quota(&req).await.auth, "logged_out");
    }

    #[tokio::test]
    async fn timeout_bounded_output_rpc_error_and_no_secret_leak() {
        for provider in ["codex", "grok", "claude", "antigravity"] {
            let (_dir, mut req) = script(
                provider,
                "printf '%s\\n' SECRET_TOKEN >&2\nwhile :; do :; done",
            );
            req.timeout = Duration::from_millis(50);
            let r = probe_quota(&req).await;
            assert_eq!(r.auth, "unknown");
            assert!(
                r.last_error
                    .as_ref()
                    .is_some_and(|e| e.contains("timed out") && !e.contains("SECRET"))
            );
        }
        let (_dir, req) = script(
            "codex",
            "read -r a\nprintf '%s\\n' '{\"id\":1,\"error\":{\"message\":\"SECRET_TOKEN\"}}'",
        );
        assert_eq!(
            probe_quota(&req).await.last_error.as_deref(),
            Some("Quota probe failed")
        );
        let (_dir, req) = script(
            "codex",
            "read -r a\nhead -c 1100000 /dev/zero | tr '\\000' x",
        );
        assert_eq!(
            probe_quota(&req).await.last_error.as_deref(),
            Some("Quota probe failed")
        );
    }
}
