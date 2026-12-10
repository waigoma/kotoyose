use std::fs;
use std::io::Write;

use flate2::{Compression, write::GzEncoder};
use kotoyose_sources::{
    archive::extract_tar_gz, error::SourceError, local::read_local_tree, policy::Limits,
    tree::SkipReason,
};
use tar::{Builder, EntryType, Header};

type Tar = Builder<GzEncoder<Vec<u8>>>;

fn gzip(build: impl FnOnce(&mut Tar)) -> Vec<u8> {
    let mut tar = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    build(&mut tar);
    tar.into_inner().unwrap().finish().unwrap()
}

fn member(tar: &mut Tar, name: &[u8], kind: EntryType, content: &[u8]) {
    let mut header = Header::new_ustar();
    header.as_mut_bytes()[..name.len()].copy_from_slice(name);
    header.set_entry_type(kind);
    header.set_size(content.len() as u64);
    header.set_cksum();
    tar.append(&header, content).unwrap();
}

#[test]
fn extracts_selected_subfolder_and_strips_prefix() {
    let bytes = gzip(|tar| {
        member(
            tar,
            b"repo-abc/skills/pdf/SKILL.md",
            EntryType::Regular,
            b"pdf",
        );
        member(
            tar,
            b"repo-abc/skills/pdf-other/SKILL.md",
            EntryType::Regular,
            b"other",
        );
    });
    let (tree, skipped) = extract_tar_gz(&bytes, 1, "skills/pdf", &Limits::DEFAULT).unwrap();
    assert_eq!(tree.paths().collect::<Vec<_>>(), ["SKILL.md"]);
    assert_eq!(tree.get("SKILL.md"), Some(b"pdf".as_slice()));
    assert!(skipped.is_empty());
}

fn rejects_globally(name: &[u8]) {
    let bytes = gzip(|tar| member(tar, name, EntryType::Regular, b""));
    assert!(matches!(
        extract_tar_gz(&bytes, 1, "unrelated", &Limits::DEFAULT),
        Err(SourceError::Unsafe(_))
    ));
}

#[test]
fn rejects_parent_segments() {
    rejects_globally(b"../outside");
    rejects_globally(b"root/\xff/../outside");
}

#[test]
fn rejects_absolute_paths() {
    rejects_globally(b"/outside");
}

#[test]
fn skips_symlinks_and_hardlinks() {
    let bytes = gzip(|tar| {
        member(tar, b"symlink", EntryType::Symlink, b"");
        member(tar, b"hardlink", EntryType::Link, b"");
        member(tar, b"directory/", EntryType::Directory, b"");
        member(tar, b"fifo", EntryType::Fifo, b"");
        member(tar, b"\xff", EntryType::Regular, b"");
    });
    let (tree, skipped) = extract_tar_gz(&bytes, 0, "", &Limits::DEFAULT).unwrap();
    assert_eq!(tree.paths().count(), 0);
    assert_eq!(
        skipped.iter().map(|entry| entry.reason).collect::<Vec<_>>(),
        [
            SkipReason::Link,
            SkipReason::Link,
            SkipReason::Special,
            SkipReason::NotUtf8
        ]
    );
}

#[test]
fn gzip_bomb_hits_scan_cap() {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&vec![0; 10 * 1024 * 1024]).unwrap();
    let bytes = encoder.finish().unwrap();
    let limits = Limits {
        scanned_bytes: 1024 * 1024,
        ..Limits::DEFAULT
    };
    assert!(matches!(
        extract_tar_gz(&bytes, 0, "elsewhere", &limits),
        Err(SourceError::TooLarge(message)) if message == "archive expands beyond 1 MiB"
    ));
}

