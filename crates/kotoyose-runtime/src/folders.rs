//! root 内のフォルダ一覧・作成。実パス (symlink 解決後) で root 内にあるものだけを扱う。
use kotoyose_protocol::{FolderCreateResult, FolderEntry, FolderErrorReason, FolderListResult};
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

/// 一覧に載せる上限。超えたら `truncated`。
pub const MAX_ENTRIES: usize = 2000;

/// フォルダ操作の拒否理由。パスや OS のエラー本文は含めない。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum FolderError {
    #[error("path must be absolute")]
    NotAbsolute,
    #[error("path must not contain '..'")]
    ParentSegment,
    #[error("path is outside the allowed roots")]
    OutsideRoots,
    #[error("directory does not exist")]
    NotFound,
    #[error("path is not a directory")]
    NotDirectory,
    #[error("folder operation failed")]
    Io,
}

impl FolderError {
    /// Child が送る構造化理由。`Io` は文面だけで足りるので理由を付けない。
    pub fn reason(&self) -> Option<FolderErrorReason> {
        match self {
            Self::OutsideRoots => Some(FolderErrorReason::OutsideRoots),
            Self::NotFound => Some(FolderErrorReason::NotFound),
            Self::NotAbsolute | Self::ParentSegment | Self::NotDirectory => {
                Some(FolderErrorReason::Invalid)
            }
            Self::Io => None,
        }
    }
}

/// 解決できる root だけを実パスにして返す。
fn canonical_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    roots
        .iter()
        .filter_map(|r| r.canonicalize().ok())
        .filter(|r| r.is_dir())
        .collect()
}

fn inside(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| path.starts_with(r))
}

/// 実在する最も近い祖先の実パスと、その先の未作成の部分。
fn existing_prefix(path: &Path) -> Result<(PathBuf, &Path), FolderError> {
    let ancestor = path
        .ancestors()
        .find(|a| a.symlink_metadata().is_ok())
        .ok_or(FolderError::NotFound)?;
    let actual = ancestor.canonicalize().map_err(|_| FolderError::NotFound)?;
    let rest = path.strip_prefix(ancestor).map_err(|_| FolderError::Io)?;
    Ok((actual, rest))
}

/// `path` が roots の内側か。実パス (symlink 解決後) で比べ、まだ無い末尾も判定できる。
/// 字句的に `..` を含む相対パスは内側とみなさない。Host の一覧・最近の記録の絞り込みに使う。
pub fn contains(path: &Path, roots: &[PathBuf]) -> bool {
    if check_lexical(path).is_err() {
        return false;
    }
    let roots = canonical_roots(roots);
    existing_prefix(path).is_ok_and(|(actual, _)| inside(&actual, &roots))
}

/// `..` は文字列段階で拒否し、相対パスも受け付けない。FS には触れない。
fn check_lexical(path: &Path) -> Result<(), FolderError> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(FolderError::ParentSegment);
    }
    if !path.is_absolute() {
        return Err(FolderError::NotAbsolute);
    }
    Ok(())
}

/// 呼び出し側へ返す表示用パス。Windows の verbatim 接頭辞 (`\\?\`) を外す。
fn display_path(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.to_owned()
    }
}

/// 実パスをフォルダ一覧と同じ表示形式にする。実パスの解決は呼び出し側で行う。
pub fn shown(path: &Path) -> String {
    display_path(&path.to_string_lossy())
}

fn entry(name: String, path: &Path) -> FolderEntry {
    FolderEntry {
        name,
        path: shown(path),
    }
}

fn finish(mut dirs: Vec<FolderEntry>) -> (Vec<FolderEntry>, bool) {
    dirs.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    let truncated = dirs.len() > MAX_ENTRIES;
    dirs.truncate(MAX_ENTRIES);
    (dirs, truncated)
}

/// `path` 直下のディレクトリを返す。`None` は root 自体の一覧。
pub fn list_dir(path: Option<&Path>, roots: &[PathBuf]) -> Result<FolderListResult, FolderError> {
    // FS に触れる前に字句検査を終える。
    if let Some(path) = path {
        check_lexical(path)?;
    }
    let roots = canonical_roots(roots);
    let Some(path) = path else {
        let dirs = roots
            .iter()
            .map(|r| {
                let name = r
                    .file_name()
                    .map_or_else(|| r.to_string_lossy(), |n| n.to_string_lossy());
                entry(name.into_owned(), r)
            })
            .collect();
        let (directories, truncated) = finish(dirs);
        return Ok(FolderListResult {
            path: None,
            parent: None,
            directories,
            truncated,
        });
    };
    let actual = path.canonicalize().map_err(|_| FolderError::NotFound)?;
    if !inside(&actual, &roots) {
        return Err(FolderError::OutsideRoots);
    }
    if !actual.is_dir() {
        return Err(FolderError::NotDirectory);
    }
    let mut dirs = Vec::new();
    for item in std::fs::read_dir(&actual).map_err(|_| FolderError::Io)? {
        let Ok(item) = item else { continue };
        // symlink は解決し、root 外へ出るものは載せない。
        let Ok(resolved) = item.path().canonicalize() else {
            continue;
        };
        if resolved.is_dir() && inside(&resolved, &roots) {
            dirs.push(entry(
                item.file_name().to_string_lossy().into_owned(),
                &resolved,
            ));
        }
    }
    let (directories, truncated) = finish(dirs);
    let parent = actual.parent().filter(|p| inside(p, &roots)).map(shown);
    Ok(FolderListResult {
        path: Some(shown(&actual)),
        parent,
        directories,
        truncated,
    })
}

