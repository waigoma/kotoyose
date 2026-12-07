#[cfg(windows)]
use anyhow::{Context, Result, ensure};
#[cfg(any(windows, test))]
use std::path::Path;
use std::{collections::BTreeMap, ffi::OsString, path::PathBuf};

/// PATH 外の既定インストール先を優先順に返す。ファイルの存在は呼び出し側が確認する。
pub(super) fn cli_candidates(name: &str, env: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let exe = format!("{name}.exe");
    let cmd = format!("{name}.cmd");
    let locations: [(&str, &[&str], &str); 6] = [
        ("USERPROFILE", &[".local", "bin"], &exe),
        ("APPDATA", &["npm"], &cmd),
        ("APPDATA", &["npm"], &exe),
        ("LOCALAPPDATA", &["Programs", name], &exe),
        ("LOCALAPPDATA", &["Microsoft", "WinGet", "Links"], &exe),
        ("USERPROFILE", &[".cargo", "bin"], &exe),
    ];
    let provider_locations: &[(&str, &[&str], &str)] = match name {
        "codex" => &[
            (
                "LOCALAPPDATA",
                &["Programs", "OpenAI", "Codex", "bin"],
                &exe,
            ),
            (
                "USERPROFILE",
                &[".codex", "packages", "standalone", "current", "bin"],
                &exe,
            ),
        ],
        "grok" => &[("USERPROFILE", &[".grok", "bin"], &exe)],
        "agent" | "cursor-agent" => &[
            ("LOCALAPPDATA", &["cursor-agent"], &cmd),
            ("LOCALAPPDATA", &["cursor-agent"], &exe),
        ],
        "agy" => &[("LOCALAPPDATA", &["Programs", "Antigravity", "bin"], &exe)],
        _ => &[],
    };
    locations
        .into_iter()
        .chain(provider_locations.iter().copied())
        .filter_map(|(key, directories, file)| {
            let mut path = PathBuf::from(env(key).filter(|root| !root.is_empty())?);
            path.extend(directories);
            path.push(file);
            Some(path)
        })
        .collect()
}

pub(super) fn contains(root: &str, path: &str) -> bool {
    let root = root.replace('/', "\\").to_lowercase();
    let path = path.replace('/', "\\").to_lowercase();
    let root = root.trim_end_matches('\\');
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|tail| tail.starts_with('\\'))
}

#[cfg(windows)]
pub(super) fn validate_cwd(path: &Path, roots: &[PathBuf]) -> Result<PathBuf> {
    let actual = path.canonicalize()?;
    ensure!(
        actual.is_dir()
            && roots.iter().any(|root| root
                .canonicalize()
                .is_ok_and(|root| contains(&root.to_string_lossy(), &actual.to_string_lossy()))),
        "cwd outside allowed roots"
    );
    Ok(actual)
}

pub(super) fn acp_data_env(env: BTreeMap<OsString, OsString>) -> BTreeMap<OsString, OsString> {
    let mut env: BTreeMap<OsString, OsString> = env
        .into_iter()
        .map(|(key, value)| (key.to_string_lossy().to_ascii_uppercase().into(), value))
        .collect();
    if let Some(profile) = env.get(std::ffi::OsStr::new("USERPROFILE")).cloned() {
        env.insert("HOME".into(), profile);
    }
    env
}

#[cfg(windows)]
pub(super) fn launch(args: &[OsString]) -> Result<i32> {
    let env: BTreeMap<String, String> = serde_json::from_str(
        args.first()
            .context("missing ACP environment")?
            .to_str()
            .context("invalid ACP environment")?,
    )?;
    let binary = args.get(1).context("missing ACP command")?;
    let resolved = if Path::new(binary).is_absolute() {
        PathBuf::from(binary)
    } else {
        crate::state::path_executable(binary.to_str().context("invalid ACP command")?)
            .context("ACP command not found")?
    };
    let mut command = std::process::Command::new(resolved);
    command.args(&args[2..]).env_clear().envs(env);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    Ok(command.status()?.code().unwrap_or(1))
}

#[cfg(windows)]
pub(super) fn wrap(command: Vec<String>) -> Result<Vec<String>> {
    let mut env = super::isolation::safe_env();
    for key in [
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "GROK_HOME",
        "CURSOR_CONFIG_DIR",
    ] {
        if let Some(value) = std::env::var_os(key) {
            env.insert(key.into(), value);
        }
    }
    let env = acp_data_env(env)
        .into_iter()
        .map(|(key, value)| {
            Ok((
                key.into_string()
                    .map_err(|_| anyhow::anyhow!("invalid environment key"))?,
                value
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("invalid environment value"))?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let exe = crate::child_app_executable()?;
    ensure!(exe.is_file(), "ACP launcher is missing");
    let mut wrapped = vec![
        exe.to_string_lossy().into_owned(),
        "--native-acp-launch".into(),
        serde_json::to_string(&env)?,
    ];
    wrapped.extend(command);
    Ok(wrapped)
}

#[cfg(any(windows, test))]
pub(super) fn windows_cli_command(path: &Path) -> Vec<String> {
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
        return vec![
            node.to_string_lossy().into_owned(),
            index.to_string_lossy().into_owned(),
        ];
    }
    vec![path.to_string_lossy().into_owned()]
}
