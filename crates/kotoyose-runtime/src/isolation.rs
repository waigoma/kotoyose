use crate::RuntimeError;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::process::{Child, Command};

/// ホーム内の資格情報ディレクトリ。Library のリンク拒否にも共用する。
pub const CREDENTIAL_DIRECTORIES: &[&str] = &[
    ".ssh",
    ".aws",
    ".azure",
    ".gnupg",
    ".kube",
    ".docker",
    ".config/gcloud",
];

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
        || !safe_writable_directory(&actual)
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
/// Windows の `.cmd` / `.bat` (npm の `codex.cmd` など) もパスのまま渡す。標準ライブラリが
/// `cmd.exe /c` 経由にして引数をエスケープし、安全に渡せない引数は起動エラーにする。
/// ここで `cmd.exe /C` を組むと、引数内の `&` などがコマンドとして実行される。
pub(crate) fn command(binary: &str, args: &[String], cwd: Option<&str>) -> Command {
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .env_clear()
        .envs(safe_env())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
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
/// Linux の bwrap で実行する。cwd と認証ディレクトリは既存のディレクトリに限る。
/// Linux 以外、bwrap 不在、またはパスが無効な場合は失敗する。
pub fn isolated_command(
    binary: &str,
    args: &[String],
    cwd: Option<&str>,
    surface: kotoyose_domain::Surface,
    home_dir: Option<&str>,
) -> Result<Command, RuntimeError> {
    isolated_command_with_mounts(binary, args, cwd, surface, home_dir, &[])
}

/// 追加の読み取り専用ファイルまたはディレクトリを sandbox 内へ公開する。dst は絶対パス。
/// ディレクトリは symlink でなく、資格情報や Kotoyose の状態を含まない場所に限り、
/// dst は `/run/kotoyose/` 配下に限る。隔離条件と失敗条件は `isolated_command` と同じ。
pub fn isolated_command_with_mounts(
    binary: &str,
    args: &[String],
    cwd: Option<&str>,
    surface: kotoyose_domain::Surface,
    home_dir: Option<&str>,
    extra_ro_files: &[(&Path, &Path)],
) -> Result<Command, RuntimeError> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (binary, args, cwd, surface, home_dir, extra_ro_files);
        Err(RuntimeError::IsolationError(
            "bwrap isolation is only supported on Linux".into(),
        ))
    }
    #[cfg(target_os = "linux")]
    {
        let bwrap = find_executable("/usr/bin/bwrap")
            .or_else(|| find_executable("bwrap"))
            .ok_or_else(|| RuntimeError::IsolationError("bwrap is not installed".into()))?;
        let original = find_executable(binary).ok_or_else(|| {
            RuntimeError::IsolationError(format!("executable not found: {binary}"))
        })?;
        let canonical = original.canonicalize()?;
        let mut cmd = command(
            bwrap
                .to_str()
                .ok_or_else(|| RuntimeError::IsolationError("invalid bwrap path".into()))?,
            &[],
            None,
        );
        cmd.stderr(Stdio::piped());
        cmd.args([
            "--unshare-all",
            "--share-net",
            "--die-with-parent",
            "--new-session",
            "--cap-drop",
            "ALL",
            "--tmpfs",
            "/",
        ]);
        for path in [
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/etc/ssl",
            "/etc/resolv.conf",
            "/etc/hosts",
            "/etc/passwd",
            "/etc/group",
            "/etc/nsswitch.conf",
            "/etc/ca-certificates",
            "/etc/alternatives",
        ] {
            if Path::new(path).exists() {
                cmd.args(["--ro-bind", path, path]);
            }
        }
        cmd.args([
            "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/home",
        ]);
        for (src, dst) in extra_ro_files {
            let directory = std::fs::symlink_metadata(src)
                .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
            let valid_directory = directory && safe_tool_directory(src) && valid_mount_target(dst);
            if !(src.is_file() || valid_directory)
                || !valid_mount_target(dst)
                || !safe_tool_directory(src)
            {
                return Err(RuntimeError::IsolationError(
                    "invalid read-only file mount".into(),
                ));
            }
            if (dst.starts_with("/run") || dst.starts_with("/tmp"))
                && let Some(parent) = dst.parent()
            {
                cmd.arg("--dir").arg(parent);
            }
            cmd.arg("--ro-bind").arg(src).arg(dst);
        }
        let mut tools = std::collections::BTreeSet::new();
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            for name in [
                ".local/bin",
                ".local/lib",
                ".local/share/kotoyose/tools",
                ".npm-global",
                ".nvm",
                ".cargo/bin",
            ] {
                let path = home.join(name);
                if path.is_dir() && safe_executable_parent(&path) {
                    tools.insert(path);
                }
            }
        }
        for path in [&original, &canonical] {
            if !["/usr", "/bin", "/sbin", "/lib", "/lib64"]
                .iter()
                .any(|root| path.starts_with(root))
                && let Some(parent) = path.parent()
            {
                if !safe_executable_parent(parent) {
                    return Err(RuntimeError::IsolationError(
                        "unsafe executable parent directory".into(),
                    ));
                }
                tools.insert(parent.to_path_buf());
            }
        }
        for path in tools {
            cmd.arg("--ro-bind").arg(&path).arg(&path);
        }
        if let Some(cwd) = cwd {
            let cwd = existing_directory(cwd)?;
            if !safe_writable_directory(&cwd) {
                return Err(RuntimeError::IsolationError(
                    "unsafe working directory".into(),
                ));
            }
            cmd.arg(if surface == kotoyose_domain::Surface::Read {
                "--ro-bind"
            } else {
                "--bind"
            })
            .arg(&cwd)
            .arg(&cwd);
            cmd.arg("--chdir").arg(cwd);
        } else {
            cmd.args(["--chdir", "/tmp"]);
        }
        if let Some(home) = home_dir {
            let source = existing_directory(home)?;
            if !safe_writable_directory(&source) {
                return Err(RuntimeError::IsolationError(
                    "unsafe authentication directory".into(),
                ));
            }
            let destination = std::path::absolute(home)?;
            if let Some(parent) = destination.parent() {
                cmd.arg("--dir").arg(parent);
            }
            cmd.arg("--bind").arg(source).arg(destination);
        }
        // ~/.local/bin のランチャーは自身の位置を基準に import する場合がある。
        // ただし途中に symlink のディレクトリを挟むと (例: Codex の
        // `~/.codex/packages/standalone/current/bin/codex`)、sandbox 内では
        // 実体の親しか bind されないため解決できない。その場合は実体を直接実行する。
        let single_hop = match std::fs::read_link(&original) {
            Err(_) => true,
            Ok(target) => {
                let target = if target.is_absolute() {
                    target
                } else {
                    original
                        .parent()
                        .map(|parent| parent.join(&target))
                        .unwrap_or(target)
                };
                std::path::absolute(&target).is_ok_and(|target| target == canonical)
            }
        };
        let keep_original = single_hop
            && original.components().any(|c| c.as_os_str() == ".local")
            && original.parent().is_some_and(|p| p.ends_with(".local/bin"));
        cmd.arg("--")
            .arg(if keep_original { &original } else { &canonical })
            .args(args);
        Ok(cmd)
    }
}

