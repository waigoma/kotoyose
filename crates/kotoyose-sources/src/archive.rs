//! tar.gz の展開量を監視しながら、選択したファイルをメモリに読み取る。

use std::cell::Cell;
use std::io::{self, Read};

use flate2::read::MultiGzDecoder;
use tar::{Archive, EntryType};

use crate::accounting::{
    charge_kept, check_members, file_skip_reason, printable, size_label, skip, unsafe_char,
    valid_relative_path,
};
use crate::error::SourceError;
use crate::policy::Limits;
use crate::tree::{FileTree, SkipReason, Skipped};

/// 先頭の `strip` 階層を除き、`select` 配下のファイルをそのフォルダーからの相対パスで返す。
/// `select` が空なら全体を選ぶ。危険なパスや展開量・件数の上限超過はエラーになる。
pub fn extract_tar_gz(
    bytes: &[u8],
    strip: usize,
    select: &str,
    limits: &Limits,
) -> Result<(FileTree, Vec<Skipped>), SourceError> {
    let exceeded = Cell::new(false);
    let scan_limit = format!(
        "archive expands beyond {}",
        size_label(limits.scanned_bytes)
    );
    let reader = ScanReader {
        inner: MultiGzDecoder::new(bytes),
        remaining: limits.scanned_bytes,
        exceeded: &exceeded,
        message: &scan_limit,
    };
    let mut archive = Archive::new(reader);
    let result = collect_members(&mut archive, strip, select, limits).and_then(|result| {
        // tar の終端以降も gzip の末尾まで消費し、展開量とチェックサムを検証する。
        io::copy(&mut archive.into_inner(), &mut io::sink()).map_err(invalid_archive)?;
        Ok(result)
    });
    if exceeded.get() {
        return Err(SourceError::TooLarge(scan_limit));
    }
    result
}

struct ScanReader<'a, R> {
    inner: R,
    remaining: u64,
    exceeded: &'a Cell<bool>,
    message: &'a str,
}

impl<R: Read> Read for ScanReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 && !buffer.is_empty() {
            if self.inner.read(&mut [0])? == 0 {
                return Ok(0);
            }
            self.exceeded.set(true);
            return Err(io::Error::other(self.message.to_owned()));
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
        let kind = entry.header().entry_type();
        if matches!(
            kind,
            EntryType::XGlobalHeader
                | EntryType::XHeader
                | EntryType::GNULongName
                | EntryType::GNULongLink
        ) {
            continue;
        }
        let raw_path = entry.path_bytes();
        if raw_path.starts_with(b"/")
            || raw_path
                .split(|byte| *byte == b'/')
                .any(|part| part == b"..")
        {
            return Err(unsafe_path(&String::from_utf8_lossy(&raw_path)));
        }
        let mut stripped = Vec::new();
        for component in raw_path
            .split(|byte| *byte == b'/')
            .filter(|part| !matches!(*part, b"" | b"."))
            .skip(strip)
        {
            if !stripped.is_empty() {
                stripped.push(b'/');
            }
            stripped.extend_from_slice(component);
        }
        let selected = if selection.is_empty() {
            stripped.as_slice()
        } else if let Some(relative) = stripped.strip_prefix(prefix.as_bytes()) {
            relative
        } else {
            continue;
        };
        if selected.is_empty() {
            continue;
        }
        let original = String::from_utf8_lossy(&raw_path);
        if original.chars().any(unsafe_char) {
            return Err(unsafe_path(&original));
        }
        let Ok(selected) = std::str::from_utf8(selected) else {
            skip(
                &mut skipped,
                &String::from_utf8_lossy(selected),
                SkipReason::NotUtf8,
            );
            continue;
        };
        if !valid_relative_path(selected) {
            skip(&mut skipped, selected, SkipReason::InvalidPath);
            continue;
        }
        let reason = match kind {
            EntryType::Regular => file_skip_reason(selected, entry.size(), limits),
            EntryType::Directory => continue,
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
