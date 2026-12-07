mod process;

use super::*;
use kotoyose_runtime::login::{
    LoginFlowKind, LoginSpec, extract_allowed_url, extract_user_code, login_spec, strip_ansi,
};

pub(crate) fn declaration_spec(id: &str) -> Option<LoginSpec> {
    login_spec(
        match id {
            "agy-cli" => "antigravity",
            "cursor-cli" => "cursor",
            "grok-build" => "grok",
            _ => return None,
        },
        false,
    )
}

pub(crate) fn local_command(home: &Path, id: &str, spec: &LoginSpec) -> Result<Vec<String>> {
    if let Some(entry) = crate::components::provider(id) {
        let declaration = provider_declaration_id(home, &Value::Null, spec.provider);
        if !matches!(spec.provider, "claude" | "codex")
            && crate::declarations::has_approval_file(home, declaration)
        {
            return login_declaration(home, declaration).map(|(_, argv)| argv);
        }
        let binary = entry.cli_path(home);
        #[cfg(windows)]
        return Ok(windows::windows_cli_command(&binary));
        #[cfg(not(windows))]
        return Ok(vec![binary.to_string_lossy().into_owned()]);
    }
    login_declaration(home, id).map(|(_, argv)| argv)
}

async fn verify_command(
    command: &[String],
    spec: &LoginSpec,
    mode: kotoyose_runtime::login::StatusMode,
) -> Result<LoginState> {
    let mut argv = command.to_vec();
    argv.extend(spec.status_command.iter().map(|arg| (*arg).to_owned()));
    #[cfg(windows)]
    let argv = windows::wrap(argv)?;
    let status_spec = builtin_status(spec.provider).context("missing login status spec")?;
    status_probe::probe_status(&argv, &status_spec, mode).await
}

pub(crate) fn supports_local_status(spec: &LoginSpec) -> bool {
    !spec.status_command.is_empty()
        && builtin_status(spec.provider).is_some_and(|status| supports_login_status(&status))
}

pub(crate) async fn check_local(home: &Path, id: &str, spec: &LoginSpec) -> Result<LoginState> {
    ensure!(!spec.status_command.is_empty(), "no login status command");
    verify_command(
        &local_command(home, id, spec)?,
        spec,
        kotoyose_runtime::login::StatusMode::LoginCheck,
    )
    .await
}

fn request(policy: &Policy, payload: &Value) -> Result<LoginSpec> {
    let provider = kotoyose_runtime::quota::normalize_provider(string(payload, "provider")?);
    let spec = login_spec(&provider, false).context("unsupported login provider")?;
    ensure!(
        policy
            .logins
            .iter()
            .any(|name| kotoyose_runtime::quota::normalize_provider(name) == provider),
        "login provider is not allowed by child policy"
    );
    ensure!(
        payload.get("command") == Some(&json!(spec.command)),
        "login command does not match pinned command"
    );
    Ok(spec)
}

pub(super) async fn run(
    (home, auth_failures): (&Path, &AuthFailures),
    fingerprint: &str,
    policy: &Policy,
    payload: &Value,
    sender: &mpsc::Sender<Event>,
    id: u32,
    inputs: mpsc::Receiver<String>,
) -> Result<()> {
    let spec = request(policy, payload)?;
    let command = provider_binary(home, fingerprint, payload, spec.provider)?;
    run_command((home, auth_failures), &spec, &command, sender, id, inputs).await
}

/// 失敗の記録用に、受け取った出力の量と末尾を、秘密と URL を伏せて返す。
fn output_summary(text: &str) -> String {
    let clean = strip_ansi(text);
    let chars: Vec<char> = clean.trim().chars().collect();
    let tail: String = chars[chars.len().saturating_sub(100)..].iter().collect();
    format!(
        "{} bytes of output, last: {}",
        text.len(),
        kotoyose_runtime::login::sanitize_login_error(&tail, "none")
    )
}

fn ready_output(text: &str, spec: &LoginSpec) -> Option<(String, Option<String>)> {
    let clean = strip_ansi(text);
    let url = extract_allowed_url(&clean, spec.url_hosts)?;
    let user_code = spec
        .user_code_regex
        .and_then(|pattern| extract_user_code(&clean, pattern));
    if spec.flow == LoginFlowKind::DeviceCode && user_code.is_none() {
        return None;
    }
    Some((url, user_code))
}