#[cfg(target_os = "linux")]
fn safe_executable_parent(path: &Path) -> bool {
    let Ok(path) = path.canonicalize() else {
        return false;
    };
    if !safe_directory_boundary(&path)
        || (!safe_tool_directory(&path) && !safe_credential_bin(&path))
    {
        return false;
    }
    if let Some(home) = std::env::var_os("HOME").and_then(|h| PathBuf::from(h).canonicalize().ok())
        && path.starts_with(&home)
    {
        return [
            ".local/bin",
            ".local/lib",
            ".local/share/kotoyose/tools",
            ".npm-global",
            ".nvm",
            ".cargo/bin",
        ]
        .iter()
        .any(|subdir| path.starts_with(home.join(subdir)))
            || path.file_name().is_some_and(|name| name == "bin");
    }
    true
}

#[cfg(any(target_os = "linux", test))]
fn valid_mount_target(path: &Path) -> bool {
    path.is_absolute()
        && path.starts_with("/run/kotoyose")
        && path != Path::new("/run/kotoyose")
        && !path
            .as_os_str()
            .to_string_lossy()
            .split('/')
            .any(|c| c == "." || c == "..")
}

fn credential_directories() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    let home = PathBuf::from(home);
    let home = home.canonicalize().unwrap_or(home);
    CREDENTIAL_DIRECTORIES
        .iter()
        .chain(
            [
                ".config",
                ".claude",
                ".codex",
                ".gemini",
                ".local/share/kotoyose/child",
            ]
            .iter(),
        )
        .map(|name| home.join(name))
        .collect()
}

