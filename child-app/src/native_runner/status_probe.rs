use super::{Context, Result, StatusOperation, Value, ensure, probe_env, supports_login_status};
use std::time::Duration;

#[derive(Clone, Copy)]
pub(super) enum StatusMode {
    Runner,
    LoginCheck,
}

pub(crate) async fn login_status(
    command: &[String],
    spec: &StatusOperation,
) -> Result<&'static str> {
    ensure!(
        supports_login_status(spec),
        "status does not establish login state"
    );
    probe_status(command, spec, StatusMode::LoginCheck).await
}

pub(super) async fn status(command: &[String], spec: &StatusOperation) -> Result<&'static str> {
    probe_status(command, spec, StatusMode::Runner).await
}

pub(super) async fn probe_status(
    command: &[String],
    spec: &StatusOperation,
    mode: StatusMode,
) -> Result<&'static str> {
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
        classify_status(exit.success(), &out, &err, spec, mode)
    };
    tokio::time::timeout(Duration::from_secs(u64::from(spec.timeout_seconds)), work)
        .await
        .context("status timed out")?
}

pub(super) fn classify_status(
    success: bool,
    stdout: &[u8],
    stderr: &[u8],
    spec: &StatusOperation,
    mode: StatusMode,
) -> Result<&'static str> {
    if let Some(pattern) = &spec.signed_out_pattern {
        let pattern = regex::Regex::new(pattern)?;
        if pattern.is_match(&String::from_utf8_lossy(stdout))
            || pattern.is_match(&String::from_utf8_lossy(stderr))
        {
            return Ok("logged_out");
        }
    }
    if let Some(field) = &spec.success_json_field {
        let value: Value = serde_json::from_slice(stdout).context("invalid status JSON")?;
        let actual = value.get(field);
        let expected = spec.success_json_value.as_ref();
        if success && actual.is_some() && actual == expected {
            return Ok("logged_in");
        }
        if matches!(mode, StatusMode::LoginCheck) {
            ensure!(
                expected == Some(&Value::Bool(true)) && actual == Some(&Value::Bool(false)),
                "status JSON does not establish login state"
            );
        }
        return Ok("logged_out");
    }
    Ok(if success { "logged_in" } else { "logged_out" })
}