/// root 内にディレクトリを作る。存在すれば `created: false`。
///
/// 既知の受容事項: 祖先の検査から `create_dir_all` までの間に、root 内に書き込める
/// ローカルの主体が最初の未作成成分へ symlink を差し込むと root 外へ作れてしまう
/// (check-then-create の競合)。std だけでは成分ごとの no-follow 作成ができず、
/// 攻撃にはローカルの書き込み権限が要るため受け入れる。
pub fn create_dir(path: &Path, roots: &[PathBuf]) -> Result<FolderCreateResult, FolderError> {
    check_lexical(path)?;
    let roots = canonical_roots(roots);
    // 実在する最も近い祖先 (壊れた symlink も実在扱い) を実パスにして root 内か確認する。
    let (actual, rest) = existing_prefix(path)?;
    if !inside(&actual, &roots) {
        return Err(FolderError::OutsideRoots);
    }
    if !actual.is_dir() {
        return Err(FolderError::NotDirectory);
    }
    let created = !rest.as_os_str().is_empty();
    let target = if created {
        let target = actual.join(rest);
        std::fs::create_dir_all(&target).map_err(|_| FolderError::Io)?;
        target
    } else {
        actual
    };
    Ok(FolderCreateResult {
        path: shown(&target),
        created,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn roots(dir: &Path) -> Vec<PathBuf> {
        vec![dir.to_path_buf()]
    }

    #[test]
    fn lists_directories_only_sorted() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["beta", "Alpha", "gamma"] {
            fs::create_dir(tmp.path().join(name)).unwrap();
        }
        fs::write(tmp.path().join("file.txt"), "x").unwrap();
        let result = list_dir(Some(tmp.path()), &roots(tmp.path())).unwrap();
        let names: Vec<_> = result.directories.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta", "gamma"]);
        assert!(!result.truncated);
        assert_eq!(result.parent, None);
    }

    #[test]
    fn lists_parent_inside_a_root_and_truncates() {
        let tmp = tempfile::tempdir().unwrap();
        let sub = tmp.path().join("sub");
        fs::create_dir(&sub).unwrap();
        for i in 0..MAX_ENTRIES + 3 {
            fs::create_dir(sub.join(format!("d{i:05}"))).unwrap();
        }
        let result = list_dir(Some(&sub), &roots(tmp.path())).unwrap();
        assert_eq!(result.directories.len(), MAX_ENTRIES);
        assert!(result.truncated);
        let root = tmp.path().canonicalize().unwrap();
        assert_eq!(result.parent.as_deref(), root.to_str());
    }

    #[test]
    fn rejects_path_outside_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir(&root).unwrap();
        assert!(matches!(
            list_dir(Some(other.path()), &roots(&root)),
            Err(FolderError::OutsideRoots)
        ));
        let dotdot = root.join("..");
        assert!(matches!(
            list_dir(Some(&dotdot), &roots(&root)),
            Err(FolderError::ParentSegment)
        ));
        assert!(matches!(
            list_dir(Some(Path::new("relative")), &roots(&root)),
            Err(FolderError::NotAbsolute)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_not_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir_all(root.join("real")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("escape")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("inside")).unwrap();
        let result = list_dir(Some(&root), &roots(&root)).unwrap();
        let names: Vec<_> = result.directories.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["inside", "real"]);
        // 直接指定しても symlink 経由で root 外へは出られない。
        assert!(matches!(
            list_dir(Some(&root.join("escape")), &roots(&root)),
            Err(FolderError::OutsideRoots)
        ));
        assert!(matches!(
            create_dir(&root.join("escape/new"), &roots(&root)),
            Err(FolderError::OutsideRoots)
        ));
        assert!(!outside.path().join("new").exists());
    }

    #[test]
    fn none_path_lists_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("B");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let missing = tmp.path().join("missing");
        let result = list_dir(None, &[a.clone(), b.clone(), missing]).unwrap();
        assert_eq!(result.path, None);
        assert_eq!(result.parent, None);
        let paths: Vec<_> = result.directories.iter().map(|d| d.path.clone()).collect();
        assert_eq!(
            paths,
            [
                a.canonicalize().unwrap().to_string_lossy(),
                b.canonicalize().unwrap().to_string_lossy()
            ]
            .map(|p| p.into_owned())
        );
    }

    #[test]
    fn create_under_root_only() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir(&root).unwrap();
        let made = create_dir(&root.join("x/y"), &roots(&root)).unwrap();
        assert!(made.created);
        assert!(root.join("x/y").is_dir());
        assert!(matches!(
            create_dir(&other.path().join("n"), &roots(&root)),
            Err(FolderError::OutsideRoots)
        ));
        assert!(!other.path().join("n").exists());
        assert!(matches!(
            create_dir(&root.join("a/../../escape"), &roots(&root)),
            Err(FolderError::ParentSegment)
        ));
        assert!(matches!(
            create_dir(Path::new("rel"), &roots(&root)),
            Err(FolderError::NotAbsolute)
        ));
    }

    #[test]
    fn create_existing_reports_false() {
        let tmp = tempfile::tempdir().unwrap();
        let existing = tmp.path().join("there");
        fs::create_dir(&existing).unwrap();
        let result = create_dir(&existing, &roots(tmp.path())).unwrap();
        assert!(!result.created);
        assert_eq!(
            result.path,
            existing.canonicalize().unwrap().to_string_lossy()
        );
        let file = tmp.path().join("f");
        fs::write(&file, "x").unwrap();
        assert!(matches!(
            create_dir(&file, &roots(tmp.path())),
            Err(FolderError::NotDirectory)
        ));
    }

    #[test]
    fn strips_windows_verbatim_prefix() {
        for (raw, shown) in [
            (r"\\?\C:\x\y", r"C:\x\y"),
            (r"\\?\UNC\server\share\x", r"\\server\share\x"),
            (r"C:\plain", r"C:\plain"),
            ("/unix/path", "/unix/path"),
            (r"\\server\share", r"\\server\share"),
        ] {
            assert_eq!(display_path(raw), shown);
        }
    }

    #[test]
    fn lexical_rejection_precedes_any_filesystem_access() {
        let missing_root = vec![PathBuf::from("/definitely/missing/root")];
        assert_eq!(
            list_dir(Some(Path::new("/a/../b")), &missing_root).unwrap_err(),
            FolderError::ParentSegment
        );
        assert_eq!(
            list_dir(Some(Path::new("rel")), &missing_root).unwrap_err(),
            FolderError::NotAbsolute
        );
    }

    #[cfg(unix)]
    #[test]
    fn create_rejects_dangling_symlink_at_first_missing_component() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir(&root).unwrap();
        let target = outside.path().join("not-yet");
        std::os::unix::fs::symlink(&target, root.join("dangling")).unwrap();
        assert!(create_dir(&root.join("dangling/child"), &roots(&root)).is_err());
        assert!(create_dir(&root.join("dangling"), &roots(&root)).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn contains_accepts_missing_path_inside_root_only() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir(&root).unwrap();
        assert!(contains(&root.join("not-yet/deeper"), &roots(&root)));
        assert!(contains(&root, &roots(&root)));
        assert!(!contains(&other.path().join("x"), &roots(&root)));
        assert!(!contains(&root.join("../x"), &roots(&root)));
        assert!(!contains(Path::new("relative"), &roots(&root)));
    }

    #[cfg(unix)]
    #[test]
    fn contains_resolves_symlinks_before_comparing() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("escape")).unwrap();
        assert!(!contains(&root.join("escape"), &roots(&root)));
        assert!(!contains(&root.join("escape/new"), &roots(&root)));
    }

    #[test]
    fn error_reason_is_structured_for_the_wire() {
        use kotoyose_protocol::FolderErrorReason;
        assert_eq!(
            FolderError::OutsideRoots.reason(),
            Some(FolderErrorReason::OutsideRoots)
        );
        assert_eq!(
            FolderError::NotFound.reason(),
            Some(FolderErrorReason::NotFound)
        );
        assert_eq!(
            FolderError::ParentSegment.reason(),
            Some(FolderErrorReason::Invalid)
        );
        assert_eq!(
            FolderError::NotAbsolute.reason(),
            Some(FolderErrorReason::Invalid)
        );
        assert_eq!(
            FolderError::NotDirectory.reason(),
            Some(FolderErrorReason::Invalid)
        );
        assert_eq!(FolderError::Io.reason(), None);
    }
}
