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

/// ソース全体の読み取りで除外するファイルの理由。スキル内の階層の上限はスキルを見つけた後に確かめる。
pub(crate) fn file_skip_reason(path: &str, size: u64, limits: &Limits) -> Option<SkipReason> {
    if path.split('/').count() > limits.scan_depth {
        return Some(SkipReason::TooDeep);
    }
    if size > limits.file_bytes as u64 {
        return Some(SkipReason::TooLarge);
    }
    None
}

/// 上限をメッセージ用に MiB・KiB・バイトで表す。端数は小数で示す。
pub(crate) fn size_label(bytes: u64) -> String {
    let (value, unit) = match bytes {
        0..1024 => return format!("{bytes} bytes"),
        1024..0x10_0000 => (bytes as f64 / 1024.0, "KiB"),
        _ => (bytes as f64 / 1_048_576.0, "MiB"),
    };
    if value.fract() == 0.0 {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.2} {unit}")
    }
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
        return Err(SourceError::TooLarge(format!(
            "selected folder exceeds {}",
            size_label(limits.kept_bytes as u64)
        )));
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
    fn the_kept_limit_message_names_the_configured_limit() {
        let limits = Limits::with_skill_limits(kotoyose_domain::SkillLimits {
            file_bytes: 64 * 1024,
            skill_bytes: 3 * 1024 * 1024,
        });
        let mut kept = 0;
        charge_kept(&mut kept, 3 * 1024 * 1024, &limits).unwrap();
        let error = charge_kept(&mut kept, 1, &limits).unwrap_err().to_string();
        assert!(error.contains("3 MiB"), "{error}");
        assert!(!error.contains("16 MiB"), "{error}");
        assert_eq!(size_label(1_572_864), "1.50 MiB");
        assert_eq!(size_label(65_536), "64 KiB");
        assert_eq!(size_label(1), "1 bytes");
    }

    #[test]
    fn with_skill_limits_never_lowers_the_transfer_limits() {
        let defaults = Limits::with_skill_limits(kotoyose_domain::SkillLimits::DEFAULT);
        assert_eq!(defaults, Limits::DEFAULT);
        let large = Limits::with_skill_limits(kotoyose_domain::SkillLimits::CEILING);
        assert_eq!(large.kept_bytes, 256 * 1024 * 1024);
        assert_eq!(large.file_bytes, 64 * 1024 * 1024);
        assert_eq!(large.download_bytes, 512 * 1024 * 1024);
        assert_eq!(large.scanned_bytes, 512 * 1024 * 1024);
    }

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
