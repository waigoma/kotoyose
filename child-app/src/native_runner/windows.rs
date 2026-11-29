#[cfg(windows)]
use anyhow::{Context, Result, ensure};
#[cfg(windows)]
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, ffi::OsString};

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
    let exe = std::env::current_exe()?.with_file_name("kotoyose-child-app.exe");
    ensure!(exe.is_file(), "ACP launcher is missing");
    let mut wrapped = vec![
        exe.to_string_lossy().into_owned(),
        "--native-acp-launch".into(),
        serde_json::to_string(&env)?,
    ];
    wrapped.extend(command);
    Ok(wrapped)
}
