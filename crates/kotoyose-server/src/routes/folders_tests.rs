use super::*;
use kotoyose_protocol::FolderErrorReason;

#[test]
fn child_failures_map_to_status_and_plain_sentence() {
    use FolderPurpose::{Browse, SaveProject};
    let rejected = |reason| ChildFolderError::Rejected {
        reason,
        message: "child runtime text".into(),
    };
    let cases = [
        (
            ChildFolderError::Offline,
            Browse,
            503,
            "Child 'desktop' is offline",
        ),
        (
            ChildFolderError::Offline,
            SaveProject,
            503,
            "Child 'desktop' is offline, so the project cannot be saved; save it again when the Child is online",
        ),
        (
            ChildFolderError::Unsupported,
            Browse,
            409,
            "Child 'desktop' must be updated to browse folders",
        ),
        (
            ChildFolderError::Timeout,
            Browse,
            504,
            "Child 'desktop' did not answer in time",
        ),
        (
            rejected(Some(FolderErrorReason::OutsideRoots)),
            Browse,
            403,
            "path is outside the allowed roots",
        ),
        (
            rejected(Some(FolderErrorReason::NotFound)),
            Browse,
            404,
            "directory does not exist",
        ),
        (
            rejected(Some(FolderErrorReason::Invalid)),
            Browse,
            422,
            "Child 'desktop' rejected the folder request",
        ),
        (
            rejected(None),
            SaveProject,
            422,
            "Child 'desktop' rejected the folder request",
        ),
    ];
    for (error, purpose, status, detail) in cases {
        let error = child_folder_error("desktop", error, purpose);
        assert_eq!(error.status.as_u16(), status, "{detail}");
        assert_eq!(error.detail, detail);
    }
}

fn place(on: Machine, roots: &[&str]) -> Place {
    Place {
        on,
        isolation: Default::default(),
        cwd: None,
        roots: roots.iter().map(|root| (*root).to_owned()).collect(),
        description: None,
    }
}

#[test]
fn inside_roots_checks_host_real_paths() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let root_str = root.path().to_str().unwrap();
    let place = place(Machine::Host, &[root_str]);
    let inner = format!("{root_str}/work/");
    assert_eq!(
        inside_roots(&place, &inner),
        Ok(PathBuf::from(format!("{root_str}/work")))
    );
    assert_eq!(
        inside_roots(&place, other.path().to_str().unwrap()),
        Err(format!(
            "cwd {:?} is outside the place roots",
            other.path().to_str().unwrap()
        ))
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(other.path(), root.path().join("escape")).unwrap();
        assert!(inside_roots(&place, &format!("{root_str}/escape")).is_err());
    }
    assert_eq!(
        inside_roots(&place, "relative/dir"),
        Err("cwd \"relative/dir\" must be an absolute path without '..'".into())
    );
}

#[test]
fn inside_roots_compares_child_paths_lexically_and_needs_roots() {
    let child = place(Machine::Child("gpu".into()), &["/srv/work"]);
    assert_eq!(
        inside_roots(&child, "/srv/work/a/./b"),
        Ok(PathBuf::from("/srv/work/a/b"))
    );
    assert!(inside_roots(&child, "/srv/worker").is_err());
    assert!(inside_roots(&child, "/srv/work/../etc").is_err());
    assert_eq!(
        inside_roots(&place(Machine::Host, &[]), "/tmp"),
        Err("The place has no folder roots; cwd is not accepted".into())
    );
}
