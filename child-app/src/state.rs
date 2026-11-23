use std::{
    env, fs,
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[cfg(windows)]
#[path = "state_windows.rs"]
mod windows;

pub fn home() -> Result<PathBuf> {
    let nonempty = |key| env::var(key).ok().filter(|value| !value.trim().is_empty());
    let profile = nonempty(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|value| PathBuf::from(value.trim()))
        .or_else(std::env::home_dir)
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| anyhow!("user home is unavailable"));
    let path = if let Some(path) = nonempty("KOTOYOSE_CHILD_HOME") {
        let path = path.trim();
        if path == "~" {
            profile?
        } else if let Some(rest) = path.strip_prefix("~/").or_else(|| {
            if cfg!(windows) {
                path.strip_prefix("~\\")
            } else {
                None
            }
        }) {
            profile?.join(rest)
        } else {
            PathBuf::from(path)
        }
    } else if cfg!(windows) {
        match nonempty("LOCALAPPDATA") {
            Some(path) => PathBuf::from(path.trim()),
            None => profile?.join("AppData").join("Local"),
        }
        .join("kotoyose-child")
    } else {
        profile?.join(".local").join("share").join("kotoyose-child")
    };
    Ok(std::path::absolute(path)?)
}

pub fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(0o700).create(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
    }
    #[cfg(windows)]
    builder.create(path)
}

pub fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    write_atomic(path, contents, |_| Ok(()))
}

pub fn write_secret(path: &Path, contents: &[u8]) -> Result<()> {
    write_atomic(path, contents, |temp| {
        if let Err(error) = protect_secret(temp) {
            tracing::warn!("child secret file ACL update failed: {}", error.kind());
        }
        Ok(())
    })
}

pub fn protect_secret(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return windows::restrict_to_user(path);
    #[cfg(unix)]
    {
        let _ = path;
        Ok(())
    }
}

fn write_atomic(
    path: &Path,
    contents: &[u8],
    protect: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<()> {
    replace_checked(path, contents, protect, || Ok(()))?;
    #[cfg(unix)]
    File::open(path.parent().expect("state file has directory"))?.sync_all()?;
    Ok(())
}

pub fn replace_checked(
    path: &Path,
    contents: &[u8],
    protect: impl FnOnce(&Path) -> io::Result<()>,
    check: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let parent = path.parent().expect("state file has directory");
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    protect(tmp.path())?;
    tmp.write_all(contents)?;
    tmp.as_file().sync_all()?;
    check()?;
    tmp.persist(path)?;
    Ok(())
}

pub fn revision(path: &Path) -> (String, io::Result<Option<Vec<u8>>>) {
    match fs::read(path) {
        Ok(raw) => (crate::link::fingerprint(&raw), Ok(Some(raw))),
        Err(error) => {
            let metadata = fs::symlink_metadata(path);
            if error.kind() == io::ErrorKind::NotFound
                && metadata
                    .as_ref()
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            {
                return ("missing".into(), Ok(None));
            }
            // There are no bytes to hash. Compare any available metadata before repairing.
            let marker = metadata.ok().map(|meta| (meta.len(), meta.modified().ok()));
            (
                format!("unreadable:{:?}:{marker:?}", error.kind()),
                Err(error),
            )
        }
    }
}

#[derive(Debug)]
pub struct Conflict;

impl std::fmt::Display for Conflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("編集中に設定ファイルが変更されました。読み込み直してください。")
    }
}

impl std::error::Error for Conflict {}

pub fn check_revision(path: &Path, expected: &str) -> Result<()> {
    ensure!(revision(path).0 == expected, Conflict);
    Ok(())
}

pub fn lock(home: &Path) -> Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(home.join("instance.lock"))?;
    if try_lock(&file)? {
        Ok(Some(file))
    } else {
        Ok(None)
    }
}

#[cfg(unix)]
fn try_lock(file: &File) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    // The open file description owns the lock until the descriptor closes.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::WouldBlock {
        Ok(false)
    } else {
        Err(error)
    }
}