async fn run_command(
    context: (&Path, &AuthFailures),
    spec: &LoginSpec,
    command: &[String],
    sender: &mpsc::Sender<Event>,
    id: u32,
    inputs: mpsc::Receiver<String>,
) -> Result<()> {
    let (returncode, success) = interact(
        context,
        spec,
        command,
        inputs,
        |url, user_code| async move {
            emit(
                sender,
                Frame::new(id, "login_output", json!({"url":url,"user_code":user_code})),
            )
            .await
        },
    )
    .await?;
    emit(
        sender,
        Frame::new(
            id,
            "login_exit",
            json!({"returncode":returncode,"success":success}),
        ),
    )
    .await
}

pub(crate) async fn interact<F>(
    (home, auth_failures): (&Path, &AuthFailures),
    spec: &LoginSpec,
    command: &[String],
    mut inputs: mpsc::Receiver<String>,
    mut on_ready: impl FnMut(String, Option<String>) -> F,
) -> Result<(i32, bool)>
where
    F: Future<Output = Result<()>> + Send,
{
    let env = probe_env()
        .into_iter()
        .filter(|(key, _)| {
            matches!(
                key.as_str(),
                "HOME" | "CLAUDE_CONFIG_DIR" | "CODEX_HOME" | "GROK_HOME" | "CURSOR_CONFIG_DIR"
            )
        })
        .collect::<Vec<_>>();
    let mut process = process::Process::spawn(command, spec, &env)?;
    let work = async {
        let initial_deadline = tokio::time::sleep(Duration::from_secs(20));
        tokio::pin!(initial_deadline);
        let mut text = String::new();
        let mut ready = false;
        let mut submitted = false;
        let mut input_open = true;
        let mut pending_parse = false;
        let settle = tokio::time::sleep(Duration::from_millis(100));
        tokio::pin!(settle);
        loop {
            tokio::select! {
                _ = &mut initial_deadline, if !ready => bail!("login URL was not available within 20 seconds ({})", output_summary(&text)),
                _ = &mut settle, if pending_parse && !ready => {
                    if let Some((url, code)) = ready_output(&text, spec) {
                        on_ready(url, code).await?;
                        ready = true;
                    }
                    pending_parse = false;
                }
                code = inputs.recv(), if input_open => {
                    match code {
                        Some(code) if ready && matches!(spec.flow, LoginFlowKind::PasteCode) && !submitted => {
                            process.submit_code(&code).await?;
                            submitted = true;
                        }
                        None => input_open = false,
                        _ => {}
                    }
                }
                output = process.next_output() => {
                    let Some(output) = output else {
                        if !ready && let Some((url, code)) = ready_output(&text, spec) {
                            on_ready(url, code).await?;
                            ready = true;
                        }
                        break;
                    };
                    ensure!(text.len() + output.len() <= 256 * 1024, "login output too large");
                    text.push_str(&output);
                    if !ready {
                        pending_parse = true;
                        settle.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(100));
                    }
                }
            }
        }
        let exit = process.wait().await?;
        // URL を出さずに正常終了した CLI は、すでにログイン済みの可能性がある。
        // 状態確認のコマンドがあればそれで確かめ、なければ認証の要る要求の成功で判断する。
        ensure!(
            ready || exit.success(),
            "login ended without an allowed authentication URL ({})",
            output_summary(&text)
        );
        let mut success = exit.success();
        if success && !spec.status_command.is_empty() {
            success = verify_command(command, spec, kotoyose_runtime::login::StatusMode::Runner)
                .await?
                == LoginState::LoggedIn;
        }
        if success {
            auth_failures.clear(home, spec.provider);
        }
        Ok((exit.code().unwrap_or(-1), success))
    };
    match tokio::time::timeout(Duration::from_secs(spec.timeout_secs.min(600)), work).await {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(error)) => {
            let _ = process.cancel().await;
            Err(error)
        }
        Err(_) => {
            let _ = process.cancel().await;
            bail!("login timed out")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_summary_counts_bytes_and_hides_urls() {
        let text = "\u{1b}[2JAuthentication required. Visit https://accounts.google.com/o/oauth2/auth?state=abc to log in.";
        let summary = output_summary(text);
        assert!(summary.starts_with(&format!("{} bytes of output, last: ", text.len())));
        assert!(summary.contains("Authentication required."));
        assert!(!summary.contains("accounts.google.com"));
        assert_eq!(output_summary(""), "0 bytes of output, last: none");
    }

    #[test]
    fn pinned_command_and_explicit_login_policy_are_required() {
        let mut policy = Policy::default();
        policy.adapters.push("claude".into());
        let payload = json!({"provider":"claude","command":["auth","login","--claudeai"]});
        assert!(request(&policy, &payload).is_err());
        policy.logins.push("anthropic".into());
        assert_eq!(request(&policy, &payload).unwrap().provider, "claude");
        policy.adapters.clear();
        assert!(request(&policy, &payload).is_ok());
        for command in [
            json!(["setup-token"]),
            json!(["auth", "login"]),
            json!(["auth", "login", "--claudeai", "--other"]),
            Value::Null,
        ] {
            let mut invalid = payload.clone();
            invalid["command"] = command;
            assert!(request(&policy, &invalid).is_err());
        }
        let unknown = json!({"provider":"unknown","command":["login"]});
        assert!(request(&policy, &unknown).is_err());
    }

    #[test]
    fn every_supported_provider_uses_the_shared_pinned_spec() {
        for provider in ["claude", "codex", "cursor", "grok", "antigravity"] {
            let spec = login_spec(provider, false).unwrap();
            let policy = Policy {
                logins: vec![provider.into()],
                ..Policy::default()
            };
            let payload = json!({"provider":provider,"command":spec.command});
            assert_eq!(request(&policy, &payload).unwrap().provider, provider);
        }
    }

    #[cfg(unix)]
    async fn interact_without_url(script: &str) -> Result<(i32, bool)> {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let binary = directory.path().join("fake-agy");
        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let auth_failures = AuthFailures::default();
        auth_failures.observe_turn(
            directory.path(),
            "antigravity",
            "error",
            &json!({"code":"authentication_failed"}),
        );
        let spec = login_spec("antigravity", false).unwrap();
        let command = vec![binary.to_string_lossy().into_owned()];
        let (_input, inputs) = mpsc::channel(1);
        let result = interact(
            (directory.path(), &auth_failures),
            &spec,
            &command,
            inputs,
            |_, _| async { panic!("no login URL is expected") },
        )
        .await;
        if matches!(result, Ok((_, true))) {
            assert!(!auth_failures.requires_login(directory.path(), "antigravity"));
        }
        result
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn signed_in_antigravity_succeeds_without_a_login_url() {
        let result = interact_without_url(
            "#!/bin/sh\nprintf '%s\\n' '{\"status\":\"SUCCESS\",\"quota\":[{\"remaining_fraction\":1}]}'\n",
        )
        .await;
        assert_eq!(result.unwrap(), (0, true));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failing_command_without_a_login_url_is_still_an_error() {
        let error = interact_without_url("#!/bin/sh\nprintf 'not signed in\\n'\nexit 1\n")
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("without an allowed authentication URL")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_pty_paste_code_stream_preserves_the_full_url_and_safe_environment() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let binary = directory.path().join("fake-login");
        std::fs::write(
            &binary,
            "#!/bin/sh\nif [ ! -t 0 ]; then printf '%s\\n' '{\"status\":\"SUCCESS\"}'; exit 0; fi\n[ -t 0 ] && [ \"$BROWSER\" = true ] && [ \"$TERM\" = xterm-256color ] || exit 2\nprintf 'https://accounts.google.com'\nsleep 0.02\nprintf '/oauth?request=complete\\n'\nIFS= read -r code\n[ \"$code\" = pasted-code ]\n",
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let spec = login_spec("antigravity", false).unwrap();
        let command = vec![binary.to_string_lossy().into_owned()];
        let (sender, mut events) = mpsc::channel(4);
        let (input, inputs) = mpsc::channel(4);
        let auth_failures = AuthFailures::default();
        auth_failures.observe_turn(
            directory.path(),
            "antigravity",
            "error",
            &json!({"code":"authentication_failed"}),
        );
        let exchange = async {
            let Event::Read(Ok(Some(frame))) = events.recv().await.unwrap() else {
                panic!("expected login output");
            };
            assert_eq!(frame.envelope.kind, "login_output");
            assert_eq!(frame.envelope.stream, 18);
            assert_eq!(
                frame.payload().unwrap()["url"],
                "https://accounts.google.com/oauth?request=complete"
            );
            input.send("pasted-code".into()).await.unwrap();
            let Event::Read(Ok(Some(frame))) = events.recv().await.unwrap() else {
                panic!("expected login exit");
            };
            assert_eq!(frame.envelope.kind, "login_exit");
            assert_eq!(frame.payload().unwrap()["success"], true);
            assert!(!auth_failures.requires_login(directory.path(), "antigravity"));
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            let (result, ()) = tokio::join!(
                run_command(
                    (directory.path(), &auth_failures),
                    &spec,
                    &command,
                    &sender,
                    18,
                    inputs
                ),
                exchange
            );
            result.unwrap();
        })
        .await
        .unwrap();
    }
}
