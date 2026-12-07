use kotoyose_protocol::handoff::{FILE_LIMIT, WriteRequest};
use std::{fs, io::Write, path::Path};

pub fn relative_path(key: &str) -> String {
    // 予約名と衝突しないよう、セッションキーのハッシュを付ける。
    use sha2::{Digest, Sha256};
    let label: String = key
        .chars()
        .take(80)
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let digest = hex::encode(Sha256::digest(key.as_bytes()));
    format!(".kotoyose/handoff/{label}-{digest}.md")
}

pub fn write(request: &WriteRequest) -> Result<String, String> {
    if request.transcript.len() > FILE_LIMIT {
        return Err("handoff transcript exceeds size limit".into());
    }
    let cwd = Path::new(&request.cwd)
        .canonicalize()
        .map_err(|_| "cwd unavailable")?;
    exclude(&cwd)?;
    let mut directory = cwd.clone();
    for component in [".kotoyose", "handoff"] {
        directory.push(component);
        match fs::create_dir(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err("could not create handoff directory".into()),
        }
        directory = crate::isolation::validate_cwd(&directory, std::slice::from_ref(&cwd))
            .map_err(|_| "handoff directory outside cwd")?;
    }
    let relative = relative_path(&request.session_key);
    let name = Path::new(&relative)
        .file_name()
        .expect("generated filename");
    let mut file =
        tempfile::NamedTempFile::new_in(&directory).map_err(|_| "could not open handoff file")?;
    file.write_all(request.transcript.as_bytes())
        .map_err(|_| "could not write handoff file")?;
    file.persist(directory.join(name))
        .map_err(|_| "could not publish handoff file")?;
    Ok(relative)
}

fn exclude(cwd: &Path) -> Result<(), String> {
    let root = match crate::worktree::git(cwd, &["rev-parse", "--show-toplevel"]) {
        Ok(root) => root,
        Err(_)
            if cwd
                .ancestors()
                .any(|dir| fs::symlink_metadata(dir.join(".git")).is_ok()) =>
        {
            return Err("could not resolve git worktree for handoff exclusion".into());
        }
        Err(_) => return Ok(()),
    };
    let root = Path::new(&root)
        .canonicalize()
        .map_err(|_| "git root unavailable")?;
    let common = crate::worktree::git_common_dir(&root)?;
    let subdir = cwd
        .strip_prefix(root)
        .map_err(|_| "cwd outside git worktree")?;
    let mut rule = String::from("/");
    for part in subdir {
        let part = part.to_str().ok_or("git subfolder must be UTF-8")?;
        if part.contains(['\r', '\n']) {
            return Err("git subfolder contains a line break".into());
        }
        for ch in part.chars() {
            if matches!(ch, '\\' | '*' | '?' | '[' | '!' | '#' | ' ') {
                rule.push('\\');
            }
            rule.push(ch);
        }
        rule.push('/');
    }
    rule.push_str(".kotoyose/");
    crate::worktree::append_exclude(&common, &rule)
}

pub fn remove(cwd: &Path, key: &str) -> Result<(), String> {
    let cwd = cwd.canonicalize().map_err(|_| "cwd unavailable")?;
    let path = cwd.join(relative_path(key));
    let directory = path.parent().expect("generated parent");
    let resolved = crate::isolation::validate_cwd(directory, std::slice::from_ref(&cwd))
        .map_err(|_| "handoff directory outside cwd")?;
    let path = resolved.join(path.file_name().expect("generated filename"));
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("could not remove handoff file".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_is_inside_cwd_and_excluded_once() {
        let dir = tempfile::tempdir().unwrap();
        crate::worktree::git(dir.path(), &["init"]).unwrap();
        let request = WriteRequest {
            cwd: dir.path().to_string_lossy().into_owned(),
            session_key: "../escape".into(),
            transcript: "# Handoff".into(),
        };
        let file = write(&request).unwrap();
        assert_eq!(write(&request).unwrap(), file);
        assert!(file.starts_with(".kotoyose/handoff/"));
        assert!(!file.contains(".."));
        assert_eq!(
            fs::read_to_string(dir.path().join(file)).unwrap(),
            request.transcript
        );
        let exclude = fs::read_to_string(dir.path().join(".git/info/exclude")).unwrap();
        assert_eq!(
            exclude
                .lines()
                .filter(|line| *line == "/.kotoyose/")
                .count(),
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_to_outside_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join(".kotoyose")).unwrap();
        let request = WriteRequest {
            cwd: dir.path().to_string_lossy().into_owned(),
            session_key: "safe".into(),
            transcript: "private transcript".into(),
        };
        assert!(write(&request).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}

#[cfg(test)]
mod exclude_tests {
    use super::*;

    #[test]
    fn broken_git_marker_skips_the_file() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join(".git"), "invalid worktree").unwrap();
        let cwd = root.path().join("sub");
        fs::create_dir(&cwd).unwrap();
        let result = write(&WriteRequest {
            cwd: cwd.to_string_lossy().into_owned(),
            session_key: "new".into(),
            transcript: "history".into(),
        });
        assert_eq!(
            result.unwrap_err(),
            "could not resolve git worktree for handoff exclusion"
        );
        assert!(!cwd.join(".kotoyose").exists());
    }

    #[cfg(unix)]
    #[test]
    fn subfolder_is_excluded_as_a_literal_path() {
        let root = tempfile::tempdir().unwrap();
        crate::worktree::git(root.path(), &["init"]).unwrap();
        let sub = "#note[1]*?!\\ ";
        let cwd = root.path().join(sub);
        fs::create_dir(&cwd).unwrap();
        let result = write(&WriteRequest {
            cwd: cwd.to_string_lossy().into_owned(),
            session_key: "new".into(),
            transcript: "history".into(),
        })
        .unwrap();
        let relative = format!("{sub}/{result}");
        assert!(crate::worktree::git(root.path(), &["check-ignore", "--", &relative]).is_ok());
        let exclude = fs::read_to_string(root.path().join(".git/info/exclude")).unwrap();
        assert!(exclude.contains(r"/\#note\[1]\*\?\!\\\ /.kotoyose/"));
    }
}