#[cfg(windows)]
fn try_lock(file: &File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::ERROR_LOCK_VIOLATION,
        Storage::FileSystem::{LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx},
        System::IO::OVERLAPPED,
    };
    // The default offset is zero, matching msvcrt.locking in the Python CLI.
    let mut offset: OVERLAPPED = unsafe { std::mem::zeroed() };
    if unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut offset,
        )
    } != 0
    {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
        Ok(false)
    } else {
        Err(error)
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Host {
    pub address: String,
    pub fingerprint: String,
    pub name: String,
    pub host_cert_pem: String,
}

impl Host {
    pub fn load(home: &Path) -> Result<Self> {
        read_json(&home.join("host.json")).context("child is not enrolled or host.json is invalid")
    }
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read(path)?;
    Ok(serde_json::from_slice(&text)?)
}

#[derive(Deserialize, Serialize)]
pub struct Settings {
    #[serde(default = "default_idle")]
    pub runner_idle_seconds: u32,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_idle() -> u32 {
    600
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            runner_idle_seconds: default_idle(),
            extra: Map::new(),
        }
    }
}

impl Settings {
    fn system_codex(&self) -> bool {
        self.extra.get("codex_cli").and_then(Value::as_str) == Some("system")
    }

    pub fn save(&self, home: &Path, expected: &str) -> Result<String> {
        let path = home.join("app.json");
        let contents = serde_json::to_vec_pretty(self)?;
        replace_checked(
            &path,
            &contents,
            |_| Ok(()),
            || check_revision(&path, expected),
        )?;
        #[cfg(unix)]
        File::open(home)?.sync_all()?;
        Ok(crate::link::fingerprint(&contents))
    }
}

pub fn settings(home: &Path) -> Result<Settings> {
    let path = home.join("app.json");
    let raw = match fs::read(path) {
        Ok(raw) => Ok(Some(raw)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    };
    parse_settings(raw)
}

fn parse_settings(raw: io::Result<Option<Vec<u8>>>) -> Result<Settings> {
    match raw.context("cannot read app.json")? {
        Some(raw) => serde_json::from_slice(&raw).context("invalid app.json"),
        None => Ok(Settings::default()),
    }
}

pub fn settings_revision(home: &Path) -> (String, Result<Settings>) {
    let (revision, raw) = revision(&home.join("app.json"));
    (revision, parse_settings(raw))
}

pub fn idle(home: &Path) -> Result<Duration> {
    Ok(Duration::from_secs(
        settings(home)?.runner_idle_seconds.into(),
    ))
}

pub const EMPTY_POLICY: &str = r#"{"adapters":[],"logins":[],"mcp":{},"workspace_roots":[]}"#;

pub fn ensure_policy(home: &Path) -> Result<()> {
    let path = home.join("policy.json");
    if !path.try_exists()? {
        write_private(&path, format!("{EMPTY_POLICY}\n").as_bytes())?;
    }
    Ok(())
}

pub fn parse_policy_text(text: &str) -> serde_json::Result<Value> {
    let literal = || {
        let mut output = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\\' && chars.peek() != Some(&'"') {
                output.push('\\');
            }
            output.push(ch);
        }
        serde_json::from_str(&output)
    };
    fn controls(value: &Value) -> bool {
        let invalid = |s: &str| s.chars().any(|c| c < ' ');
        match value {
            Value::String(s) => invalid(s),
            Value::Array(values) => values.iter().any(controls),
            Value::Object(values) => values.iter().any(|(key, v)| invalid(key) || controls(v)),
            _ => false,
        }
    }
    match serde_json::from_str(text) {
        Ok(value) if controls(&value) => literal().or(Ok(value)),
        Ok(value) => Ok(value),
        Err(_) => literal(),
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
/// `policy.json` で child の所有者が指定する Codex sandbox の上限。
pub enum CodexSandbox {
    ReadOnly,
    #[default]
    WorkspaceWrite,
    DangerFullAccess,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub workspace_roots: Vec<PathBuf>,
    pub adapters: Vec<String>,
    pub mcp: Map<String, Value>,
    #[serde(default)]
    pub logins: Vec<String>,
    #[serde(default)]
    pub codex_sandbox_max: CodexSandbox,
}

pub fn catalog(home: &Path, python: Option<&Path>) -> Result<(Vec<String>, Vec<Value>)> {
    let source = fs::read_to_string(home.join("policy.json")).context("cannot read policy.json")?;
    let policy = Policy::parse(&source)?;
    policy.validate()?;
    let mcp = policy
        .mcp
        .iter()
        .map(|(name, spec)| {
            let mut item = json!({"name":name});
            if let Some(description) = spec["description"].as_str() {
                item["description"] = json!(description);
            }
            item
        })
        .collect();
    let sites = python.map_or_else(Vec::new, site_packages);
    let system_codex = settings(home)?.system_codex();
    Ok((
        policy
            .adapters
            .into_iter()
            .filter(|name| installed(name, &sites, system_codex))
            .collect(),
        mcp,
    ))
}

impl Policy {
    pub fn parse(source: &str) -> Result<Self> {
        serde_json::from_value(parse_policy_text(source).context("invalid policy.json")?)
            .context("invalid policy.json fields")
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.workspace_roots.iter().all(|p| p.is_absolute()),
            "policy workspace roots must be absolute"
        );
        ensure!(
            self.adapters.iter().all(|s| !s.is_empty()),
            "policy adapters must be names"
        );
        let mut logins = std::collections::HashSet::new();
        ensure!(
            self.logins.iter().all(|s| {
                (1..=64).contains(&s.chars().count())
                    && !s.contains(|c: char| c.is_whitespace() || c == '\0')
                    && logins.insert(s.to_lowercase())
            }),
            "invalid policy login names"
        );
        for (name, spec) in &self.mcp {
            ensure!(
                (1..=64).contains(&name.len())
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte)),
                "MCP の名前には半角英数字、_、.、- を使い、1〜64 文字で入力してください。"
            );
            ensure!(
                spec["command"].as_str().is_some_and(|s| !s.is_empty())
                    && spec["args"]
                        .as_array()
                        .is_some_and(|args| args.iter().all(Value::is_string))
                    && (spec["description"].is_null() || spec["description"].is_string())
                    && (spec["env"].is_null()
                        || spec["env"]
                            .as_object()
                            .is_some_and(|env| env.values().all(Value::is_string))),
                "invalid policy MCP entry"
            );
        }
        Ok(())
    }
}

