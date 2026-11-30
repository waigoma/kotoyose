use super::{artifact_root, cli_binary, declarations, probe_env};
use crate::state::{self, InstallSource, ProviderInstallConfig, Settings};
use anyhow::{Context, Result, bail, ensure};
use kotoyose_protocol::{InstallerShell, OfficialInstaller, ProviderDeclaration};
use std::{
    collections::VecDeque,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::{Duration, SystemTime},
};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

const PROCESS_TIMEOUT: Duration = Duration::from_secs(180);
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const CAPTURE_LIMIT: usize = 64 * 1024;
const OUTPUT_TAIL: usize = 8 * 1024;

pub(crate) fn expand_declared_path(
    template: &str,
    env: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    if template.contains(char::is_control) {
        return None;
    }
    let (prefix, suffix) = template.split_once('/')?;
    let var = match prefix {
        "$HOME" => "HOME",
        "%USERPROFILE%" => "USERPROFILE",
        "%LOCALAPPDATA%" => "LOCALAPPDATA",
        "%APPDATA%" => "APPDATA",
        _ => return None,
    };
    let root = env(var)?;
    if root.is_empty() || root.to_string_lossy().contains(char::is_control) {
        return None;
    }
    let mut path = PathBuf::from(root);
    if path
        .components()
        .any(|part| part == std::path::Component::ParentDir)
    {
        return None;
    }
    for part in suffix.split('/').filter(|part| !part.is_empty()) {
        if part == ".." || part.contains(['\\', ':']) {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

#[cfg(any(windows, test))]
pub(super) fn cursor_windows_command(path: &Path) -> Vec<String> {
    let shim = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            ["agent.cmd", "cursor-agent.cmd"]
                .iter()
                .any(|shim| name.eq_ignore_ascii_case(shim))
        });
    if shim
        && let Some(parent) = path.parent()
        && let Ok(versions) = parent.join("versions").read_dir()
        && let Some((_, node, index)) = versions
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let node = entry.path().join("node.exe");
                let index = entry.path().join("index.js");
                (entry.file_type().ok()?.is_dir() && node.is_file() && index.is_file())
                    .then(|| (entry.file_name(), node, index))
            })
            .max_by(|a, b| a.0.cmp(&b.0))
    {
        return vec![path_string(&node), path_string(&index)];
    }
    vec![path_string(path)]
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub(crate) struct ResolvedCommand {
    pub argv: Vec<String>,
    pub display_path: String,
    pub active_source: InstallSource,
}

impl ResolvedCommand {
    pub(super) fn from_path(path: &Path, active_source: InstallSource) -> Self {
        let display_path = path_string(path);
        #[cfg(windows)]
        let argv = cursor_windows_command(path);
        #[cfg(not(windows))]
        let argv = vec![display_path.clone()];
        Self {
            argv,
            display_path,
            active_source,
        }
    }
}

pub(super) fn install_config<'a>(
    settings: &'a Settings,
    id: &str,
    profile: &str,
) -> Option<&'a ProviderInstallConfig> {
    settings
        .provider_installs
        .get(id)
        .or_else(|| settings.provider_installs.get(profile))
}

pub(super) fn custom_binary(path: Option<&str>) -> Result<&Path> {
    let path = path
        .filter(|p| !p.trim().is_empty() && !p.contains(char::is_control))
        .map(Path::new)
        .context("custom path is required and must contain no control characters")?;
    ensure!(
        path.is_absolute() && path.is_file(),
        "custom path must be an absolute path to an existing file"
    );
    Ok(path)
}

pub(super) fn platform_installer(row: &ProviderDeclaration) -> Option<&OfficialInstaller> {
    declarations::platform(row)?.official_installer.as_ref()
}

fn declared_binary(
    official: &OfficialInstaller,
    env: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    official
        .binary_paths
        .iter()
        .filter_map(|template| expand_declared_path(template, &env))
        .find(|path| path.is_absolute() && path.is_file())
}

fn official_binary(
    official: &OfficialInstaller,
    env: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    declared_binary(official, &env).or_else(|| {
        let name = &official.binary_name;
        if let Some(path) = state::path_executable(name) {
            return Some(path);
        }
        #[cfg(windows)]
        {
            let stem = name
                .strip_suffix(".exe")
                .or_else(|| name.strip_suffix(".cmd"))
                .unwrap_or(name);
            if stem != name
                && let Some(path) = state::path_executable(stem)
            {
                return Some(path);
            }
            super::windows::cli_candidates(stem, env)
                .into_iter()
                .find(|path| path.is_absolute() && path.is_file())
        }
        #[cfg(not(windows))]
        None
    })
}

