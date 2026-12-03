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
