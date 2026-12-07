use super::*;

#[tokio::test]
async fn pure_rust_login_returns_cli_instructions_and_rejects_unknown_providers() {
    let home = tempfile::tempdir().unwrap();
    let (access, _, app) = test_router(home.path().into());
    let now = Instant::now();
    let code = access.issue(now).unwrap();
    let token = access.exchange(&code, now).unwrap().unwrap();
    let approved = home.path().join("provider-declarations/approved");
    std::fs::create_dir_all(&approved).unwrap();
    std::fs::write(approved.join("example.json"), "{}").unwrap();
    let response = call_api(&app, &access, &token, "/api/login/example", Some(json!({}))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["state"], "unsupported");
    assert!(body["message"].as_str().unwrap().contains("terminal"));
    let response = call_api(&app, &access, &token, "/api/login/unknown", Some(json!({}))).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[cfg(unix)]
#[tokio::test]
async fn login_check_classifies_real_cli_exit_codes_and_missing_commands() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let cli = home.path().join("fake-codex");
    let mut settings = crate::state::Settings::default();
    settings.provider_installs.insert(
        "codex-cli".into(),
        crate::state::ProviderInstallConfig {
            source: crate::state::InstallSource::Custom,
            custom_path: Some(cli.to_string_lossy().into_owned()),
        },
    );
    settings.provider_installs.insert(
        "agy".into(),
        crate::state::ProviderInstallConfig {
            source: crate::state::InstallSource::Custom,
            custom_path: Some(
                home.path()
                    .join("missing-agy")
                    .to_string_lossy()
                    .into_owned(),
            ),
        },
    );
    settings
        .save(home.path(), &crate::state::settings_revision(home.path()).0)
        .unwrap();
    let (access, state, app) = test_router(home.path().into());
    let now = Instant::now();
    let code = access.issue(now).unwrap();
    let token = access.exchange(&code, now).unwrap().unwrap();

    for (exit, event, expected) in [
        (None, "", "unknown"),
        (Some(0), "", "logged_in"),
        (Some(1), "", "logged_out"),
        (Some(0), "error", "login_required"),
        (Some(0), "done", "logged_in"),
    ] {
        state.auth_failures.observe_turn(
            home.path(),
            "codex",
            event,
            &json!({"code":"authentication_failed"}),
        );
        if let Some(exit) = exit {
            std::fs::write(
                &cli,
                format!("#!/bin/sh\n[ \"$*\" = 'login status' ] || exit 99\nexit {exit}\n"),
            )
            .unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let response = call_api(
            &app,
            &access,
            &token,
            "/api/login/status/codex",
            Some(json!({})),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["state"], expected);
        assert!(body.get("command").is_none());
    }

    let response = call_api(
        &app,
        &access,
        &token,
        "/api/login/status/agy",
        Some(json!({})),
    )
    .await;
    assert_eq!(body_json(response).await["state"], "unknown");

    let response = call_api(
        &app,
        &access,
        &token,
        "/api/login/status/unknown",
        Some(json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn login_routes_require_the_session_token() {
    let (access, _, app) = test_router(PathBuf::new());
    for (method, uri) in [
        (Method::POST, "/api/login/claude"),
        (Method::GET, "/api/login/claude"),
        (Method::DELETE, "/api/login/claude"),
        (Method::POST, "/api/login/claude/code"),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::HOST, &access.host)
                    .header(header::ORIGIN, &access.origin)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_login_filters_output_submits_code_verifies_status_and_cancels() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let cli = home.path().join("fake-claude");
    let mut settings = Settings::default();
    settings.provider_installs.insert(
        "claude-cli".into(),
        crate::state::ProviderInstallConfig {
            source: InstallSource::Custom,
            custom_path: Some(cli.to_string_lossy().into_owned()),
        },
    );
    settings
        .save(home.path(), &state::settings_revision(home.path()).0)
        .unwrap();
    let marker = home.path().join("authenticated");
    let script = format!(
        r#"#!/bin/sh
case "$*" in
"auth status --json")
    if [ -f '{}' ]; then printf '%s\n' '{{"loggedIn":true}}'; else exit 1; fi ;;
"auth login --claudeai")
    printf '%s\n' 'https://example.invalid/private' 'https://claude.ai/authorize'
    IFS= read -r code
    [ "$code" = pasted-code ] && touch '{}' ;;
*) exit 99 ;;
esac
"#,
        marker.display(),
        marker.display()
    );
    std::fs::write(&cli, script).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (access, state, app) = test_router(home.path().into());
    state.auth_failures.observe_turn(
        home.path(),
        "claude",
        "error",
        &json!({"code":"authentication_failed"}),
    );
    let now = Instant::now();
    let token = access
        .exchange(&access.issue(now).unwrap(), now)
        .unwrap()
        .unwrap();
    let start = async || {
        body_json(call_api(&app, &access, &token, "/api/login/claude", Some(json!({}))).await).await
    };
    let wait_for = async |key: &str, value: serde_json::Value| {
        timeout(Duration::from_secs(5), async {
            loop {
                let view =
                    body_json(call_api(&app, &access, &token, "/api/login/claude", None).await)
                        .await;
                if view[key] == value {
                    break view;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    };
    assert_eq!(start().await["state"], "running");
    let ready = wait_for("needs_code", json!(true)).await;
    assert_eq!(ready["url"], "https://claude.ai/authorize");
    assert!(!ready.to_string().contains("example.invalid"));
    assert_eq!(start().await, ready);
    let submit = async || {
        call_api(
            &app,
            &access,
            &token,
            "/api/login/claude/code",
            Some(json!({"code":"pasted-code"})),
        )
        .await
    };
    assert_eq!(submit().await.status(), StatusCode::OK);
    assert_eq!(submit().await.status(), StatusCode::UNPROCESSABLE_ENTITY);
    wait_for("state", json!("succeeded")).await;
    assert!(!state.auth_failures.requires_login(home.path(), "claude"));
    let status = call_api(
        &app,
        &access,
        &token,
        "/api/login/status/claude",
        Some(json!({})),
    )
    .await;
    assert_eq!(body_json(status).await["state"], "logged_in");

    assert_eq!(start().await["state"], "running");
    wait_for("needs_code", json!(true)).await;
    let cancelled = app
        .clone()
        .oneshot(
            Request::delete("/api/login/claude")
                .header(header::HOST, &access.host)
                .header(header::ORIGIN, &access.origin)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_json(cancelled).await, json!({"state":"cancelled"}));
    assert_eq!(submit().await.status(), StatusCode::UNPROCESSABLE_ENTITY);
    wait_for("state", json!("cancelled")).await;

    std::fs::write(
        &cli,
        "#!/bin/sh\nprintf '%s\\n' 'https://example.invalid/private'\n",
    )
    .unwrap();
    assert_eq!(start().await["state"], "running");
    let failed = wait_for("state", json!("failed")).await;
    assert!(failed["message"].is_string());
    assert_eq!(failed["command"], "claude auth login");
    assert!(failed.get("url").is_none());
    assert!(!failed.to_string().contains("example.invalid"));
}
#[cfg(unix)]
#[tokio::test]
async fn login_check_uses_provider_authentication_json_and_rejects_inconclusive_status() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let mut settings = crate::state::Settings::default();
    for (id, args) in [
        ("cursor", "status --format json"),
        ("grok", "models"),
        ("agy", "-p /usage --output-format json"),
    ] {
        let cli = home.path().join(id);
        std::fs::write(
            &cli,
            format!("#!/bin/sh\n[ \"$*\" = '{args}' ] || exit 99\ncat \"$0.output\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        settings.provider_installs.insert(
            id.into(),
            crate::state::ProviderInstallConfig {
                source: crate::state::InstallSource::Custom,
                custom_path: Some(cli.to_string_lossy().into_owned()),
            },
        );
    }
    settings
        .save(home.path(), &crate::state::settings_revision(home.path()).0)
        .unwrap();
    let (access, _, app) = test_router(home.path().into());
    let now = Instant::now();
    let code = access.issue(now).unwrap();
    let token = access.exchange(&code, now).unwrap().unwrap();

    for (id, output, expected) in [
        ("cursor", r#"{"isAuthenticated":false}"#, "logged_out"),
        ("cursor", r#"{"isAuthenticated":true}"#, "logged_in"),
        ("cursor", "{}", "unknown"),
        ("grok", "models available", "unknown"),
        ("agy", r#"{"status":"SUCCESS"}"#, "logged_in"),
        (
            "agy",
            r#"{"status":"ERROR","error":"authentication failed"}"#,
            "logged_out",
        ),
    ] {
        std::fs::write(home.path().join(format!("{id}.output")), output).unwrap();
        let response = call_api(
            &app,
            &access,
            &token,
            &format!("/api/login/status/{id}"),
            Some(json!({})),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["state"], expected, "{id}: {output}");
        assert!(body.get("command").is_none());
    }
}