fn safe_tool_directory(path: &Path) -> bool {
    let Ok(path) = path.canonicalize() else {
        return false;
    };
    safe_directory_boundary(&path)
        && !credential_directories()
            .iter()
            .any(|root| within_directory(&path, root))
}

#[cfg(target_os = "linux")]
fn safe_credential_bin(path: &Path) -> bool {
    let roots = credential_directories();
    if path.file_name().is_none_or(|name| name != "bin")
        || !roots.iter().any(|root| within_directory(path, root))
        || roots.iter().any(|root| {
            root.starts_with(path) || root.canonicalize().is_ok_and(|root| root.starts_with(path))
        })
    {
        return false;
    }
    let Ok(mut entries) = std::fs::read_dir(path) else {
        return false;
    };
    entries.all(|entry| {
        let Ok(entry) = entry else {
            return false;
        };
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        entry.file_type().is_ok_and(|kind| kind.is_file())
            && executable(&entry.path())
            && !["auth", "token", "credentials"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
            && ![".json", ".toml", ".key", ".pem"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
            && !name.contains("secret")
    })
}

fn safe_directory_boundary(path: &Path) -> bool {
    let Ok(path) = path.canonicalize() else {
        return false;
    };
    if path == Path::new("/")
        || path.join("master.key").exists()
        || path.join("child/host.secret").exists()
    {
        return false;
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        let home = home.canonicalize().unwrap_or(home);
        for forbidden in [
            home.clone(),
            home.join(".local"),
            home.join(".local/share/kotoyose"),
        ] {
            if forbidden.starts_with(&path)
                || forbidden.canonicalize().is_ok_and(|p| p.starts_with(&path))
            {
                return false;
            }
        }
    }
    true
}

/// cwd や認証ディレクトリのように書き込みを許し得る場所。tools は読み取り専用の公開に限る。
fn safe_writable_directory(path: &Path) -> bool {
    safe_tool_directory(path)
        && path.canonicalize().is_ok_and(|path| {
            std::env::var_os("HOME").is_none_or(|home| {
                let home = PathBuf::from(home);
                let home = home.canonicalize().unwrap_or(home);
                !within_directory(&path, &home.join(".local/share/kotoyose/tools"))
            })
        })
}

/// 解決済みの path が root 自身かその配下かを、root の字句パスと実パスの両方で判定する。
fn within_directory(path: &Path, root: &Path) -> bool {
    path.starts_with(root) || root.canonicalize().is_ok_and(|root| path.starts_with(root))
}

#[cfg(target_os = "linux")]
fn existing_directory(path: &str) -> Result<PathBuf, RuntimeError> {
    let path = Path::new(path).canonicalize()?;
    if !path.is_dir() {
        return Err(RuntimeError::IsolationError("expected a directory".into()));
    }
    Ok(path)
}

pub(crate) fn find_executable(binary: &str) -> Option<PathBuf> {
    let path = Path::new(binary);
    if path.is_absolute() || path.components().count() > 1 {
        return executable(path)
            .then(|| std::path::absolute(path).ok())
            .flatten();
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(binary))
            .find(|path| executable(path))
            .and_then(|path| std::path::absolute(path).ok())
    })
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

pub(crate) fn auth_directory(auth: &kotoyose_domain::AuthConfig) -> Option<&str> {
    match auth {
        kotoyose_domain::AuthConfig::Subscription { config_dir, home } => {
            config_dir.as_deref().or(home.as_deref())
        }
        _ => None,
    }
}
/// 所有する子プロセスとプロセスグループを回収する。
pub async fn teardown(child: &mut Child) {
    kill_tree(child.id());
    let _ = child.kill().await;
    let _ = child.wait().await;
}
/// process_group(0) で起動した所有プロセス群を停止する。Windows は taskkill /T の best effort。
/// Windows には Job Object による終了後の子孫回収保証はない。
pub fn kill_tree(pid: Option<u32>) {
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
            use std::os::windows::process::CommandExt;
            // GUI の Child から console プログラムを起動すると、窓を付けない限りコンソールが一瞬開く。
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .creation_flags(0x08000000)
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

#[cfg(all(test, windows))]
mod windows_tests {
    #[tokio::test]
    async fn batch_shims_run_without_interpreting_arguments() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("with space");
        std::fs::create_dir(&dir).unwrap();
        for extension in ["cmd", "BAT"] {
            let shim = dir.join(format!("codex shim.{extension}"));
            std::fs::write(&shim, "@echo off\r\necho first=[%1]\r\n").unwrap();
            for argument in ["app-server", "x&echo INJECTED", "a\"&echo INJECTED&\""] {
                let output = super::command(shim.to_str().unwrap(), &[argument.into()], None)
                    .output()
                    .await
                    .unwrap();
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(output.status.success(), "{argument}: {stdout}");
                assert!(stdout.starts_with("first=["), "{argument}: {stdout}");
                assert_eq!(stdout.lines().count(), 1, "{argument}: {stdout}");
            }
            let refused = super::command(shim.to_str().unwrap(), &["a\nb".into()], None)
                .output()
                .await;
            assert!(refused.is_err());
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn standalone_codex_bin_is_the_only_credential_subdirectory_exposed() {
        use std::os::unix::fs::PermissionsExt;
        const MARKER: &str = "KOTOYOSE_TEST_CODEX_BIN_HOME";
        if std::env::var_os(MARKER).is_none() {
            let home = tempfile::tempdir().unwrap();
            let tools = home.path().join("bin");
            std::fs::create_dir(&tools).unwrap();
            let bwrap = tools.join("bwrap");
            std::fs::write(&bwrap, "fake bwrap").unwrap();
            std::fs::set_permissions(&bwrap, std::fs::Permissions::from_mode(0o700)).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "isolation::tests::standalone_codex_bin_is_the_only_credential_subdirectory_exposed"])
                .env("HOME", home.path())
                .env("PATH", tools)
                .env(MARKER, "1")
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let credentials = home.join(".codex");
        let bin = credentials.join("packages/standalone/releases/x/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(credentials.join("auth.json"), "secret").unwrap();
        for name in ["codex", "codex-code-mode-host", "codex-exec-server"] {
            let file = bin.join(name);
            std::fs::write(&file, "binary").unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let build = || {
            isolated_command(
                bin.join("codex").to_str().unwrap(),
                &[],
                None,
                kotoyose_domain::Surface::Read,
                None,
            )
        };
        assert!(safe_executable_parent(&bin));
        assert!(!safe_tool_directory(&bin));
        assert!(!safe_writable_directory(&bin));
        let command = build().unwrap();
        let args: Vec<_> = command.as_std().get_args().collect();
        assert!(args.windows(3).any(|args| args
            == [
                std::ffi::OsStr::new("--ro-bind"),
                bin.as_os_str(),
                bin.as_os_str()
            ]));
        for root in bin
            .ancestors()
            .skip(1)
            .take_while(|root| root.starts_with(&home))
        {
            assert!(!safe_executable_parent(root));
            assert!(
                !args
                    .windows(3)
                    .any(|args| args[0] == "--ro-bind" && args[1] == root)
            );
        }
        for name in [
            "auth.json",
            "AUTH",
            "token-cache",
            "credentials",
            "client-secret",
            "config.toml",
            "private.key",
            "cert.pem",
            "data.json",
            "not-executable",
        ] {
            let file = bin.join(name);
            std::fs::write(&file, "unsafe").unwrap();
            if name != "not-executable" {
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            assert!(!safe_executable_parent(&bin), "{name}");
            assert!(build().is_err(), "{name}");
            std::fs::remove_file(file).unwrap();
        }
        let link = bin.join("linked");
        std::os::unix::fs::symlink(bin.join("codex"), &link).unwrap();
        assert!(build().is_err());
        std::fs::remove_file(link).unwrap();
        std::fs::create_dir(bin.join("subdir")).unwrap();
        assert!(build().is_err());
        assert!(!safe_executable_parent(&credentials));
    }

    #[test]
    fn credential_directories_and_their_symlinks_are_unsafe() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = dir.path().join("credentials");
        std::fs::create_dir(&credentials).unwrap();
        std::fs::create_dir(credentials.join("child")).unwrap();
        std::fs::write(credentials.join("child/host.secret"), "secret").unwrap();
        assert!(!safe_tool_directory(&credentials));
        std::fs::remove_file(credentials.join("child/host.secret")).unwrap();
        std::fs::write(credentials.join("master.key"), "secret").unwrap();
        let link = dir.path().join("bin");
        std::os::unix::fs::symlink(&credentials, &link).unwrap();
        assert!(!safe_tool_directory(&credentials));
        assert!(!safe_executable_parent(&credentials));
        assert!(!safe_executable_parent(&link));
        assert!(validate_cwd(&link, &[dir.path().to_path_buf()]).is_err());
        assert!(validate_cwd(&link, std::slice::from_ref(&credentials)).is_err());
        let allowed = tempfile::tempdir().unwrap();
        let escape = allowed.path().join("escape");
        std::os::unix::fs::symlink(dir.path(), &escape).unwrap();
        assert!(validate_cwd(&escape, &[allowed.path().to_path_buf()]).is_err());
        if let Some(home) = std::env::var_os("HOME") {
            for ancestor in Path::new(&home).ancestors() {
                assert!(!safe_tool_directory(ancestor));
            }
        }
        assert!(!safe_tool_directory(Path::new("/")));
        if let Some(home) = std::env::var_os("HOME") {
            assert!(!safe_tool_directory(Path::new(&home)));
        }
    }

    #[test]
    fn mount_targets_reject_dot_and_parent_components() {
        for path in [
            "relative",
            "/run/kotoyose/skills/../../etc",
            "/run/kotoyose/./skills",
            "/run/kotoyose",
            "/run/kotoyose-else/skill",
        ] {
            assert!(!valid_mount_target(Path::new(path)), "{path}");
        }
        assert!(valid_mount_target(Path::new("/run/kotoyose/skills/demo")));
    }

    /// HOME を差し替えるため、同じテストを別プロセスで再実行する。
    #[test]
    fn child_state_is_forbidden_and_tools_are_never_writable() {
        const MARKER: &str = "KOTOYOSE_TEST_ISOLATED_HOME";
        if std::env::var_os(MARKER).is_none() {
            let home = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "isolation::tests::child_state_is_forbidden_and_tools_are_never_writable",
                ])
                .env("HOME", home.path())
                .env(MARKER, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{stdout}");
            assert!(stdout.contains("1 passed"), "{stdout}");
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let data = home.join(".local/share/kotoyose");
        for name in ["child/nested", "tools/grok", "child-updates", "work"] {
            std::fs::create_dir_all(data.join(name)).unwrap();
        }
        for name in [
            ".ssh", ".config", ".aws", ".azure", ".gnupg", ".kube", ".docker", ".claude", ".codex",
            ".gemini",
        ] {
            let path = home.join(name).join("nested");
            std::fs::create_dir_all(&path).unwrap();
            assert!(!safe_tool_directory(&path));
        }
        let roots = std::slice::from_ref(&home);
        let link = home.join("link");
        std::os::unix::fs::symlink(data.join("child"), &link).unwrap();
        for path in [data.join("child"), data.join("child/nested"), link] {
            assert!(!safe_tool_directory(&path), "{path:?}");
            assert!(!safe_executable_parent(&path), "{path:?}");
            assert!(validate_cwd(&path, roots).is_err(), "{path:?}");
        }
        for path in [data.join("tools"), data.join("tools/grok")] {
            assert!(safe_executable_parent(&path), "{path:?}");
            assert!(!safe_writable_directory(&path), "{path:?}");
            assert!(validate_cwd(&path, roots).is_err(), "{path:?}");
        }
        for path in [data.join("child-updates"), data.join("work")] {
            assert!(validate_cwd(&path, roots).is_ok(), "{path:?}");
        }
        for path in data.ancestors().take(4) {
            assert!(!safe_tool_directory(path), "{path:?}");
        }
    }
}