#[test]
fn oversized_file_is_skipped() {
    let bytes = gzip(|tar| {
        member(tar, b"big", EntryType::Regular, b"12");
        member(tar, b"ok", EntryType::Regular, b"1");
        member(tar, b"deep/file", EntryType::Regular, b"1");
    });
    let limits = Limits {
        file_bytes: 1,
        scan_depth: 1,
        ..Limits::DEFAULT
    };
    let (tree, skipped) = extract_tar_gz(&bytes, 0, "", &limits).unwrap();
    assert_eq!(tree.paths().collect::<Vec<_>>(), ["ok"]);
    assert_eq!(skipped[0].reason, SkipReason::TooLarge);
    assert_eq!(skipped[1].reason, SkipReason::TooDeep);
}

#[test]
fn long_pax_path_is_kept() {
    let path = "a".repeat(150);
    let bytes = gzip(|tar| {
        tar.append_pax_extensions([("path", path.as_bytes())])
            .unwrap();
        member(tar, b"placeholder", EntryType::Regular, b"kept");
    });
    let (tree, skipped) = extract_tar_gz(&bytes, 0, "", &Limits::DEFAULT).unwrap();
    assert_eq!(tree.get(&path), Some(b"kept".as_slice()));
    assert!(skipped.is_empty());
}

#[test]
fn member_count_cap() {
    let bytes = gzip(|tar| {
        member(tar, b"outside/a", EntryType::Regular, b"");
        member(tar, b"outside/b", EntryType::Regular, b"");
    });
    let limits = Limits {
        members: 1,
        ..Limits::DEFAULT
    };
    assert!(matches!(
        extract_tar_gz(&bytes, 0, "inside", &limits),
        Err(SourceError::TooLarge(_))
    ));
}

#[test]
fn conditional_unsafe_names_and_control_sanitizing() {
    for name in [
        b"folder/bad\\name".as_slice(),
        b"folder/bad:name",
        b"folder/bad\nname",
    ] {
        let bytes = gzip(|tar| member(tar, name, EntryType::Regular, b""));
        assert!(extract_tar_gz(&bytes, 0, "elsewhere", &Limits::DEFAULT).is_ok());
        let Err(SourceError::Unsafe(message)) =
            extract_tar_gz(&bytes, 0, "folder", &Limits::DEFAULT)
        else {
            panic!("unsafe name was accepted");
        };
        assert!(!message.chars().any(char::is_control));
        if name.contains(&b'\n') {
            assert_eq!(message, "archive entry escapes its folder: folder/bad?name");
        }
    }
}

#[test]
fn kept_byte_cap_applies_to_both_readers() {
    let limits = Limits {
        kept_bytes: 1,
        ..Limits::DEFAULT
    };
    let bytes = gzip(|tar| member(tar, b"file", EntryType::Regular, b"12"));
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("file"), b"12").unwrap();
    for result in [
        extract_tar_gz(&bytes, 0, "", &limits),
        read_local_tree(dir.path(), &limits),
    ] {
        assert!(
            matches!(result, Err(SourceError::TooLarge(message)) if message == "selected folder exceeds 1 bytes")
        );
    }
}

/// スキル内の階層はスキルのルートから数えるので、ソースのルートからの階層では 8 を超えても読む。
#[test]
fn deep_skill_files_under_a_collection_are_read() {
    let deep = "skills/kit/templates/assets/admin/js/pages/overview/index.js";
    let bytes = gzip(|tar| member(tar, deep.as_bytes(), EntryType::Regular, b"1"));
    let (tree, skipped) = extract_tar_gz(&bytes, 0, "", &Limits::DEFAULT).unwrap();
    assert_eq!(tree.paths().collect::<Vec<_>>(), [deep]);
    assert!(skipped.is_empty());

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(deep);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"1").unwrap();
    let (tree, skipped) = read_local_tree(dir.path(), &Limits::DEFAULT).unwrap();
    assert_eq!(tree.paths().collect::<Vec<_>>(), [deep]);
    assert!(skipped.is_empty());
}

