//! リンクを辿らず親ディレクトリを固定したファイル操作。
use std::{fs::File, io, path::Path};

/// 検証済みの親を保持するファイル参照。Unix では全ディレクトリを no-follow で開く。
/// Windows では使用直前にも各成分の reparse point を拒否する。
pub struct SecureFile {
    #[cfg(unix)]
    parent: File,
    #[cfg(not(unix))]
    path: std::path::PathBuf,
    #[cfg(unix)]
    name: std::ffi::CString,
}

/// symlink と Windows の reparse point を同じ基準で判定する。
pub fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

#[cfg(unix)]
fn open_at(parent: &File, name: &std::ffi::CStr, flags: i32) -> io::Result<File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // 親 fd と単一成分のみを使い、名前解決時のリンク追跡を禁止する。
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            0o644,
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

impl SecureFile {
    /// root 内の安全な相対パスを参照する。不足する親は create_parents の場合だけ作る。
    pub fn new(root: &Path, relative: &str, create_parents: bool) -> io::Result<Self> {
        if !crate::skills::valid_relative_path(relative) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid relative path",
            ));
        }
        let absolute = std::path::absolute(root)?;
        if absolute
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(io::Error::other("parent path component refused"));
        }
        #[cfg(unix)]
        let mut components: Vec<_> = absolute
            .components()
            .filter_map(|c| match c {
                std::path::Component::Normal(s) => Some(s.to_owned()),
                _ => None,
            })
            .collect();
        let mut parts = relative.split('/').collect::<Vec<_>>();
        let _leaf = parts.pop().unwrap();
        #[cfg(unix)]
        let name = std::ffi::CString::new(_leaf).unwrap();
        #[cfg(unix)]
        components.extend(parts.into_iter().map(std::ffi::OsString::from));
        #[cfg(unix)]
        {
            use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
            let root_depth = absolute
                .components()
                .filter(|c| matches!(c, std::path::Component::Normal(_)))
                .count();
            let mut parent = File::open("/")?;
            for (index, part) in components.iter().enumerate() {
                let part = std::ffi::CString::new(part.as_bytes())?;
                parent = match open_at(&parent, &part, libc::O_RDONLY | libc::O_DIRECTORY) {
                    Err(e)
                        if e.kind() == io::ErrorKind::NotFound
                            && create_parents
                            && index >= root_depth =>
                    {
                        let result =
                            unsafe { libc::mkdirat(parent.as_raw_fd(), part.as_ptr(), 0o755) };
                        if result != 0
                            && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists
                        {
                            return Err(io::Error::last_os_error());
                        }
                        open_at(&parent, &part, libc::O_RDONLY | libc::O_DIRECTORY)?
                    }
                    result => result?,
                };
            }
            Ok(Self { parent, name })
        }
        #[cfg(not(unix))]
        {
            let path = absolute.join(relative);
            check_components(&absolute)?;
            let mut parent = absolute;
            for part in parts {
                parent.push(part);
                check_components(&parent)?;
                if create_parents && !parent.exists() {
                    std::fs::create_dir(&parent)?;
                }
            }
            check_components(&path)?;
            Ok(Self { path })
        }
    }

    /// 通常ファイルを no-follow で開く。存在しなければ NotFound。
    pub fn open(&self) -> io::Result<File> {
        #[cfg(unix)]
        let file = open_at(&self.parent, &self.name, libc::O_RDONLY | libc::O_NONBLOCK)?;
        #[cfg(not(unix))]
        let file = {
            check_components(&self.path)?;
            File::open(&self.path)?
        };
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("not a regular file"));
        }
        Ok(file)
    }

    /// 同じ親 fd 内で一時ファイルを作り rename する。既存のリンクは拒否する。
    pub fn write(&self, content: &[u8]) -> io::Result<std::fs::Metadata> {
        use std::io::Write;
        let existing = match self.open() {
            Ok(file) => Some(file.metadata()?.permissions()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let temp = std::ffi::CString::new(format!(".tmp-{}", uuid::Uuid::new_v4())).unwrap();
            let mut file = open_at(
                &self.parent,
                &temp,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            )?;
            let result = (|| {
                if let Some(permissions) = existing {
                    file.set_permissions(permissions)?;
                }
                file.write_all(content)?;
                file.sync_all()?;
                let metadata = file.metadata()?;
                if unsafe {
                    libc::renameat(
                        self.parent.as_raw_fd(),
                        temp.as_ptr(),
                        self.parent.as_raw_fd(),
                        self.name.as_ptr(),
                    )
                } != 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(metadata)
            })();
            if result.is_err() {
                unsafe {
                    libc::unlinkat(self.parent.as_raw_fd(), temp.as_ptr(), 0);
                }
            }
            result
        }
        #[cfg(not(unix))]
        {
            check_components(&self.path)?;
            let temp = self
                .path
                .with_file_name(format!(".tmp-{}", uuid::Uuid::new_v4()));
            let result = (|| {
                let mut file = File::options().write(true).create_new(true).open(&temp)?;
                if let Some(permissions) = existing {
                    file.set_permissions(permissions)?;
                }
                file.write_all(content)?;
                file.sync_all()?;
                check_components(&self.path)?;
                std::fs::rename(&temp, &self.path)?;
                file.metadata()
            })();
            if result.is_err() {
                let _ = std::fs::remove_file(temp);
            }
            result
        }
    }

    /// 同じ親 fd 内の通常ファイルを削除する。存在しなければ false。
    pub fn delete(&self) -> io::Result<bool> {
        match self.open() {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            if unsafe { libc::unlinkat(self.parent.as_raw_fd(), self.name.as_ptr(), 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        #[cfg(not(unix))]
        {
            check_components(&self.path)?;
            std::fs::remove_file(&self.path)?;
        }
        Ok(true)
    }
}

#[cfg(not(unix))]
fn check_components(path: &Path) -> io::Result<()> {
    let mut current = std::path::PathBuf::new();
    for component in path.components() {
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(m) if is_link(&m) => return Err(io::Error::other("reparse point refused")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn parent_swap_cannot_redirect_operations() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("refs")).unwrap();
        std::fs::write(dir.path().join("refs/a"), "inside").unwrap();
        std::fs::write(outside.path().join("a"), "outside").unwrap();
        let file = SecureFile::new(dir.path(), "refs/a", false).unwrap();
        std::fs::rename(dir.path().join("refs"), dir.path().join("old")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("refs")).unwrap();
        use std::io::Read;
        let mut text = String::new();
        file.open().unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "inside");
        file.write(b"updated").unwrap();
        assert!(file.delete().unwrap());
        assert_eq!(
            std::fs::read_to_string(outside.path().join("a")).unwrap(),
            "outside"
        );
        assert!(SecureFile::new(dir.path(), "refs/a", false).is_err());
    }
}
