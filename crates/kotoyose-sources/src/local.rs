//! ローカルディレクトリからファイルを読み取る。

use std::fs::{self, File, Metadata};
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::accounting::{charge_kept, check_members, file_skip_reason, skip, valid_relative_path};
use crate::error::SourceError;
use crate::policy::Limits;
use crate::tree::{FileTree, SkipReason, Skipped};

const IGNORED_DIRECTORIES: [&str; 2] = [".git", "node_modules"];

/// 実ディレクトリ配下の通常ファイルと除外理由を返す。
/// ルートのシンボリックリンクを拒否し、配下のリンクと除外対象のディレクトリを読み飛ばす。
/// 読み取り中にディレクトリの構成が変更されないことを前提とする。
pub fn read_local_tree(
    root: &Path,
    limits: &Limits,
) -> Result<(FileTree, Vec<Skipped>), SourceError> {
    // 末尾の区切りや `/.` を除き、ルートのリンクをメタデータで識別できるようにする。
    let root: PathBuf = root.components().collect();
    if !fs::symlink_metadata(&root).map_err(local_error)?.is_dir() {
        return Err(SourceError::Unsafe(
            "local root must be a real directory".into(),
        ));
    }
    let mut walk = LocalWalk {
        limits,
        tree: FileTree::default(),
        skipped: Vec::new(),
        members: 0,
        scanned: 0,
        kept: 0,
    };
    walk.read_directory(&root, "")?;
    Ok((walk.tree, walk.skipped))
}

struct LocalWalk<'a> {
    limits: &'a Limits,
    tree: FileTree,
    skipped: Vec<Skipped>,
    members: usize,
    scanned: u64,
    kept: usize,
}

impl LocalWalk<'_> {
    fn read_directory(&mut self, directory: &Path, prefix: &str) -> Result<(), SourceError> {
        for entry in fs::read_dir(directory).map_err(local_error)? {
            check_members(self.members, self.limits)?;
            self.members += 1;
            let entry = entry.map_err(local_error)?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(local_error)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                skip(
                    &mut self.skipped,
                    &format!("{prefix}{}", name.to_string_lossy()),
                    SkipReason::NotUtf8,
                );
                continue;
            };
            let relative = format!("{prefix}{name}");
            if metadata.is_symlink() {
                skip(&mut self.skipped, &relative, SkipReason::Link);
                continue;
            }
            if metadata.is_dir() && IGNORED_DIRECTORIES.contains(&name) {
                continue;
            }
            if metadata.is_file() {
                self.read_file(&path, relative, &metadata)?;
            } else if !valid_relative_path(&relative) {
                skip(&mut self.skipped, &relative, SkipReason::InvalidPath);
            } else if metadata.is_dir() {
                if relative.split('/').count() < self.limits.scan_depth {
                    self.read_directory(&path, &format!("{relative}/"))?;
                } else {
                    skip(&mut self.skipped, &relative, SkipReason::TooDeep);
                }
            } else {
                skip(&mut self.skipped, &relative, SkipReason::Special);
            }
        }
        Ok(())
    }

    fn read_file(
        &mut self,
        path: &Path,
        relative: String,
        metadata: &Metadata,
    ) -> Result<(), SourceError> {
        let size = metadata.len();
        if size > self.limits.scanned_bytes - self.scanned {
            return Err(SourceError::TooLarge(
                "local folder exceeds scan limit".into(),
            ));
        }
        self.scanned += size;
        if !valid_relative_path(&relative) {
            skip(&mut self.skipped, &relative, SkipReason::InvalidPath);
            return Ok(());
        }
        if let Some(reason) = file_skip_reason(&relative, size, self.limits) {
            skip(&mut self.skipped, &relative, reason);
            return Ok(());
        }
        charge_kept(&mut self.kept, size as usize, self.limits)?;
        let mut content = Vec::new();
        let file = File::open(path).map_err(local_error)?;
        #[cfg(unix)]
        {
            let opened = file.metadata().map_err(local_error)?;
            if (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino()) {
                return Err(SourceError::Changed);
            }
        }
        file.take(size.saturating_add(1))
            .read_to_end(&mut content)
            .map_err(local_error)?;
        if content.len() as u64 != size {
            return Err(SourceError::Changed);
        }
        self.tree.insert(relative, content);
        Ok(())
    }
}

fn local_error(error: io::Error) -> SourceError {
    if error.kind() == io::ErrorKind::NotFound {
        return SourceError::NotFound("local source not found".into());
    }
    SourceError::Invalid("cannot read local source".into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn same_size_replacement_is_detected_before_reading() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        fs::write(&path, b"original").unwrap();
        let metadata = fs::symlink_metadata(&path).unwrap();
        fs::rename(&path, dir.path().join("original")).unwrap();
        fs::write(&path, b"replaced").unwrap();
        let mut walk = LocalWalk {
            limits: &Limits::DEFAULT,
            tree: FileTree::default(),
            skipped: Vec::new(),
            members: 0,
            scanned: 0,
            kept: 0,
        };
        assert!(matches!(
            walk.read_file(&path, "file".into(), &metadata),
            Err(SourceError::Changed)
        ));
        assert_eq!(walk.tree.paths().count(), 0);
    }
}
