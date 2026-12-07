use super::{Context, Result, StatusOperation, ensure, probe_env, supports_login_status};
use kotoyose_protocol::LoginState;
use kotoyose_runtime::login::{StatusMode, classify_status};
use std::time::Duration;

pub(crate) async fn login_status(command: &[String], spec: &StatusOperation) -> Result<LoginState> {
    ensure!(
        supports_login_status(spec),
        "status does not establish login state"
    );
    probe_status(command, spec, StatusMode::LoginCheck).await
}

pub(super) async fn status(command: &[String], spec: &StatusOperation) -> Result<LoginState> {
    probe_status(command, spec, StatusMode::Runner).await
}

pub(super) async fn probe_status(
    command: &[String],
    spec: &StatusOperation,
    mode: StatusMode,
) -> Result<LoginState> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    let mut cmd = tokio::process::Command::new(command.first().context("empty status command")?);
    cmd.args(&command[1..])
        .env_clear()
        .envs(probe_env())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd.spawn()?;
    let mut stdout = child.stdout.take().context("status stdout")?;
    let mut stderr = child.stderr.take().context("status stderr")?;
    let work = async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut stdout = (&mut stdout).take(65537);
        let mut stderr = (&mut stderr).take(65537);
        let (a, b, c) = tokio::join!(
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut err),
            child.wait()
        );
        a?;
        b?;
        let exit = c?;
        if matches!(mode, StatusMode::LoginCheck) {
            ensure!(
                exit.code().is_some(),
                "status command terminated without an exit code"
            );
        }
        ensure!(
            out.len() <= 65536 && err.len() <= 65536,
            "status output too large"
        );
        Ok(classify_status(exit.success(), &out, &err, spec, mode)?)
    };
    tokio::time::timeout(Duration::from_secs(u64::from(spec.timeout_seconds)), work)
        .await
        .context("status timed out")?
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn antigravity_status_that_never_exits_times_out() {
    let mut spec = kotoyose_runtime::login::builtin_status("antigravity").unwrap();
    spec.timeout_seconds = 1;
    let command = [
        "/bin/sh".into(),
        "-c".into(),
        r#"printf '%s\n' '{"status":"ERROR","error":"authentication failed or timed out"}'; exec /bin/sleep 10"#.into(),
    ];
    let error = login_status(&command, &spec).await.unwrap_err();
    assert_eq!(error.to_string(), "status timed out");
}
