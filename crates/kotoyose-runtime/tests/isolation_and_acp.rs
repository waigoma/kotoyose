#![cfg(unix)]
mod common;
use common::*;
use kotoyose_domain::{AuthConfig, Surface};
use kotoyose_runtime::{AcpDriver, AgentDriver, RuntimeDispatcher, isolation};
use std::os::unix::fs::PermissionsExt;

#[cfg(target_os = "linux")]
#[test]
fn sandbox_mounts_and_invalid_paths() {
    if !isolation::bwrap_available() {
        return;
    }
    let cwd = tempfile::tempdir().unwrap();
    let auth = tempfile::tempdir().unwrap();
    for (surface, mount) in [
        (Surface::Read, "--ro-bind"),
        (Surface::Write, "--bind"),
        (Surface::Full, "--bind"),
    ] {
        let cmd = isolation::isolated_command(
            "/bin/echo",
            &["hello".into()],
            cwd.path().to_str(),
            surface,
            auth.path().to_str(),
        )
        .unwrap();
        let args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let cwd = cwd
            .path()
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let auth = auth
            .path()
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(args.windows(3).any(|a| a == [mount, &cwd, &cwd]));
        assert!(args.windows(3).any(|a| a == ["--bind", &auth, &auth]));
        assert!(args.windows(2).any(|a| a == ["--chdir", &cwd]));
        assert!(args.windows(2).any(|a| a == ["--tmpfs", "/"]));
        assert!(args.iter().any(|a| a == "--unshare-all"));
    }
    assert!(
        isolation::isolated_command("/nonexistent/binary", &[], None, Surface::Read, None).is_err()
    );
    assert!(
        isolation::isolated_command(
            "/bin/echo",
            &[],
            Some("/nonexistent/cwd"),
            Surface::Read,
            None
        )
        .is_err()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn real_bwrap_echo() {
    if !isolation::bwrap_available() {
        return;
    }
    let output =
        isolation::isolated_command("/bin/echo", &["hello".into()], None, Surface::Read, None)
            .unwrap()
            .output()
            .await
            .unwrap();
    // CI やコンテナでは bwrap がインストール済みでも user namespace が禁止される。
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        if error.contains("Operation not permitted")
            || error.contains("No permissions to create new namespace")
            || error.contains("Creating new namespace failed")
        {
            eprintln!("bwrap execution unavailable: {error}");
            return;
        }
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"hello\n");
}

#[cfg(target_os = "linux")]
#[test]
fn sandbox_binds_launcher_and_target_parents() {
    if !isolation::bwrap_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join(".local/bin");
    let target = dir.path().join("package");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    let executable = target.join("cli");
    std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let link = bin.join("agent");
    std::os::unix::fs::symlink(&executable, &link).unwrap();
    let cmd = isolation::isolated_command(link.to_str().unwrap(), &[], None, Surface::Read, None)
        .unwrap();
    let args: Vec<_> = cmd.as_std().get_args().collect();
    for parent in [&bin, &target] {
        assert!(args.windows(3).any(|a| a[0] == "--ro-bind"
            && a[1] == parent.as_os_str()
            && a[2] == parent.as_os_str()));
    }
    assert_eq!(args.last().unwrap(), &link.as_os_str());
}

#[tokio::test]
async fn acp_subscription_environment_and_path() {
    for use_home in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(
            dir.path(),
            r#"
home=os.environ['HOME']
assert os.environ['XDG_CONFIG_HOME']==home+'/.config'
assert os.environ['XDG_DATA_HOME']==home+'/.local/share'
assert os.environ['GROK_HOME']==home
assert os.environ['CURSOR_CONFIG_DIR']==home
assert os.environ['PATH']
assert sys.argv[1]==home
v=read();reply(v,{'protocolVersion':1})
v=read();reply(v,{'sessionId':'auth-session','models':{'currentModelId':'test-model','availableModels':[{'modelId':'test-model'}]}})
v=read();reply(v,{'stopReason':'end_turn'})
"#,
        );
        let path = dir.path().to_string_lossy().into_owned();
        let auth = AuthConfig::Subscription {
            config_dir: (!use_home).then(|| path.clone()),
            home: use_home.then(|| path.clone()),
        };
        let command = vec![binary, path];
        let driver = AcpDriver::with_auth(command.clone(), auth.clone());
        success(
            &collect(driver.run_turn(request()).await.unwrap(), None).await,
            Some("auth-session"),
        );
        let mut dispatcher = RuntimeDispatcher::default();
        dispatcher.acp_commands.insert("fake".into(), command);
        let connection = kotoyose_domain::Connection {
            driver: kotoyose_domain::Driver::Acp,
            auth,
            on: kotoyose_domain::Placement::Local,
            provider: Some("fake".into()),
            data_policy: Default::default(),
            show_quota: true,
        };
        success(
            &collect(
                dispatcher.run_turn(&connection, request()).await.unwrap(),
                None,
            )
            .await,
            Some("auth-session"),
        );
    }
}