#[cfg(unix)]
#[test]
fn local_walk_skips_symlinks_git_and_node_modules() {
    let dir = tempfile::tempdir().unwrap();
    for ignored in [".git", "node_modules"] {
        fs::create_dir(dir.path().join(ignored)).unwrap();
        fs::write(dir.path().join(ignored).join("file"), b"ignored").unwrap();
    }
    fs::write(dir.path().join("SKILL.md"), b"kept").unwrap();
    std::os::unix::fs::symlink(dir.path(), dir.path().join("loop")).unwrap();
    let (tree, skipped) = read_local_tree(dir.path(), &Limits::DEFAULT).unwrap();
    assert_eq!(tree.paths().collect::<Vec<_>>(), ["SKILL.md"]);
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].reason, SkipReason::Link);
}

#[cfg(unix)]
#[test]
fn local_root_symlink_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    for path in [link.clone(), link.join(""), link.join(".")] {
        assert!(matches!(
            read_local_tree(&path, &Limits::DEFAULT),
            Err(SourceError::Unsafe(_))
        ));
    }
}

#[test]
fn local_scan_and_member_limits_apply_to_skipped_files() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("large"), b"12").unwrap();
    let mut limits = Limits {
        file_bytes: 1,
        scanned_bytes: 2,
        members: 1,
        ..Limits::DEFAULT
    };
    let (tree, skipped) = read_local_tree(dir.path(), &limits).unwrap();
    assert_eq!(tree.paths().count(), 0);
    assert_eq!(skipped[0].reason, SkipReason::TooLarge);

    limits.scanned_bytes = 1;
    assert!(matches!(
        read_local_tree(dir.path(), &limits),
        Err(SourceError::TooLarge(message)) if message == "local folder exceeds scan limit"
    ));
    limits.scanned_bytes = 2;
    fs::write(dir.path().join("empty"), []).unwrap();
    assert!(matches!(
        read_local_tree(dir.path(), &limits),
        Err(SourceError::TooLarge(message)) if message == "source contains too many members"
    ));
}

#[test]
fn scan_cap_includes_pax_metadata() {
    let path = "a".repeat(1024);
    let bytes = gzip(|tar| {
        tar.append_pax_extensions([("path", path.as_bytes())])
            .unwrap();
        member(tar, b"placeholder", EntryType::Regular, b"");
    });
    let limits = Limits {
        scanned_bytes: 1024,
        ..Limits::DEFAULT
    };
    assert!(matches!(
        extract_tar_gz(&bytes, 0, "elsewhere", &limits),
        Err(SourceError::TooLarge(message)) if message == "archive expands beyond 1 KiB"
    ));
}

#[test]
fn git_archive_metadata_and_root_are_omitted() {
    let bytes = gzip(|tar| {
        member(
            tar,
            b"pax_global_header",
            EntryType::XGlobalHeader,
            b"15 comment=abc\n",
        );
        member(tar, b"repo/", EntryType::Directory, b"");
        member(tar, b"repo/SKILL.md", EntryType::Regular, b"skill");
        member(tar, b"repo/notes.md", EntryType::Regular, b"notes");
    });
    let (tree, skipped) = extract_tar_gz(&bytes, 1, "", &Limits::DEFAULT).unwrap();
    assert_eq!(tree.paths().collect::<Vec<_>>(), ["SKILL.md", "notes.md"]);
    assert!(skipped.is_empty(), "{skipped:?}");
}

#[test]
fn non_utf8_paths_are_filtered_before_reporting() {
    let bytes = gzip(|tar| {
        member(tar, b"repo/inside/bad\xff", EntryType::Regular, b"");
        member(tar, b"repo/outside/bad\xff", EntryType::Regular, b"");
    });
    let (tree, skipped) = extract_tar_gz(&bytes, 1, "inside", &Limits::DEFAULT).unwrap();
    assert_eq!(tree.paths().count(), 0);
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].path, "bad�");
    assert_eq!(skipped[0].reason, SkipReason::NotUtf8);
}

#[test]
fn pax_parent_segments_are_fatal_even_outside_selection() {
    let bytes = gzip(|tar| {
        tar.append_pax_extensions([("path", b"outside/../file".as_slice())])
            .unwrap();
        member(tar, b"placeholder", EntryType::Regular, b"");
    });
    assert!(matches!(
        extract_tar_gz(&bytes, 0, "inside", &Limits::DEFAULT),
        Err(SourceError::Unsafe(_))
    ));
}

