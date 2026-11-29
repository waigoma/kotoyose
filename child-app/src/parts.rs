use crate::state;
use anyhow::Result;
use std::{fs::File, io::Write, path::Path};

fn record_repair(log_dir: &Path) -> Result<()> {
    state::private_dir(log_dir)?;
    let temp = tempfile::NamedTempFile::new_in(log_dir)?;
    state::protect_secret(temp.path())?;
    let mut file: File = temp.persist(log_dir.join("repair.log"))?;
    writeln!(file, "Pure Rust runtime: no runtime packages to repair.")?;
    Ok(())
}

#[cfg(windows)]
pub async fn repair(home: &Path, _previous_version: Option<&std::ffi::OsStr>) -> Result<()> {
    use anyhow::Context;
    state::private_dir(home)?;
    let _lock = state::lock(home)?.context(crate::messages::windows::REPAIR_LOCKED)?;
    record_repair(&crate::local_log::folder(home))
}

#[cfg(target_os = "linux")]
pub async fn repair_linux(_version: &Path, _previous: Option<&Path>, log_dir: &Path) -> Result<()> {
    record_repair(log_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_rust_repair_ignores_legacy_runtime_files_and_replaces_log() {
        let root = tempfile::tempdir().unwrap();
        let logs = root.path().join("logs");
        std::fs::create_dir_all(root.path().join("python")).unwrap();
        std::fs::create_dir_all(root.path().join("bin/parts")).unwrap();
        std::fs::write(root.path().join("bin/parts/legacy.whl"), []).unwrap();
        record_repair(&logs).unwrap();
        let path = logs.join("repair.log");
        let expected = "Pure Rust runtime: no runtime packages to repair.\n";
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        std::fs::write(&path, "old log").unwrap();
        record_repair(&logs).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
