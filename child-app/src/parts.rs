#[cfg(windows)]
use std::{env, ffi::OsStr, fs, io, os::windows::process::CommandExt};
use std::{path::Path, process::Command};

#[cfg(windows)]
use anyhow::{Context, Result, ensure};

#[cfg(windows)]
use crate::{components, messages, state};

pub fn pip(python: &Path) -> Command {
    let mut command = Command::new(python);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
        .env(
            "PIP_CONFIG_FILE",
            if cfg!(windows) { "nul" } else { "/dev/null" },
        )
        .args([
            "-I",
            "-u",
            "-m",
            "pip",
            "--isolated",
            "--disable-pip-version-check",
            "--no-input",
            "--no-color",
            "--timeout",
            "10",
            "--retries",
            "2",
            "--keyring-provider",
            "disabled",
        ]);
    command
}

pub const INSTALL_LOCKED: &[&str] = &[
    "install",
    "--require-hashes",
    "--no-deps",
    "--only-binary=:all:",
    "--force-reinstall",
    "--index-url",
    "https://pypi.org/simple",
    "--no-warn-script-location",
    "--progress-bar",
    "off",
    "-r",
];

#[cfg(windows)]
fn run(command: &mut Command) -> Result<()> {
    let status = command.status().context(messages::PYTHON_START)?;
    ensure!(status.success(), messages::windows::repair_failed(status));
    Ok(())
}

#[cfg(windows)]
pub async fn repair(home: &Path, previous_version: Option<&OsStr>) -> Result<()> {
    let exe = env::current_exe()?;
    let runtime = components::Runtime::installed().context(messages::windows::REPAIR_SOURCE)?;
    let python = &runtime.python;
    let payload = exe.with_file_name("parts");
    let requirements = payload.join("requirements.txt");
    let wheels: Vec<_> = fs::read_dir(&payload)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .filter(|path| path.extension() == Some(OsStr::new("whl")))
        .collect();
    let [wheel] = wheels.as_slice() else {
        anyhow::bail!(messages::windows::REPAIR_WHEEL);
    };
    state::private_dir(home)?;
    let _lock = state::lock(home)?.context(messages::windows::REPAIR_LOCKED)?;
    if let Some(previous_version) = previous_version {
        let previous_version = previous_version
            .to_str()
            .filter(|version| {
                version.starts_with(|ch: char| ch.is_ascii_digit())
                    && version
                        .bytes()
                        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'.' | b'-'))
            })
            .context("Invalid previous installation version.")?;
        let current = exe
            .parent()
            .and_then(Path::parent)
            .context(messages::windows::REPAIR_SOURCE)?;
        let previous = current.with_file_name(previous_version);
        if !current
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(previous_version))
        {
            let previous_python = previous.join("python").join("python.exe");
            components::carry_provider_repairs(
                &previous_python,
                python,
                &state::site_packages(&previous_python),
            )
            .context(messages::COMPONENT_REPAIR_STATE)?;
        }
    }
    let ready = python.with_file_name("kotoyose-ready");
    match fs::remove_file(&ready) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        result => result?,
    }

    run(pip(python).args(INSTALL_LOCKED).arg(requirements))?;
    run(pip(python)
        .args([
            "install",
            "--no-index",
            "--no-deps",
            "--force-reinstall",
            "--no-warn-script-location",
        ])
        .arg(wheel))?;
    fs::write(ready, [])?;
    for provider in components::providers() {
        if components::needs_reinstall(python, &provider.id) {
            println!("Restoring {} from PyPI.", provider.name);
            let result = match components::install_command(&runtime, &provider) {
                Ok(command) => {
                    components::run_pip(
                        command,
                        state::python_root(python),
                        None,
                        std::time::Duration::from_secs(180),
                    )
                    .await
                }
                Err(error) => Err(error),
            };
            match result {
                Ok(()) => components::clear_reinstall(python, &provider.id)
                    .context(messages::COMPONENT_REPAIR_STATE)?,
                Err(error) => println!("{} needs reinstall. {error}", provider.name),
            }
        }
    }
    println!("{}", messages::windows::REPAIR_DONE);
    Ok(())
}
