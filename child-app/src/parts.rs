use std::{env, ffi::OsStr, fs, io, path::Path, process::Command};

use anyhow::{Context, Result, ensure};

use crate::state;

fn pip(python: &Path) -> Command {
    let mut command = Command::new(python);
    command.env("PIP_CONFIG_FILE", "nul").args([
        "-I",
        "-m",
        "pip",
        "--isolated",
        "--disable-pip-version-check",
        "--no-input",
        "--no-color",
        "--keyring-provider",
        "disabled",
    ]);
    command
}

fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .context("同梱の Python を起動できません。")?;
    ensure!(
        status.success(),
        "実行部品の取得に失敗しました ({status})。"
    );
    Ok(())
}

pub fn repair(home: &Path) -> Result<()> {
    let exe = env::current_exe()?;
    let python = state::bundled_python(&exe)
        .context("インストーラーで導入したアプリから実行してください。")?;
    let payload = exe.with_file_name("parts");
    let requirements = payload.join("requirements.txt");
    let with_claude = fs::read_to_string(&requirements)?
        .lines()
        .any(|line| line.starts_with("claude-agent-sdk=="));
    let wheels: Vec<_> = fs::read_dir(&payload)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .filter(|path| path.extension() == Some(OsStr::new("whl")))
        .collect();
    let [wheel] = wheels.as_slice() else {
        anyhow::bail!("同梱の Kotoyose wheel を特定できません。");
    };
    state::private_dir(home)?;
    let _lock =
        state::lock(home)?.context("トレイの Kotoyose Child を終了してから実行してください。")?;
    let ready = python.with_file_name("kotoyose-ready");
    match fs::remove_file(&ready) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        result => result?,
    }

    run(pip(&python)
        .args([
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
        ])
        .arg(requirements))?;
    if !with_claude {
        run(pip(&python).args(["uninstall", "--yes", "claude-agent-sdk"]))?;
    }
    run(pip(&python)
        .args([
            "install",
            "--no-index",
            "--no-deps",
            "--force-reinstall",
            "--no-warn-script-location",
        ])
        .arg(wheel))?;
    fs::write(ready, [])?;
    println!("実行部品を取得しました。スタートメニューから Kotoyose Child を起動できます。");
    Ok(())
}