pub fn available_adapters(home: &Path, python: Option<&Path>) -> Vec<&'static str> {
    let sites = python.map_or_else(Vec::new, site_packages);
    let system_codex = settings(home).is_ok_and(|settings| settings.system_codex());
    [
        "claude.agent-sdk",
        "codex.app-server",
        "cursor.sdk",
        "antigravity.sdk",
        "cli.acp",
        "cli.print",
    ]
    .into_iter()
    .filter(|name| installed(name, &sites, system_codex))
    .collect()
}

fn site_packages(python: &Path) -> Vec<PathBuf> {
    let Some(bin) = python.parent() else {
        return Vec::new();
    };
    let root = if bin
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("Scripts") || name == "bin")
    {
        bin.parent().unwrap_or(bin)
    } else {
        bin
    };
    if cfg!(windows) {
        return vec![root.join("Lib").join("site-packages")];
    }
    ["lib", "lib64"]
        .into_iter()
        .flat_map(|lib| fs::read_dir(root.join(lib)).into_iter().flatten().flatten())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("python"))
        .flat_map(|entry| ["site-packages", "dist-packages"].map(|name| entry.path().join(name)))
        .collect()
}

fn installed(name: &str, sites: &[PathBuf], system_codex: bool) -> bool {
    if name == "codex.app-server" {
        return sites
            .iter()
            .any(|site| has_distribution(site, "openai_codex"))
            && ((!system_codex && sites.iter().any(|site| bundled_codex(site)))
                || system_codex_installed());
    }
    let (distribution, binary) = match name {
        "claude.agent-sdk" => ("claude_agent_sdk", None),
        "cursor.sdk" if cfg!(unix) => ("cursor_sdk", Some("cursor-agent")),
        "antigravity.sdk" if cfg!(unix) => ("google_antigravity", Some("agy")),
        "cli.acp" if cfg!(unix) => ("", Some("agy")),
        "cli.print" if cfg!(unix) => ("kotoyose", None),
        _ => return false,
    };
    binary.is_some_and(|name| path_executable(name).is_some())
        || (!distribution.is_empty()
            && sites.iter().any(|site| {
                has_distribution(site, distribution)
                    && (!cfg!(windows)
                        || site
                            .join("claude_agent_sdk")
                            .join("_bundled")
                            .join("claude.exe")
                            .is_file())
            }))
}

