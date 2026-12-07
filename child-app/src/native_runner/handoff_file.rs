use anyhow::Result;
use kotoyose_protocol::handoff::WriteRequest;
use std::path::{Path, PathBuf};

pub(super) async fn write(mut request: WriteRequest, roots: &[PathBuf]) -> Result<String> {
    let cwd = super::turn_request::validate_cwd(Path::new(&request.cwd), roots)?;
    request.cwd = cwd.to_string_lossy().into_owned();
    tokio::task::spawn_blocking(move || kotoyose_runtime::handoff_file::write(&request))
        .await?
        .map_err(|error| anyhow::anyhow!(error))
}

pub(super) async fn remove(
    request: kotoyose_protocol::handoff::RemoveRequest,
    roots: &[PathBuf],
) -> Result<()> {
    let cwd = super::turn_request::validate_cwd(Path::new(&request.cwd), roots)?;
    tokio::task::spawn_blocking(move || {
        kotoyose_runtime::handoff_file::remove(&cwd, &request.session_key)
    })
    .await?
    .map_err(|error| anyhow::anyhow!(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotoyose_protocol::handoff;
    use std::{fs, process::Command};

    #[tokio::test]
    async fn advertised_file_writer_obeys_child_workspace_and_excludes_transcript() {
        assert!(super::super::features("linux-x64", false).contains(&handoff::FEATURE));
        let repo = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .arg("init")
                .current_dir(repo.path())
                .output()
                .unwrap()
                .status
                .success()
        );
        let roots = [repo.path().to_path_buf()];
        let request = |cwd: &Path| WriteRequest {
            cwd: cwd.to_string_lossy().into_owned(),
            session_key: "../child".into(),
            transcript: "Transcript".into(),
        };
        assert!(write(request(outside.path()), &roots).await.is_err());
        assert!(!outside.path().join(".kotoyose").exists());
        let relative = write(request(repo.path()), &roots).await.unwrap();
        assert_eq!(write(request(repo.path()), &roots).await.unwrap(), relative);
        assert_eq!(
            fs::read_to_string(repo.path().join(relative)).unwrap(),
            "Transcript"
        );
        let exclude = fs::read_to_string(repo.path().join(".git/info/exclude")).unwrap();
        assert_eq!(
            exclude
                .lines()
                .filter(|line| *line == "/.kotoyose/")
                .count(),
            1
        );
    }
}
