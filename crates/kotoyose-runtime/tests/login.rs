use kotoyose_runtime::login::*;

#[test]
fn url_requires_https_and_exact_allowlisted_host() {
    let hosts = ["claude.com", "auth.openai.com"];
    for text in [
        "http://claude.com/login",
        "https://claude.com.evil.test/login",
        "https://evil.test/claude.com",
        concat!("https://claude.com", "@evil.test/"),
        concat!("https://user", "@claude.com/login"),
        "javascript:https://claude.com/",
        "https://evil.test/?next=https://claude.com/",
        "https://claude.com./login",
        "https://claude.com:8443/login",
    ] {
        assert_eq!(extract_allowed_url(text, &hosts), None, "{text}");
    }
    assert_eq!(
        extract_allowed_url("Open (https://CLAUDE.com/oauth?a=b).", &hosts).as_deref(),
        Some("https://claude.com/oauth?a=b")
    );
    assert_eq!(
        extract_allowed_url(
            "https://evil.test/ then https://auth.openai.com/device",
            &hosts
        )
        .as_deref(),
        Some("https://auth.openai.com/device")
    );
    assert_eq!(
        extract_allowed_url("\x1b[32mhttps://claude.com/login\x1b[0m", &hosts).as_deref(),
        Some("https://claude.com/login")
    );
}

#[test]
fn terminal_escape_sequences_cannot_forge_output() {
    assert_eq!(
        strip_ansi("\x1b[31mhello\x1b[0m\x1b]0;hidden\x07 world\x00\x08\x7f"),
        "hello world"
    );
    assert_eq!(
        strip_ansi("a\x1b]8;;https://evil.test\x1b\\b\x1b]8;;\x1b\\c"),
        "abc"
    );
    assert_eq!(strip_ansi("a\x1b(Bb\x1b7c\nnext\tline"), "abc next line");
    assert_eq!(strip_ansi("visible\x1b]unterminated secret"), "visible");
    assert_eq!(strip_ansi("one\x1bPsecret\x1b\\two"), "onetwo");
}

#[test]
fn login_code_boundaries_and_control_rejection() {
    for code in ["x", "abc-DEF_123", "認証コード"] {
        assert_eq!(validate_login_code(code).unwrap(), code);
    }
    assert!(validate_login_code(&"x".repeat(512)).is_ok());
    assert!(validate_login_code(&"認".repeat(512)).is_ok());
    for code in [
        "",
        "has space",
        "\r",
        "\n",
        "a\tb",
        "a\0b",
        "a\u{85}b",
        "a\u{a0}b",
        "a\u{2003}b",
        "a\x1bb",
    ] {
        assert!(validate_login_code(code).is_err(), "{code:?}");
    }
    assert!(validate_login_code(&"x".repeat(513)).is_err());
}

#[test]
fn setup_tokens_are_internal_and_errors_are_redacted() {
    let token = format!("sk-ant-oat{}", "aB_01-".repeat(5));
    assert_eq!(
        extract_claude_setup_token(&format!("Token:\n\x1b[32m{token}\x1b[0m")),
        Some(token.clone())
    );
    assert!(extract_claude_setup_token("sk-ant-oatshort").is_none());
    let error = sanitize_login_error(
        &format!("\x1b[31mfailed {token} https://claude.com/login?secret=value"),
        "failed",
    );
    assert!(!error.contains(&token));
    assert!(!error.contains("https://"));
    assert!(!error.contains("secret=value"));
    assert_eq!(sanitize_login_error("", "Login failed"), "Login failed");
    assert_eq!(
        sanitize_login_error(&"認".repeat(300), "failed")
            .chars()
            .count(),
        200
    );
}