#[cfg(unix)]
#[test]
fn local_absolute_symlink_target_is_never_read() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("/etc/passwd", dir.path().join("link")).unwrap();
    let limits = Limits {
        scanned_bytes: 0,
        ..Limits::DEFAULT
    };
    let (tree, skipped) = read_local_tree(dir.path(), &limits).unwrap();
    assert_eq!(tree.paths().count(), 0);
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].path, "link");
    assert_eq!(skipped[0].reason, SkipReason::Link);
}

#[test]
fn invalid_archive_paths_are_skipped_and_diagnostics_are_bounded() {
    let long = format!("{}éx", "a".repeat(511));
    let bytes = gzip(|tar| {
        tar.append_pax_extensions([("path", long.as_bytes())])
            .unwrap();
        member(tar, b"placeholder", EntryType::Regular, b"");
        member(tar, b" spaced", EntryType::Regular, b"");
        member(tar, b"valid", EntryType::Regular, b"");
    });
    let (tree, skipped) = extract_tar_gz(&bytes, 0, "", &Limits::DEFAULT).unwrap();
    assert_eq!(tree.paths().collect::<Vec<_>>(), ["valid"]);
    assert_eq!(skipped.len(), 2);
    assert_eq!(skipped[0].reason, SkipReason::InvalidPath);
    assert_eq!(skipped[0].path, format!("{}…", "a".repeat(511)));
    assert_eq!(skipped[1].reason, SkipReason::InvalidPath);
    assert_eq!(skipped[1].path, " spaced");

    let unsafe_name = format!("{}/..", "a".repeat(512));
    let bytes = gzip(|tar| {
        tar.append_pax_extensions([("path", unsafe_name.as_bytes())])
            .unwrap();
        member(tar, b"placeholder", EntryType::Regular, b"");
    });
    let Err(SourceError::Unsafe(message)) = extract_tar_gz(&bytes, 0, "", &Limits::DEFAULT) else {
        panic!("expected Unsafe");
    };
    assert_eq!(
        message,
        format!("archive entry escapes its folder: {}…", "a".repeat(512))
    );
}

#[test]
fn local_invalid_relative_path_is_reported_and_skipped() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(" spaced"), b"skip").unwrap();
    fs::write(dir.path().join("valid"), b"keep").unwrap();
    let (tree, skipped) = read_local_tree(dir.path(), &Limits::DEFAULT).unwrap();
    assert_eq!(tree.paths().collect::<Vec<_>>(), ["valid"]);
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].reason, SkipReason::InvalidPath);
    assert_eq!(skipped[0].path, " spaced");
}

#[test]
fn configured_skill_limits_decide_which_files_are_kept() {
    let png: Vec<u8> = std::iter::repeat_n(0x89, 3 * 1024 * 1024).collect();
    let bytes = gzip(|tar| member(tar, b"logo.png", EntryType::Regular, &png));
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("logo.png"), &png).unwrap();
    let wide = Limits::with_skill_limits(kotoyose_domain::SkillLimits {
        file_bytes: 4 * 1024 * 1024,
        skill_bytes: 4 * 1024 * 1024,
    });
    for (tree, skipped) in [
        extract_tar_gz(&bytes, 0, "", &wide).unwrap(),
        read_local_tree(dir.path(), &wide).unwrap(),
        // 既定の上限 (2 MiB) では 3 MiB のファイルは除外される。
        extract_tar_gz(&bytes, 0, "", &Limits::DEFAULT).unwrap(),
        read_local_tree(dir.path(), &Limits::DEFAULT).unwrap(),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, result)| {
        assert_eq!(index < 2, result.0.get("logo.png").is_some(), "{index}");
        result
    }) {
        assert_eq!(tree.paths().count() + skipped.len(), 1);
    }
}