pub(crate) fn resolve_declaration_command(
    home: &Path,
    row: &ProviderDeclaration,
    settings: &Settings,
) -> Result<ResolvedCommand> {
    resolve_with_env(home, row, settings, |key| std::env::var_os(key))
}

pub(super) fn resolve_with_env(
    home: &Path,
    row: &ProviderDeclaration,
    settings: &Settings,
    env: impl Fn(&str) -> Option<OsString>,
) -> Result<ResolvedCommand> {
    let config = install_config(settings, &row.id, &row.profile_id);
    let pinned = || -> Result<ResolvedCommand> {
        let argv = kotoyose_runtime::installer::managed_command(row, &artifact_root(home))?;
        Ok(ResolvedCommand {
            display_path: argv[0].clone(),
            argv,
            active_source: InstallSource::Pinned,
        })
    };
    let find_official = || {
        let path = platform_installer(row).and_then(|official| official_binary(official, env))?;
        Some(ResolvedCommand::from_path(&path, InstallSource::Official))
    };
    match config.map(|config| config.source) {
        Some(InstallSource::Custom) => {
            let path = custom_binary(config.and_then(|config| config.custom_path.as_deref()))?;
            return Ok(ResolvedCommand::from_path(path, InstallSource::Custom));
        }
        Some(InstallSource::Pinned) => return pinned(),
        Some(InstallSource::Official) => find_official().or_else(|| pinned().ok()),
        None => pinned().ok().or_else(find_official),
    }
    .context("provider CLI not installed")
}

pub(crate) fn resolve_native_cli(home: &Path, provider_id: &str, fallback_binary: &str) -> PathBuf {
    let settings = Settings::load(home).unwrap_or_default();
    let id = format!("{provider_id}-cli");
    let config = install_config(&settings, &id, provider_id);
    let binary = match config.map_or(InstallSource::default(), |config| config.source) {
        InstallSource::Custom => {
            return config
                .and_then(|config| config.custom_path.as_deref())
                .filter(|path| Path::new(path).is_absolute() && !path.contains(char::is_control))
                .map_or_else(PathBuf::new, PathBuf::from);
        }
        InstallSource::Official => declarations::native_declaration(home, provider_id)
            .as_ref()
            .and_then(platform_installer)
            .and_then(|official| declared_binary(official, |key| std::env::var_os(key))),
        InstallSource::Pinned => None,
    };
    binary.unwrap_or_else(|| cli_binary(fallback_binary))
}

pub(super) fn version_args(official: Option<&OfficialInstaller>) -> Vec<String> {
    official.map_or_else(
        || vec!["--version".into()],
        |official| official.version_argv.clone(),
    )
}

#[derive(PartialEq, Eq)]
struct VersionKey {
    path: String,
    command: Vec<String>,
    files: Vec<(SystemTime, u64)>,
}

#[derive(Default)]
struct VersionCache {
    generation: u64,
    entries: VecDeque<(VersionKey, Option<String>)>,
}

static VERSIONS: Mutex<VersionCache> = Mutex::new(VersionCache {
    generation: 0,
    entries: VecDeque::new(),
});

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VersionProbe {
    CachedOnly,
    IfMissing,
    Refresh,
}