#[test]
fn provider_commands_and_device_codes_are_pinned() {
    assert!(login_spec("unknown", false).is_none());
    assert_eq!(
        login_spec("claude", true).unwrap().command,
        &["setup-token"]
    );
    assert!(
        login_spec("claude", true)
            .unwrap()
            .status_command
            .is_empty()
    );
    for provider in ["claude", "codex", "grok", "cursor", "antigravity"] {
        let spec = login_spec(provider, false).unwrap();
        assert_eq!(spec.provider, provider);
        assert!(spec.timeout_secs <= 600);
        let json = serde_json::to_string(&spec.flow).unwrap();
        assert!(json.contains('_'));
    }
    let spec = login_spec("codex", false).unwrap();
    let pattern = spec.user_code_regex.unwrap();
    assert_eq!(
        extract_user_code("Code: Ab12-Cd345", pattern).as_deref(),
        Some("Ab12-Cd345")
    );
    assert!(extract_user_code("abc-1234 abcde-12345", pattern).is_none());
    assert!(extract_user_code("anything", "(").is_none());
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, time::Duration};

    fn script(dir: &std::path::Path, contents: &str) -> std::path::PathBuf {
        let path = dir.join("fake-cli");
        std::fs::write(&path, contents).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    async fn output_until(process: &mut InteractiveLogin, expected: &str) -> String {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut text = String::new();
            while let Some(chunk) = process.next_output().await {
                text.push_str(&chunk);
                if text.contains(expected) {
                    break;
                }
            }
            assert!(text.contains(expected), "{text:?}");
            text
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn paste_code_uses_real_tty_isolated_cwd_and_minimal_env() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(
            dir.path(),
            "#!/bin/sh\n[ -t 0 ] && [ -t 1 ] && [ -t 2 ] || exit 2\n[ \"$BROWSER\" = true ] || exit 3\n[ \"$TERM\" = xterm-256color ] || exit 4\n[ \"$PWD\" != \"$CLAUDE_CONFIG_DIR\" ] || exit 5\n[ \"$HOME\" = \"$CLAUDE_CONFIG_DIR\" ] || exit 6\n[ -z \"$ANTHROPIC_API_KEY\" ] || exit 7\nprintf 'https://claude.com/login\\n'\nIFS= read -r code\n[ \"$code\" = abc-123 ] || exit 8\nprintf 'accepted\\n'\n",
        );
        let env = vec![
            (
                "CLAUDE_CONFIG_DIR".into(),
                dir.path().to_string_lossy().into_owned(),
            ),
            ("HOME".into(), dir.path().to_string_lossy().into_owned()),
        ];
        let mut process =
            InteractiveLogin::spawn(&bin, &login_spec("claude", false).unwrap(), &env).unwrap();
        output_until(&mut process, "https://claude.com/login").await;
        process.submit_code("abc-123").await.unwrap();
        let text = output_until(&mut process, "accepted").await;
        assert!(!text.contains("abc-123"), "PTY must not echo code");
        assert!(process.wait().await.unwrap().success());
    }

    #[tokio::test]
    async fn device_code_needs_no_stdin_and_both_streams_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(
            dir.path(),
            "#!/bin/sh\nprintf 'https://auth.openai.com/device\\n'\nprintf 'ABCD-12345\\n' >&2\n",
        );
        let spec = login_spec("codex", false).unwrap();
        let mut process = InteractiveLogin::spawn(&bin, &spec, &[]).unwrap();
        let text = output_until(&mut process, "ABCD-12345").await;
        assert!(extract_allowed_url(&text, spec.url_hosts).is_some());
        assert_eq!(
            extract_user_code(&text, spec.user_code_regex.unwrap()).as_deref(),
            Some("ABCD-12345")
        );
        assert!(process.wait().await.unwrap().success());
    }

    #[tokio::test]
    async fn cancellation_kills_process_group_and_reaps() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(
            dir.path(),
            "#!/bin/sh\nsleep 60 &\nprintf 'pid:%s child:%s\\n' \"$$\" \"$!\"\nwait\n",
        );
        let mut process =
            InteractiveLogin::spawn(&bin, &login_spec("cursor", false).unwrap(), &[]).unwrap();
        let text = output_until(&mut process, "child:").await;
        let pid = text
            .split("pid:")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<i32>()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), process.cancel())
            .await
            .unwrap()
            .unwrap();
        assert!(!process.wait().await.unwrap().success());
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn cancellation_after_wait_kills_remaining_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(
            dir.path(),
            "#!/bin/sh\ntrap '' HUP\nsleep 60 &\nprintf 'child:%s\\n' \"$!\"\n",
        );
        let mut process =
            InteractiveLogin::spawn(&bin, &login_spec("cursor", false).unwrap(), &[]).unwrap();
        let text = output_until(&mut process, "child:").await;
        let pid: i32 = text
            .split("child:")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(process.wait().await.unwrap().success());
        process.cancel().await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
                if stat.as_ref().map_or(true, |s| {
                    s.split(") ")
                        .nth(1)
                        .is_some_and(|tail| tail.starts_with('Z'))
                }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn drop_stops_login_and_invalid_environment_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(
            dir.path(),
            "#!/bin/sh\nprintf 'pid:%s\\n' \"$$\"\nsleep 60\n",
        );
        let spec = login_spec("cursor", false).unwrap();
        assert!(
            InteractiveLogin::spawn(&bin, &spec, &[("LD_PRELOAD".into(), "evil".into())]).is_err()
        );
        let mut process = InteractiveLogin::spawn(&bin, &spec, &[]).unwrap();
        let text = output_until(&mut process, "pid:").await;
        let pid = text
            .split("pid:")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<i32>()
            .unwrap();
        drop(process);
        tokio::time::timeout(Duration::from_secs(3), async {
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
}
