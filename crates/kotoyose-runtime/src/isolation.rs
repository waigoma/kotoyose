use crate::RuntimeError;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::process::{Child, Command};

/// 必要な OS 環境だけを継承する。認証値は各 driver が明示的に追加する。
pub fn safe_env() -> BTreeMap<OsString, OsString> {
    const KEEP: &[&str] = &[
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "SYSTEMROOT",
        "WINDIR",
        "PATH",
        "PATHEXT",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "USER",
        "LOGNAME",
        "COMSPEC",
    ];
    std::env::vars_os()
        .filter(|(key, _)| {
            KEEP.iter()
                .any(|k| key.to_string_lossy().eq_ignore_ascii_case(k))
        })
        .collect()
}
/// symlink を解決した実パスで root 内のディレクトリであることを確認する。
pub fn validate_cwd(cwd: &Path, roots: &[PathBuf]) -> Result<PathBuf, RuntimeError> {
    let actual = cwd.canonicalize()?;
    if !actual.is_dir()
        || !roots
            .iter()
            .any(|r| r.canonicalize().is_ok_and(|r| actual.starts_with(r)))
    {
        return Err(RuntimeError::IsolationError(
            "cwd outside allowed roots".into(),
        ));
    }
    Ok(actual)
}
/// Linux bwrap の実行可否を検査する。
pub fn bwrap_available() -> bool {
    cfg!(target_os = "linux")
        && std::process::Command::new("bwrap")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}
/// カーネルが公開する Landlock 設定の存在を検査する。実行時の強制適用を保証しない。
pub fn landlock_available() -> bool {
    cfg!(target_os = "linux")
        && std::fs::read_to_string("/sys/kernel/security/lsm")
            .is_ok_and(|s| s.split(',').any(|v| v.trim() == "landlock"))
}
pub(crate) fn command(binary: &str, args: &[String], cwd: Option<&str>) -> Command {
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .env_clear()
        .envs(safe_env())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000 | 0x00000200);
    cmd
}
/// 所有する子プロセスとプロセスグループを回収する。
pub async fn teardown(child: &mut Child) {
    kill_tree(child.id());
    let _ = child.kill().await;
    let _ = child.wait().await;
}
fn kill_tree(pid: Option<u32>) {
    if let Some(pid) = pid {
        #[cfg(unix)]
        {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}
pub(crate) struct ProcessGuard(pub Child, pub Option<u32>);
impl Drop for ProcessGuard {
    fn drop(&mut self) {
        kill_tree(self.1);
        let _ = self.0.start_kill();
    }
}