fn has_distribution(site: &Path, distribution: &str) -> bool {
    fs::read_dir(site)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            (file.ends_with(".dist-info") || file.ends_with(".egg-info"))
                && (file
                    .strip_prefix(distribution)
                    .is_some_and(|s| s.starts_with('-'))
                    || file == format!("{distribution}.egg-info"))
        })
}

fn bundled_codex(site: &Path) -> bool {
    let package = site.join("codex_cli_bin");
    let exe = if cfg!(windows) { "codex.exe" } else { "codex" };
    package.join("codex-package.json").is_file() && executable(&package.join("bin").join(exe))
}

#[cfg(unix)]
fn system_codex_installed() -> bool {
    path_executable("codex").is_some()
}

#[cfg(windows)]
fn system_codex_installed() -> bool {
    path_executable("codex.exe").is_some()
        || ["codex.cmd", "codex.bat"]
            .into_iter()
            .any(|name| path_executable(name).is_some_and(|shim| codex_shim_installed(&shim)))
}

// Runner の child_windows.resolve_windows_shim と同じ npm の起動先を確認する。
#[cfg(windows)]
fn codex_shim_installed(shim: &Path) -> bool {
    let Ok(text) = fs::read(shim) else {
        return false;
    };
    let Some(parent) = shim.parent() else {
        return false;
    };
    let dir = format!("{}\\", parent.display());
    let mut exe = None;
    for part in String::from_utf8_lossy(&text).split('"').skip(1).step_by(2) {
        let mut target = part.to_owned();
        for marker in ["%~dp0", "%dp0%"] {
            for (index, _) in target.to_ascii_lowercase().rmatch_indices(marker) {
                target.replace_range(index..index + marker.len(), &dir);
            }
        }
        if target.contains(['%', '=']) {
            continue;
        }
        let ext = Path::new(&target)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("");
        match ext.to_ascii_lowercase().as_str() {
            "js" | "mjs" | "cjs" => {
                return Path::new(&target).is_file()
                    && (executable(&parent.join("node.exe"))
                        || path_executable("node.exe").is_some());
            }
            "exe" if exe.is_none() => exe = Some(target),
            _ => (),
        }
    }
    exe.is_some_and(|name| executable(Path::new(&name)) || path_executable(&name).is_some())
}

pub fn path_executable(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| path.join(name))
        .find(|path| executable(path))
        .and_then(|path| std::path::absolute(path).ok())
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    metadata.is_file()
}

/// installer の配置 (`<版>\\bin\\<exe>` と `<版>\\python\\`) の同梱ランタイム。
pub fn bundled_python(exe: &Path) -> Option<PathBuf> {
    let path = exe.parent()?.parent()?.join(if cfg!(windows) {
        "python/python.exe"
    } else {
        "python/bin/python3"
    });
    executable(&path).then_some(path)
}