pub(super) fn cached_version(
    resolved: &ResolvedCommand,
    version_argv: &[String],
    probe: VersionProbe,
) -> Option<String> {
    let mut command = resolved.argv.clone();
    command.extend_from_slice(version_argv);
    let files = std::iter::once(&resolved.display_path)
        .chain(resolved.argv.iter())
        .filter(|path| Path::new(path).is_absolute())
        .map(|path| {
            let metadata = std::fs::metadata(path).ok()?;
            Some((metadata.modified().ok()?, metadata.len()))
        })
        .collect::<Option<Vec<_>>>()?;
    let key = VersionKey {
        path: resolved.display_path.clone(),
        command,
        files,
    };
    let generation = {
        let mut cache = VERSIONS.lock().expect("version cache");
        if probe == VersionProbe::Refresh {
            cache
                .entries
                .retain(|(cached, _)| cached.path != key.path || cached.command != key.command);
        } else if let Some((_, version)) = cache.entries.iter().find(|(cached, _)| cached == &key) {
            return version.clone();
        } else if probe == VersionProbe::CachedOnly {
            return None;
        }
        cache.generation
    };
    // 同期プレビューは、呼び出し元の Tokio runtime から独立して子プロセスを待つ。
    let version = std::thread::scope(|scope| scope.spawn(|| probe_version(&key.command)).join())
        .ok()
        .flatten();
    let mut cache = VERSIONS.lock().expect("version cache");
    if cache.generation == generation {
        cache
            .entries
            .retain(|(cached, _)| cached.path != key.path || cached.command != key.command);
        cache.entries.push_front((key, version.clone()));
        cache.entries.truncate(128);
    }
    version
}

pub(crate) fn invalidate_version_cache(path: Option<&str>) {
    let mut cache = VERSIONS.lock().expect("version cache");
    cache.generation = cache.generation.wrapping_add(1);
    cache
        .entries
        .retain(|(key, _)| path.is_some_and(|path| key.path != path));
}

fn probe_version(argv: &[String]) -> Option<String> {
    let (binary, args) = argv.split_first()?;
    let mut command = Command::new(binary);
    command.args(args).env_clear().envs(probe_env());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let (status, output) = runtime
        .block_on(capture(command, VERSION_TIMEOUT, Capture::Head))
        .ok()?;
    if !status.success() {
        return None;
    }
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    Some(
        crate::component_output::redact(line, None)
            .chars()
            .take(120)
            .collect(),
    )
}

pub(super) fn validate_installer_url(url: &str) -> Result<()> {
    ensure!(
        url.strip_prefix("https://")
            .is_some_and(|rest| !rest.is_empty())
            && !url.contains(|ch: char| ch.is_whitespace() || ch.is_control())
            && !url.contains([';', '|', '&', '$', '`', '<', '>', '\\', '\'', '"']),
        "unsafe official installer URL"
    );
    Ok(())
}

pub(crate) struct InstallRunOutput {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub output: String,
}

fn installer_env() -> impl Iterator<Item = (OsString, OsString)> {
    std::env::vars_os().filter(|(key, _)| installer_env_key_allowed(key))
}

pub(super) fn installer_env_key_allowed(key: &std::ffi::OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    !["KOTOYOSE_", "HARNESS_", "POSTGRES_", "MEMORY_SERVICE_"]
        .iter()
        .any(|prefix| key.starts_with(prefix))
        && !matches!(
            key.as_str(),
            "ANTHROPIC_API_KEY"
                | "OPENAI_API_KEY"
                | "CLAUDE_CODE_OAUTH_TOKEN"
                | "XAI_API_KEY"
                | "GEMINI_API_KEY"
                | "GOOGLE_API_KEY"
                | "AWS_SECRET_ACCESS_KEY"
                | "AWS_SESSION_TOKEN"
                | "GITHUB_TOKEN"
                | "GH_TOKEN"
        )
}

/// 承認済み宣言のインストーラーを Child のローカル操作から実行する。
pub(crate) async fn run_official_installer(
    official: &OfficialInstaller,
) -> Result<InstallRunOutput> {
    validate_installer_url(&official.url)?;
    let mut command = match official.shell {
        InstallerShell::Powershell if cfg!(windows) => {
            let mut command = Command::new("powershell.exe");
            command.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "ByPass",
                "-Command",
                &format!(
                    "$ErrorActionPreference='Stop'; irm '{}' | iex",
                    official.url
                ),
            ]);
            command
        }
        InstallerShell::Bash if cfg!(unix) => {
            let mut command = Command::new("bash");
            command.args([
                "-c",
                "set -euo pipefail; curl -fsSL --proto =https --tlsv1.2 -- \"$1\" | bash",
                "_",
                &official.url,
            ]);
            command
        }
        _ => bail!("official installer shell is unsupported on this platform"),
    };
    command.env_clear().envs(installer_env());
    run_install_process(command).await
}

