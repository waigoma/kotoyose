use crate::error::SourceError;
use crate::policy::Limits;
use crate::tree::{SkipReason, Skipped};

const MAX_PATH_BYTES: usize = 512;

pub(crate) fn unsafe_char(c: char) -> bool {
    matches!(c, '\\' | ':') || c.is_control()
}

pub(crate) fn printable(path: &str) -> String {
    let end = path.floor_char_boundary(MAX_PATH_BYTES);
    let mut printable: String = path[..end]
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect();
    if end < path.len() {
        printable.push('…');
    }
    printable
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_one_megabyte_script_is_kept_and_a_larger_than_two_megabyte_file_is_skipped() {
        let limits = Limits::DEFAULT;
        assert_eq!(file_skip_reason("scripts/diff.py", 996_456, &limits), None);
        assert_eq!(
            file_skip_reason("scripts/diff.py", 2 * 1024 * 1024 + 1, &limits),
            Some(SkipReason::TooLarge)
        );
    }
}
