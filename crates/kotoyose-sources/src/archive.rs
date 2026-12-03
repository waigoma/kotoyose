//! tar.gz の展開量を監視しながら、選択したファイルをメモリに読み取る。

use std::cell::Cell;
use std::io::{self, Read};

use flate2::read::MultiGzDecoder;
use tar::{Archive, EntryType};

use crate::error::SourceError;
use crate::policy::Limits;
use crate::tree::{FileTree, SkipReason, Skipped};

const SCAN_LIMIT: &str = "archive expands beyond 256 MiB";
const MAX_PATH_BYTES: usize = 512;

/// 先頭の `strip` 階層を除き、`select` 配下のファイルをそのフォルダーからの相対パスで返す。
/// `select` が空なら全体を選ぶ。危険なパスや展開量・件数の上限超過はエラーになる。
pub fn extract_tar_gz(
    bytes: &[u8],
    strip: usize,
    select: &str,
    limits: &Limits,
) -> Result<(FileTree, Vec<Skipped>), SourceError> {
    let exceeded = Cell::new(false);
    let reader = ScanReader {
        inner: MultiGzDecoder::new(bytes),
        remaining: limits.scanned_bytes,
        exceeded: &exceeded,
    };
    let mut archive = Archive::new(reader);
    let result = collect_members(&mut archive, strip, select, limits).and_then(|result| {
        // tar の終端以降も gzip の末尾まで消費し、展開量とチェックサムを検証する。
        io::copy(&mut archive.into_inner(), &mut io::sink()).map_err(invalid_archive)?;
        Ok(result)
    });
    if exceeded.get() {
        return Err(SourceError::TooLarge(SCAN_LIMIT.into()));
    }
    result
}

struct ScanReader<'a, R> {
    inner: R,
    remaining: u64,
    exceeded: &'a Cell<bool>,
}

impl<R: Read> Read for ScanReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 && !buffer.is_empty() {
            if self.inner.read(&mut [0])? == 0 {
                return Ok(0);
            }
            self.exceeded.set(true);
            return Err(io::Error::other(SCAN_LIMIT));
        }
        let len = (buffer.len() as u64).min(self.remaining) as usize;
        let read = self.inner.read(&mut buffer[..len])?;
        self.remaining -= read as u64;
        Ok(read)
    }
}

fn collect_members(
    archive: &mut Archive<impl Read>,
    strip: usize,
    select: &str,
    limits: &Limits,
) -> Result<(FileTree, Vec<Skipped>), SourceError> {
    let mut tree = FileTree::default();
    let mut skipped = Vec::new();
    let mut kept = 0;
    let selection = select.trim_end_matches('/');
    let prefix = format!("{selection}/");
    for (index, entry) in archive.entries().map_err(invalid_archive)?.enumerate() {
        check_members(index, limits)?;
        let mut entry = entry.map_err(invalid_archive)?;
        let raw_path = entry.path_bytes();
        if raw_path.starts_with(b"/")
            || raw_path
                .split(|byte| *byte == b'/')
                .any(|part| part == b"..")
        {
            return Err(unsafe_path(&String::from_utf8_lossy(&raw_path)));
        }
        let Ok(original) = std::str::from_utf8(&raw_path) else {
            skip(
                &mut skipped,
                &String::from_utf8_lossy(&raw_path),
                SkipReason::NotUtf8,
            );
            continue;
        };
        let mut stripped = String::new();
        for component in original
            .split('/')
            .filter(|part| !matches!(*part, "" | "."))
            .skip(strip)
        {
            if !stripped.is_empty() {
                stripped.push('/');
            }
            stripped.push_str(component);
        }
        let selected = if selection.is_empty() {
            stripped.as_str()
        } else if stripped == selection {
            ""
        } else if let Some(relative) = stripped.strip_prefix(&prefix) {
            relative
        } else {
            continue;
        };
        if original.chars().any(unsafe_char)
            || (!selected.is_empty() && !valid_relative_path(selected))
        {
            return Err(unsafe_path(original));
        }
        let reason = match entry.header().entry_type() {
            EntryType::Regular if !selected.is_empty() => {
                file_skip_reason(selected, entry.size(), limits)
            }
            EntryType::Regular | EntryType::Directory => continue,
            EntryType::Symlink | EntryType::Link => Some(SkipReason::Link),
            _ => Some(SkipReason::Special),
        };
        if let Some(reason) = reason {
            skip(&mut skipped, selected, reason);
            continue;
        }
        let size = entry.size() as usize;
        let selected = selected.to_owned();
        charge_kept(&mut kept, size, limits)?;
        // 宣言サイズが大きくても、実際に読んだ分だけメモリを確保する。
        let mut content = Vec::new();
        entry.read_to_end(&mut content).map_err(invalid_archive)?;
        if content.len() != size {
            return Err(SourceError::Invalid("invalid tar.gz archive".into()));
        }
        tree.insert(selected, content);
    }
    Ok((tree, skipped))
}

fn invalid_archive(_: io::Error) -> SourceError {
    SourceError::Invalid("invalid tar.gz archive".into())
}

fn unsafe_path(path: &str) -> SourceError {
    SourceError::Unsafe(format!(
        "archive entry escapes its folder: {}",
        printable(path)
    ))
}

fn unsafe_char(c: char) -> bool {
    matches!(c, '\\' | ':') || c.is_control()
}

fn printable(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

// ストレージ層に依存せず、格納時の相対パス制約に合わせる。
pub(crate) fn valid_relative_path(path: &str) -> bool {
    path.len() <= MAX_PATH_BYTES
        && !path.chars().any(unsafe_char)
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && part.trim() == part)
}

pub(crate) fn file_skip_reason(path: &str, size: u64, limits: &Limits) -> Option<SkipReason> {
    if path.split('/').count() > limits.depth {
        return Some(SkipReason::TooDeep);
    }
    if size > limits.file_bytes as u64 {
        return Some(SkipReason::TooLarge);
    }
    None
}

pub(crate) fn skip(skipped: &mut Vec<Skipped>, path: &str, reason: SkipReason) {
    skipped.push(Skipped {
        path: printable(path),
        reason,
    });
}

pub(crate) fn charge_kept(
    kept: &mut usize,
    size: usize,
    limits: &Limits,
) -> Result<(), SourceError> {
    if size > limits.kept_bytes - *kept {
        return Err(SourceError::TooLarge(
            "selected folder exceeds 16 MiB".into(),
        ));
    }
    *kept += size;
    Ok(())
}

pub(crate) fn check_members(index: usize, limits: &Limits) -> Result<(), SourceError> {
    if index >= limits.members {
        return Err(SourceError::TooLarge(
            "source contains too many members".into(),
        ));
    }
    Ok(())
}