#[test]
fn discovery_registers_grok_aliases_and_preserves_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("tools/grok/1.0/grok");
    std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
    std::fs::write(&tool, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut dispatcher = RuntimeDispatcher::default();
    dispatcher
        .acp_commands
        .insert("grok-build".into(), vec!["configured".into()]);
    dispatcher.discover_host_acp_commands(Some(dir.path()));
    for alias in ["grok", "grok-cli"] {
        let command = &dispatcher.acp_commands[alias];
        assert_eq!(command[1], "acp");
        // PATH のホストインストールは tools より優先される。
        if !std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|dir| {
            ["grok", "grok-cli", "grok-build"]
                .iter()
                .any(|name| dir.join(name).is_file())
        }) {
            assert_eq!(command[0], tool.to_string_lossy());
        }
    }
    assert_eq!(dispatcher.acp_commands["grok-build"], ["configured"]);
    dispatcher.discover_host_acp_commands(Some(dir.path()));
    assert_eq!(dispatcher.acp_commands["grok-build"], ["configured"]);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn sandbox_credentials_and_explicit_mcp_file_mount() {
    if !isolation::bwrap_available() {
        return;
    }
    let auth = tempfile::tempdir().unwrap();
    std::fs::write(auth.path().join("master.key"), "secret").unwrap();
    assert!(matches!(
        isolation::isolated_command("/bin/cat", &[], None, Surface::Read, auth.path().to_str()),
        Err(kotoyose_runtime::RuntimeError::IsolationError(_))
    ));
    for forbidden in [Some("/".to_owned()), std::env::var("HOME").ok()]
        .into_iter()
        .flatten()
    {
        assert!(
            isolation::isolated_command("/bin/cat", &[], None, Surface::Read, Some(&forbidden))
                .is_err()
        );
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), "{\"mcpServers\":{}}").unwrap();
    let dst = std::path::Path::new("/run/kotoyose/mcp-config.json");
    let mut cmd = isolation::isolated_command_with_mounts(
        "/bin/cat",
        &[dst.to_string_lossy().into_owned()],
        None,
        Surface::Read,
        None,
        &[(file.path(), dst)],
    )
    .unwrap();
    let args: Vec<_> = cmd
        .as_std()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let tmp = args
        .windows(2)
        .position(|a| a == ["--tmpfs", "/tmp"])
        .unwrap();
    let mount = args
        .windows(3)
        .position(|a| {
            a[0] == "--ro-bind"
                && a[1] == file.path().to_string_lossy()
                && a[2] == dst.to_string_lossy()
        })
        .unwrap();
    assert!(mount > tmp);
    if let Ok(home) = std::env::var("HOME") {
        for forbidden in [
            home.clone(),
            format!("{home}/.local"),
            format!("{home}/.local/share/kotoyose"),
        ] {
            assert!(
                !args
                    .windows(3)
                    .any(|a| a[0] == "--ro-bind" && a[1] == forbidden)
            );
        }
    }
    let output = cmd.output().await.unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    if !output.status.success()
        && (error.contains("Operation not permitted")
            || error.contains("No permissions to create new namespace")
            || error.contains("Creating new namespace failed"))
    {
        eprintln!("bwrap execution unavailable: {error}");
        return;
    }
    assert!(output.status.success(), "{error}");
    assert_eq!(output.stdout, b"{\"mcpServers\":{}}");
}