pub fn python() -> Result<PathBuf> {
    if let Some(path) = bundled_python(&env::current_exe()?) {
        ensure!(
            path.with_file_name("kotoyose-ready").is_file(),
            "runtime parts are missing; run kotoyose-child-app repair"
        );
        return Ok(path);
    }
    if let Some(path) = env::var_os("KOTOYOSE_CHILD_PYTHON") {
        let path = PathBuf::from(path);
        ensure!(
            path.is_absolute() && executable(&path),
            "KOTOYOSE_CHILD_PYTHON must name an absolute Python executable"
        );
        return Ok(path);
    }
    let (bin, executable_name) = if cfg!(windows) {
        ("Scripts", "python.exe")
    } else {
        ("bin", "python3")
    };
    if let Some(path) = env::var_os("VIRTUAL_ENV") {
        let path = PathBuf::from(path).join(bin).join(executable_name);
        if executable(&path) {
            return Ok(std::path::absolute(path)?);
        }
    }
    // `uv tool install <kotoyose の wheel>` で入れた Kotoyose。環境変数なしで (自動起動でも) 見つける。
    for dir in uv_tool_dirs() {
        let path = dir.join("kotoyose").join(bin).join(executable_name);
        if executable(&path) {
            return Ok(path);
        }
    }
    path_executable(executable_name).ok_or_else(|| anyhow!("runner Python is unavailable"))
}

/// uv の tool の置き場所の候補 (`uv tool dir` と同じ規則)。`UV_TOOL_DIR` があればそれだけ。
fn uv_tool_dirs() -> Vec<PathBuf> {
    if let Some(dir) = env::var_os("UV_TOOL_DIR").filter(|value| !value.is_empty()) {
        return vec![PathBuf::from(dir)];
    }
    let mut dirs = Vec::new();
    if cfg!(windows) {
        if let Some(appdata) = env::var_os("APPDATA").filter(|value| !value.is_empty()) {
            // 版によって `%APPDATA%\uv\tools` と `%APPDATA%\uv\data\tools` がある。両方を見る。
            let uv = PathBuf::from(appdata).join("uv");
            dirs.push(uv.join("tools"));
            dirs.push(uv.join("data").join("tools"));
        }
    } else {
        if let Some(data) = env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(data).join("uv").join("tools"));
        }
        if let Some(home) = env::var_os("HOME").filter(|value| !value.is_empty()) {
            dirs.push(
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("uv")
                    .join("tools"),
            );
        }
    }
    dirs.into_iter().filter(|dir| dir.is_absolute()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_python_is_resolved_relative_to_the_app() {
        let dir = tempfile::tempdir().unwrap();
        // installer の配置: <版>/bin/<exe> と <版>/python/。
        let exe = dir.path().join("bin").join("kotoyose-child-app");
        let python = if cfg!(windows) {
            dir.path().join("python").join("python.exe")
        } else {
            dir.path().join("python").join("bin").join("python3")
        };
        assert_eq!(bundled_python(&exe), None);
        fs::create_dir_all(python.parent().unwrap()).unwrap();
        fs::write(&python, []).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(bundled_python(&exe), None);
            fs::set_permissions(&python, fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert_eq!(bundled_python(&exe), Some(python));
    }

    #[test]
    fn idle_defaults_to_ten_minutes_and_accepts_zero() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(idle(home.path()).unwrap(), Duration::from_secs(600));
        let app = home.path().join("app.json");
        fs::write(&app, "{}").unwrap();
        assert_eq!(idle(home.path()).unwrap(), Duration::from_secs(600));
        Settings {
            runner_idle_seconds: 0,
            ..Settings::default()
        }
        .save(home.path(), &revision(&app).0)
        .unwrap();
        assert_eq!(settings(home.path()).unwrap().runner_idle_seconds, 0);
        assert!(idle(home.path()).unwrap().is_zero());
        Settings {
            runner_idle_seconds: 617,
            ..Settings::default()
        }
        .save(home.path(), &revision(&app).0)
        .unwrap();
        assert_eq!(idle(home.path()).unwrap(), Duration::from_secs(617));
        fs::write(&app, r#"{"runner_idle_seconds":-1}"#).unwrap();
        assert!(idle(home.path()).is_err());
    }

    #[test]
    fn policy_matches_python_fixtures() {
        let fixtures: Vec<(String, Option<String>)> = serde_json::from_str(include_str!(
            "../../tests/fixtures/child_frames/policy.json"
        ))
        .unwrap();
        for (raw, expected) in fixtures {
            match expected {
                Some(path) => assert_eq!(
                    parse_policy_text(&raw).unwrap()["workspace_roots"],
                    json!([path])
                ),
                None => assert!(parse_policy_text(&raw).is_err()),
            }
        }
    }
}