async fn run_install_process(command: Command) -> Result<InstallRunOutput> {
    let (status, output) = capture(command, PROCESS_TIMEOUT, Capture::Tail).await?;
    let output = output
        .lines()
        .map(|line| crate::component_output::redact(line, None))
        .collect::<Vec<_>>()
        .join("\n");
    let start = output.ceil_char_boundary(output.len().saturating_sub(OUTPUT_TAIL));
    Ok(InstallRunOutput {
        ok: status.success(),
        exit_code: status.code(),
        output: output[start..].to_owned(),
    })
}

#[derive(Clone, Copy)]
enum Capture {
    Head,
    Tail,
}

async fn capture(
    mut command: Command,
    deadline: Duration,
    mode: Capture,
) -> Result<(std::process::ExitStatus, String)> {
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("could not start provider process")?;
    let mut stdout = child.stdout.take().context("missing stdout pipe")?;
    let mut stderr = child.stderr.take().context("missing stderr pipe")?;
    timeout(deadline, async {
        let mut output = VecDeque::new();
        let (mut out, mut err) = ([0; 4096], [0; 4096]);
        let (mut stdout_open, mut stderr_open) = (true, true);
        while stdout_open || stderr_open {
            let chunk = tokio::select! {
                n = stdout.read(&mut out), if stdout_open => {
                    let n = n?;
                    stdout_open = n != 0;
                    &out[..n]
                }
                n = stderr.read(&mut err), if stderr_open => {
                    let n = n?;
                    stderr_open = n != 0;
                    &err[..n]
                }
            };
            match mode {
                Capture::Head => output.extend(chunk.iter().take(CAPTURE_LIMIT - output.len())),
                Capture::Tail => {
                    output.drain(..(output.len() + chunk.len()).saturating_sub(CAPTURE_LIMIT));
                    output.extend(chunk);
                }
            }
        }
        let status = child.wait().await?;
        Ok((
            status,
            String::from_utf8_lossy(output.make_contiguous()).into_owned(),
        ))
    })
    .await
    .context("provider process timed out")?
}

pub(crate) struct UpdateRunOutput {
    pub ok: bool,
    pub output: String,
    pub previous_version: Option<String>,
    pub version: Option<String>,
    pub resolved_path: Option<String>,
}

pub(super) async fn installed_version(
    home: &Path,
    row: &ProviderDeclaration,
) -> Result<(Option<String>, Option<String>)> {
    let home = home.to_owned();
    let row = row.clone();
    Ok(tokio::task::spawn_blocking(move || {
        let settings = Settings::load(&home).unwrap_or_default();
        let Some(resolved) = resolve_declaration_command(&home, &row, &settings).ok() else {
            return (None, None);
        };
        let version = cached_version(
            &resolved,
            &version_args(platform_installer(&row)),
            VersionProbe::IfMissing,
        );
        (Some(resolved.display_path), version)
    })
    .await?)
}

pub(super) fn is_windows_batch(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

/// Child のローカル操作で更新し、更新前後の CLI バージョンを取得する。
pub(crate) async fn run_local_update(
    home: &Path,
    row: &ProviderDeclaration,
) -> Result<UpdateRunOutput> {
    let official = platform_installer(row).context("no official installer for this platform")?;
    let settings = Settings::load(home).unwrap_or_default();
    let (resolved, previous_version) = {
        let home = home.to_owned();
        let row = row.clone();
        let args = official.version_argv.clone();
        tokio::task::spawn_blocking(move || {
            let resolved = resolve_declaration_command(&home, &row, &settings).ok();
            let version = resolved
                .as_ref()
                .and_then(|resolved| cached_version(resolved, &args, VersionProbe::IfMissing));
            (resolved, version)
        })
        .await?
    };
    let update_command = resolved
        .as_ref()
        .filter(|resolved| resolved.active_source != InstallSource::Pinned)
        .and_then(|resolved| resolved.argv.split_first())
        .filter(|(binary, _)| !cfg!(windows) || !is_windows_batch(Path::new(binary)));
    let result =
        if let (Some(args), Some((binary, prefix))) = (&official.update_argv, update_command) {
            let mut command = Command::new(binary);
            command
                .args(prefix)
                .args(args)
                .env_clear()
                .envs(installer_env());
            run_install_process(command).await
        } else {
            run_official_installer(official).await
        };
    invalidate_version_cache(None);
    let result = result?;
    let (resolved_path, version) = installed_version(home, row).await?;
    Ok(UpdateRunOutput {
        ok: result.ok,
        output: result.output,
        previous_version,
        version,
        resolved_path,
    })
}
