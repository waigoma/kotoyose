//! Library (Prompt / Skill) の本文解決と、リンク型ファイルの安全な読み書き。
//!
//! 管理型 (設定に `path` がない) の本文は [`LibraryStore`] から、リンク型はファイルから読む。
//! リンク型は拒否ポリシーを適用し、解決済みルート内の許可された対象だけを原子的に置き換える。
use crate::error::AppError;
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use kotoyose_domain::{
    Alias, ConfigV2, PromptFile, SkillContent, SkillLimits, ToolsetRef, remove_toolset_refs,
    rewrite_toolset_refs,
};
use kotoyose_runtime::skills::SkillTree;
use kotoyose_storage::{
    LibraryKind, LibraryStore,
    library::{MAX_FILES_PER_ENTRY, MAX_PATH_DEPTH, SKILL_MAIN, validate_relative_path},
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// 設定上の Library 項目。`path` があればリンク型。
pub(crate) struct EntryView {
    pub path: Option<String>,
    pub description: Option<String>,
}

pub(crate) fn entry(config: &ConfigV2, kind: LibraryKind, name: &str) -> Option<EntryView> {
    match kind {
        LibraryKind::Prompts => config.prompts.get(name).map(|p| EntryView {
            path: p.path.clone(),
            description: p.description.clone(),
        }),
        LibraryKind::Skills => config.skills.get(name).map(|s| EntryView {
            path: s.path.clone(),
            description: s.description.clone(),
        }),
    }
}

pub(crate) fn require_entry(
    config: &ConfigV2,
    kind: LibraryKind,
    name: &str,
) -> Result<EntryView, AppError> {
    entry(config, kind, name).ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "entry not found"))
}

pub(crate) fn set_path(config: &mut ConfigV2, kind: LibraryKind, name: &str, path: Option<String>) {
    match kind {
        LibraryKind::Prompts => {
            if let Some(entry) = config.prompts.get_mut(name) {
                entry.path = path;
            }
        }
        LibraryKind::Skills => {
            if let Some(entry) = config.skills.get_mut(name) {
                entry.path = path;
            }
        }
    }
}

/// 項目名を変更し、alias からの参照も追従させる。
pub(crate) fn rename_entry(
    config: &mut ConfigV2,
    kind: LibraryKind,
    old: &str,
    new: &str,
) -> Result<(), AppError> {
    let exists = |config: &ConfigV2, name: &str| match kind {
        LibraryKind::Prompts => config.prompts.contains_key(name),
        LibraryKind::Skills => config.skills.contains_key(name),
    };
    if !exists(config, old) {
        return Err(AppError::new(StatusCode::NOT_FOUND, "entry not found"));
    }
    if exists(config, new) {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "target name already exists",
        ));
    }
    match kind {
        LibraryKind::Prompts => {
            let value = config.prompts.remove(old).expect("checked entry");
            config.prompts.insert(new.into(), value);
        }
        LibraryKind::Skills => {
            let value = config.skills.remove(old).expect("checked entry");
            config.skills.insert(new.into(), value);
        }
    }
    for alias in config.aliases.values_mut() {
        alias_refs(alias, kind)
            .iter_mut()
            .filter(|r| r.as_str() == old)
            .for_each(|r| *r = new.into());
    }
    rewrite_toolset_refs(config, toolset_ref(kind), old, new);
    Ok(())
}

/// 項目の削除に合わせて、alias と toolset からの参照を外す。
/// 参照が残ると設定の検証で弾かれ、リンク先が消えた項目も削除できなくなる。
pub(crate) fn detach_entry_refs(config: &mut ConfigV2, kind: LibraryKind, name: &str) {
    for alias in config.aliases.values_mut() {
        alias_refs(alias, kind).retain(|r| r != name);
    }
    remove_toolset_refs(config, toolset_ref(kind), name);
}

fn alias_refs(alias: &mut Alias, kind: LibraryKind) -> &mut Vec<String> {
    match kind {
        LibraryKind::Prompts => &mut alias.prompts,
        LibraryKind::Skills => &mut alias.skills,
    }
}

fn toolset_ref(kind: LibraryKind) -> ToolsetRef {
    match kind {
        LibraryKind::Prompts => ToolsetRef::Prompt,
        LibraryKind::Skills => ToolsetRef::Skill,
    }
}

fn server_error(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::INTERNAL_SERVER_ERROR, message)
}

/// 実行時の Prompt 本文。管理型はストア、リンク型はファイルから読む。
pub(crate) async fn prompt_text(
    library: &LibraryStore,
    name: &str,
    definition: &PromptFile,
) -> Result<String, AppError> {
    match &definition.path {
        Some(path) => {
            let path = crate::linked_paths::validate(Path::new(path))?;
            tokio::fs::read_to_string(path)
                .await
                .map_err(|_| server_error("prompt read failed"))
        }
        None => library
            .get(LibraryKind::Prompts, name, "")
            .await?
            .and_then(|doc| match doc.content {
                SkillContent::Text(text) => Some(text),
                SkillContent::Binary(_) => None,
            })
            .ok_or_else(|| server_error(format!("managed prompt '{name}' has no stored content"))),
    }
}

/// alias が参照する prompt を設定順に解決する。
pub(crate) async fn resolve_prompts(
    library: &LibraryStore,
    config: &ConfigV2,
    alias: &kotoyose_domain::Alias,
) -> Result<Vec<String>, AppError> {
    let mut texts = Vec::new();
    for name in &alias.prompts {
        let definition = config
            .prompts
            .get(name)
            .ok_or_else(|| server_error("prompt not configured"))?;
        texts.push(prompt_text(library, name, definition).await?);
    }
    Ok(texts)
}

/// alias が参照する skill のファイルツリーを設定順に解決する。
///
/// 管理型はストアの全文書、リンク型はディレクトリなら中の全ファイル (読めないものは読み飛ばす)、
/// 単一ファイルならそれを `SKILL.md` とする。`SKILL.md` が無い・読めない skill は turn を失敗させる。
pub(crate) async fn resolve_skill_trees(
    library: &LibraryStore,
    config: &ConfigV2,
    alias: &kotoyose_domain::Alias,
) -> Result<Vec<SkillTree>, AppError> {
    let limits = config.skill_limits();
    let mut trees = Vec::new();
    for name in &alias.skills {
        let definition = config
            .skills
            .get(name)
            .ok_or_else(|| server_error("skill not configured"))?;
        let files = match &definition.path {
            Some(path) => {
                let path = PathBuf::from(path);
                tokio::task::spawn_blocking(move || linked_skill_files(&path, &limits))
                    .await
                    .map_err(|_| server_error("skill read failed"))??
            }
            None => {
                let files: BTreeMap<_, _> = library
                    .get_all(LibraryKind::Skills, name)
                    .await?
                    .into_iter()
                    .map(|doc| (doc.path, doc.content))
                    .collect();
                if !files.contains_key(SKILL_MAIN) {
                    return Err(server_error(format!(
                        "managed skill '{name}' has no stored SKILL.md"
                    )));
                }
                files
            }
        };
        trees.push(SkillTree {
            name: name.clone(),
            description: definition.description.clone(),
            files,
        });
    }
    Ok(trees)
}

/// リンク型 skill の実行時のファイル。`SKILL.md` は必須で、付属ファイルは symlink・`.git`・
/// 上限超過・深すぎる階層を読み飛ばし、件数と合計サイズの上限で打ち切る。
/// UTF-8 でないファイルはバイナリとして含める。
fn linked_skill_files(
    path: &Path,
    limits: &SkillLimits,
) -> Result<BTreeMap<String, SkillContent>, AppError> {
    let resolved = crate::linked_paths::validate(path)?;
    let path = resolved.as_path();
    let read_failed = || server_error("skill read failed");
    if !path.is_dir() {
        let (text, _) = read_text_file(path, limits)
            .map_err(|_| read_failed())?
            .ok_or_else(read_failed)?;
        return Ok(BTreeMap::from([(SKILL_MAIN.to_owned(), text.into())]));
    }
    let (text, _) = read_skill_text(path, SKILL_MAIN, limits)
        .map_err(|_| read_failed())?
        .ok_or_else(read_failed)?;
    let mut total = text.len();
    let mut files = BTreeMap::from([(SKILL_MAIN.to_owned(), SkillContent::Text(text))]);
    let mut skipped = 0usize;
    walk(
        path,
        "",
        0,
        &mut |relative, metadata| {
            if relative == SKILL_MAIN {
                return Ok(true);
            }
            if files.len() >= MAX_FILES_PER_ENTRY {
                skipped += 1;
                return Ok(false);
            }
            let content = (metadata.len() <= limits.file_bytes as u64
                && total as u64 + metadata.len() <= limits.skill_bytes as u64
                && validate_relative_path(relative).is_ok())
            .then(|| {
                read_skill_file(path, relative, limits)
                    .ok()
                    .flatten()
                    .map(|(content, _)| content)
            })
            .flatten();
            match content {
                Some(content) if total + content.len() <= limits.skill_bytes => {
                    total += content.len();
                    files.insert(relative.to_owned(), content);
                }
                _ => skipped += 1,
            }
            Ok(true)
        },
        false,
    )?;
    if skipped > 0 {
        tracing::warn!(
            skipped,
            "some linked skill files were not materialized (too large, or over the file or size limit)"
        );
    }
    Ok(files)
}

/// リンク先の形。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum LinkedTarget {
    File,
    Directory,
    Missing,
}

pub(crate) fn linked_target(path: &Path) -> LinkedTarget {
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => LinkedTarget::Directory,
        Ok(_) => LinkedTarget::File,
        Err(_) => LinkedTarget::Missing,
    }
}

/// 一覧用のファイル情報。
#[derive(Debug, Clone, Serialize)]
pub(crate) struct FileInfo {
    pub path: String,
    pub size: u64,
    /// UTF-8 テキストでないファイル。
    pub binary: bool,
    pub updated_at: Option<DateTime<Utc>>,
}

fn modified(metadata: &std::fs::Metadata) -> Option<DateTime<Utc>> {
    metadata.modified().ok().map(DateTime::<Utc>::from)
}

/// UTF-8 のテキストファイルを上限付きで読む。存在しなければ None。
pub(crate) fn read_text_file(
    path: &Path,
    limits: &SkillLimits,
) -> Result<Option<(String, FileInfo)>, AppError> {
    let resolved = crate::linked_paths::validate(path)?;
    let path = resolved.as_path();
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(server_error("file read failed")),
    };
    if !metadata.is_file() {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "path is not a regular file",
        ));
    }
    if metadata.len() > limits.file_bytes as u64 {
        return Err(AppError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file too large",
        ));
    }
    let bytes = std::fs::read(path).map_err(|_| server_error("file read failed"))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| AppError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "file is not UTF-8 text"))?;
    let info = FileInfo {
        path: path.to_string_lossy().into_owned(),
        size: metadata.len(),
        binary: false,
        updated_at: modified(&metadata),
    };
    Ok(Some((text, info)))
}

pub(crate) fn check_content_size(content: &str, limits: &SkillLimits) -> Result<(), AppError> {
    if content.contains('\0') {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "content must not contain NUL characters",
        ));
    }
    if content.len() > limits.file_bytes {
        return Err(AppError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file too large",
        ));
    }
    Ok(())
}

pub(crate) fn refuse_symlink(path: &Path) -> Result<Option<std::fs::Metadata>, AppError> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if kotoyose_runtime::secure_files::is_link(&m) => Err(AppError::new(
            StatusCode::CONFLICT,
            "symbolic links are not written",
        )),
        Ok(m) => Ok(Some(m)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(server_error("file inspection failed")),
    }
}

/// 同じディレクトリの一時ファイルへ書いてから rename で置き換える。対象の symlink は拒否する。
pub(crate) fn atomic_write(
    path: &Path,
    content: &str,
    limits: &SkillLimits,
) -> Result<FileInfo, AppError> {
    check_content_size(content, limits)?;
    crate::linked_paths::validate(path)?;
    let existing = refuse_symlink(path)?;
    if existing.as_ref().is_some_and(|m| !m.is_file()) {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "path is not a regular file",
        ));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !parent.is_dir() {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "parent directory not found",
        ));
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid file path"))?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        file_name.to_string_lossy(),
        uuid::Uuid::new_v4()
    ));
    let result = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o644);
        }
        let mut file = options.open(&temporary)?;
        if let Some(metadata) = &existing {
            file.set_permissions(metadata.permissions())?;
        }
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return Err(server_error("file write failed"));
    }
    let metadata = std::fs::metadata(path).map_err(|_| server_error("file write failed"))?;
    Ok(FileInfo {
        path: path.to_string_lossy().into_owned(),
        size: metadata.len(),
        binary: false,
        updated_at: modified(&metadata),
    })
}

// 設定ルートのリンクと、ルート内へ解決される主文書のリンクだけを許可する。
fn resolved_skill_file(root: &Path, relative: &str) -> Result<(PathBuf, String), AppError> {
    let root = crate::linked_paths::validate(root)?;
    if root.is_file() {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "skill root is not a directory",
        ));
    }
    let file = root.join(relative);
    let resolved = crate::linked_paths::validate(&file)?;
    if !resolved.starts_with(&root) {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "skill file resolves outside the skill root",
        ));
    }
    if relative == SKILL_MAIN
        && std::fs::symlink_metadata(&file)
            .is_ok_and(|m| kotoyose_runtime::secure_files::is_link(&m))
    {
        let relative = resolved
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        validate_relative_path(&relative)
            .map_err(|_| AppError::new(StatusCode::CONFLICT, "invalid skill main target"))?;
        return Ok((root, relative));
    }
    Ok((root, relative.to_owned()))
}

/// リンク型 skill の親ディレクトリを固定して操作する。
pub(crate) fn skill_dir_file(
    root: &Path,
    relative: &str,
    create_parents: bool,
) -> Result<kotoyose_runtime::secure_files::SecureFile, AppError> {
    validate_relative_path(relative)
        .map_err(|_| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid relative path"))?;
    let (root, relative) = resolved_skill_file(root, relative)?;
    kotoyose_runtime::secure_files::SecureFile::new(&root, &relative, create_parents).map_err(|e| {
        AppError::new(
            if e.kind() == std::io::ErrorKind::NotFound {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::CONFLICT
            },
            "skill file unavailable (links refused)",
        )
    })
}

/// skill ディレクトリのファイルを上限付きで読む。UTF-8 でないものはバイナリとして返す。
pub(crate) fn read_skill_file(
    root: &Path,
    relative: &str,
    limits: &SkillLimits,
) -> Result<Option<(SkillContent, FileInfo)>, AppError> {
    use std::io::Read;
    let file = match skill_dir_file(root, relative, false)?.open() {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(AppError::new(
                StatusCode::CONFLICT,
                "skill read failed (links refused)",
            ));
        }
    };
    let metadata = file
        .metadata()
        .map_err(|_| server_error("file read failed"))?;
    let mut bytes = Vec::new();
    file.take(limits.file_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| server_error("file read failed"))?;
    if bytes.len() > limits.file_bytes {
        return Err(AppError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file too large",
        ));
    }
    let content = SkillContent::from_bytes(bytes);
    let info = FileInfo {
        path: relative.into(),
        size: metadata.len(),
        binary: content.is_binary(),
        updated_at: modified(&metadata),
    };
    Ok(Some((content, info)))
}

/// `read_skill_file` のテキスト版。UTF-8 テキストでなければ 415 を返す。
pub(crate) fn read_skill_text(
    root: &Path,
    relative: &str,
    limits: &SkillLimits,
) -> Result<Option<(String, FileInfo)>, AppError> {
    read_skill_file(root, relative, limits)?
        .map(|(content, info)| match content {
            SkillContent::Text(text) => Ok((text, info)),
            SkillContent::Binary(_) => Err(AppError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "file is not UTF-8 text",
            )),
        })
        .transpose()
}

pub(crate) fn write_skill_file(
    root: &Path,
    relative: &str,
    content: &str,
    limits: &SkillLimits,
) -> Result<FileInfo, AppError> {
    check_content_size(content, limits)?;
    let metadata = skill_dir_file(root, relative, true)?
        .write(content.as_bytes())
        .map_err(|_| AppError::new(StatusCode::CONFLICT, "file write failed (links refused)"))?;
    Ok(FileInfo {
        path: relative.into(),
        size: metadata.len(),
        binary: false,
        updated_at: modified(&metadata),
    })
}

/// 先頭の一部だけを読んで、UTF-8 テキストに見えないファイルを判定する。一覧用の目安で、
/// 読み出し時の確定判定 (`SkillContent::from_bytes`) と食い違うのは先頭の後ろだけが不正な場合に限る。
fn looks_binary(root: &Path, relative: &str) -> bool {
    use std::io::Read;
    const SNIFF_BYTES: usize = 8192;
    let Ok(file) = skill_dir_file(root, relative, false).and_then(|file| {
        file.open()
            .map_err(|_| AppError::new(StatusCode::CONFLICT, "skill read failed"))
    }) else {
        return false;
    };
    let mut head = Vec::new();
    if file
        .take(SNIFF_BYTES as u64)
        .read_to_end(&mut head)
        .is_err()
    {
        return false;
    }
    match std::str::from_utf8(&head) {
        Ok(text) => text.contains('\0'),
        // 先頭で切った末尾の不完全な文字は不正とみなさない。
        Err(error) => error.error_len().is_some() || head.contains(&0),
    }
}

/// リンク型 skill ディレクトリのファイル一覧。symlink と `.git` は含めず、上限で打ち切る。
pub(crate) fn list_skill_dir(root: &Path) -> Result<(Vec<FileInfo>, bool), AppError> {
    crate::linked_paths::validate(root)?;
    let mut files = Vec::new();
    let mut truncated = false;
    walk(
        root,
        "",
        0,
        &mut |relative, metadata| {
            if files.len() >= MAX_FILES_PER_ENTRY {
                truncated = true;
                return Ok(false);
            }
            files.push(FileInfo {
                path: relative.to_owned(),
                size: metadata.len(),
                binary: looks_binary(root, relative),
                updated_at: modified(metadata),
            });
            Ok(true)
        },
        false,
    )?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((files, truncated))
}

// 一覧の件数計算では空ディレクトリや除外ファイルも予算を消費させ、巨大な木を走査し続けない。
const MAX_COUNT_ENTRIES: usize = MAX_FILES_PER_ENTRY * MAX_PATH_DEPTH;

pub(crate) fn count_skill_dir(root: &Path) -> Result<usize, AppError> {
    crate::linked_paths::validate(root)?;
    let mut remaining = MAX_COUNT_ENTRIES;
    let mut count = 0;
    count_directory(root, 0, &mut remaining, &mut count)?;
    Ok(count)
}

fn count_directory(
    directory: &Path,
    depth: usize,
    remaining: &mut usize,
    count: &mut usize,
) -> Result<(), AppError> {
    let entries =
        std::fs::read_dir(directory).map_err(|_| server_error("directory read failed"))?;
    for entry in entries {
        if *remaining == 0 || *count >= MAX_FILES_PER_ENTRY {
            break;
        }
        *remaining -= 1;
        let entry = entry.map_err(|_| server_error("directory read failed"))?;
        if entry.file_name() == ".git" {
            continue;
        }
        let mut metadata = entry
            .path()
            .symlink_metadata()
            .map_err(|_| server_error("directory read failed"))?;
        if depth == 0
            && entry.file_name() == SKILL_MAIN
            && kotoyose_runtime::secure_files::is_link(&metadata)
        {
            let (root, relative) = resolved_skill_file(directory, SKILL_MAIN)?;
            metadata = std::fs::metadata(root.join(relative))
                .map_err(|_| server_error("skill main read failed"))?;
        }
        if metadata.is_dir() && depth + 2 <= MAX_PATH_DEPTH {
            count_directory(&entry.path(), depth + 1, remaining, count)?;
        } else if metadata.is_file() {
            *count += 1;
        }
    }
    Ok(())
}

/// 取り込み用に skill ディレクトリの全ファイルを読む。UTF-8 でないファイルはバイナリとして取り込む。
/// 上限超過・symlink は全体を失敗にする。
pub(crate) fn collect_skill_tree(
    root: &Path,
    limits: &SkillLimits,
) -> Result<Vec<(String, SkillContent)>, AppError> {
    crate::linked_paths::validate(root)?;
    let mut files: Vec<(String, SkillContent)> = Vec::new();
    let mut total = 0usize;
    walk(
        root,
        "",
        0,
        &mut |relative, metadata| {
            if files.len() >= MAX_FILES_PER_ENTRY {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("skill has more than {MAX_FILES_PER_ENTRY} files"),
                ));
            }
            if metadata.len() > limits.file_bytes as u64 {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("file '{relative}' exceeds {} bytes", limits.file_bytes),
                ));
            }
            if total as u64 + metadata.len() > limits.skill_bytes as u64 {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("skill exceeds {} bytes in total", limits.skill_bytes),
                ));
            }
            validate_relative_path(relative).map_err(|_| {
                AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("file name '{relative}' is not supported"),
                )
            })?;
            let (content, _) = read_skill_file(root, relative, limits)?
                .ok_or_else(|| server_error("file read failed"))?;
            if relative == SKILL_MAIN && content.is_binary() {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "SKILL.md is not UTF-8 text",
                ));
            }
            total += content.len();
            files.push((relative.to_owned(), content));
            Ok(true)
        },
        true,
    )?;
    if !files.iter().any(|(path, _)| path == SKILL_MAIN) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "skill directory has no SKILL.md",
        ));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

type Visit<'a> = dyn FnMut(&str, &std::fs::Metadata) -> Result<bool, AppError> + 'a;

/// `strict` なら symlink・深すぎる階層・UTF-8 でない名前をエラーにし、そうでなければ読み飛ばす。
fn walk(
    root: &Path,
    prefix: &str,
    depth: usize,
    visit: &mut Visit<'_>,
    strict: bool,
) -> Result<bool, AppError> {
    let directory = if prefix.is_empty() {
        root.to_owned()
    } else {
        root.join(prefix)
    };
    let mut entries: Vec<_> = std::fs::read_dir(&directory)
        .map_err(|_| server_error("directory read failed"))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            if strict {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "file name is not UTF-8",
                ));
            }
            continue;
        };
        if name == ".git" {
            continue;
        }
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let mut metadata = entry
            .path()
            .symlink_metadata()
            .map_err(|_| server_error("directory read failed"))?;
        if relative == SKILL_MAIN && kotoyose_runtime::secure_files::is_link(&metadata) {
            let (resolved_root, resolved_relative) = resolved_skill_file(root, &relative)?;
            metadata = std::fs::metadata(resolved_root.join(resolved_relative))
                .map_err(|_| server_error("skill main read failed"))?;
        }
        if kotoyose_runtime::secure_files::is_link(&metadata) {
            if strict {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("'{relative}' is a symbolic link"),
                ));
            }
            continue;
        }
        if metadata.is_dir() {
            if depth + 2 > MAX_PATH_DEPTH {
                if strict {
                    return Err(AppError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "skill directory is nested too deeply",
                    ));
                }
                continue;
            }
            if !walk(root, &relative, depth + 1, visit, strict)? {
                return Ok(false);
            }
        } else if metadata.is_file() && !visit(&relative, &metadata)? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotoyose_storage::StoragePool;

    #[cfg(unix)]
    #[tokio::test]
    async fn runtime_accepts_linked_roots_and_contained_main_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("refs")).unwrap();
        std::fs::write(root.join("refs/main.md"), "main").unwrap();
        std::os::unix::fs::symlink("refs/main.md", root.join(SKILL_MAIN)).unwrap();
        let linked = dir.path().join("linked");
        std::os::unix::fs::symlink(&root, &linked).unwrap();
        let mut config = ConfigV2::default();
        config.skills.insert(
            "demo".into(),
            kotoyose_domain::SkillDef {
                path: Some(linked.to_string_lossy().into_owned()),
                ..Default::default()
            },
        );
        let alias = kotoyose_domain::Alias {
            skills: vec!["demo".into()],
            ..Default::default()
        };
        let trees = resolve_skill_trees(&LibraryStore::default(), &config, &alias)
            .await
            .unwrap();
        assert_eq!(trees[0].main_text(), "main");
        std::fs::remove_file(root.join(SKILL_MAIN)).unwrap();
        std::fs::write(dir.path().join("outside.md"), "outside").unwrap();
        std::os::unix::fs::symlink("../outside.md", root.join(SKILL_MAIN)).unwrap();
        assert!(
            resolve_skill_trees(&LibraryStore::default(), &config, &alias)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn skill_trees_resolve_from_files_directories_and_the_store() {
        use kotoyose_domain::SkillDef;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("single.md");
        std::fs::write(&file, "file skill").unwrap();
        let tree = dir.path().join("tree");
        std::fs::create_dir_all(tree.join("references")).unwrap();
        std::fs::create_dir_all(tree.join(".git")).unwrap();
        std::fs::write(tree.join("SKILL.md"), "dir skill").unwrap();
        std::fs::write(tree.join("references/a.md"), "ref").unwrap();
        std::fs::write(tree.join(".git/HEAD"), "ref: x").unwrap();
        std::fs::write(tree.join("logo.png"), [0xff, 0xfe, 0x00]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&file, tree.join("link.md")).unwrap();
        let library = LibraryStore::new(StoragePool::memory());
        library
            .put(LibraryKind::Skills, "managed", SKILL_MAIN, "stored skill")
            .await
            .unwrap();
        library
            .put(LibraryKind::Skills, "managed", "scripts/run.sh", "echo")
            .await
            .unwrap();
        library
            .put_with(
                LibraryKind::Skills,
                "managed",
                "assets/logo.png",
                &SkillContent::Binary(vec![0x89, 0xff, 0]),
                &SkillLimits::DEFAULT,
            )
            .await
            .unwrap();
        let mut config = ConfigV2::default();
        for (name, path) in [
            ("single", Some(file.to_string_lossy().into_owned())),
            ("tree", Some(tree.to_string_lossy().into_owned())),
            ("managed", None),
        ] {
            config.skills.insert(
                name.into(),
                SkillDef {
                    path,
                    description: (name == "managed").then(|| "configured".into()),
                },
            );
        }
        let alias = kotoyose_domain::Alias {
            skills: vec!["single".into(), "tree".into(), "managed".into()],
            ..Default::default()
        };
        let trees = resolve_skill_trees(&library, &config, &alias)
            .await
            .unwrap();
        let summary: Vec<_> = trees
            .iter()
            .map(|t| {
                (
                    t.name.as_str(),
                    t.main_text(),
                    t.files.keys().map(String::as_str).collect::<Vec<_>>(),
                )
            })
            .collect();
        // symlink と .git は渡さない。バイナリは含める。
        assert_eq!(
            summary,
            [
                ("single", "file skill", vec!["SKILL.md"]),
                (
                    "tree",
                    "dir skill",
                    vec!["SKILL.md", "logo.png", "references/a.md"]
                ),
                (
                    "managed",
                    "stored skill",
                    vec!["SKILL.md", "assets/logo.png", "scripts/run.sh"]
                ),
            ]
        );
        assert_eq!(
            trees[1].files["logo.png"],
            SkillContent::Binary(vec![0xff, 0xfe, 0x00])
        );
        // 実行時の展開は、バイナリを元のバイトのまま書く。
        let cache = tempfile::tempdir().unwrap();
        let prepared = kotoyose_runtime::skills::prepare(
            cache.path(),
            &trees,
            kotoyose_domain::SkillsMode::Index,
            true,
            false,
            &SkillLimits::DEFAULT,
        )
        .unwrap();
        let managed_dir = kotoyose_runtime::skills::materialize(cache.path(), &trees[2]).unwrap();
        assert_eq!(
            std::fs::read(managed_dir.join("assets/logo.png")).unwrap(),
            [0x89, 0xff, 0]
        );
        assert_eq!(prepared.blocks.len(), 1);
        let _ = kotoyose_runtime::skills::remove_cache(cache.path());
        assert_eq!(trees[2].description.as_deref(), Some("configured"));
        library
            .delete_all(LibraryKind::Skills, "managed")
            .await
            .unwrap();
        assert!(
            resolve_skill_trees(&library, &config, &alias)
                .await
                .is_err()
        );
        std::fs::remove_file(tree.join("SKILL.md")).unwrap();
        let alias = kotoyose_domain::Alias {
            skills: vec!["tree".into()],
            ..Default::default()
        };
        assert!(
            resolve_skill_trees(&library, &config, &alias)
                .await
                .is_err()
        );
    }

    #[test]
    fn directory_count_is_bounded_by_entries_files_and_depth() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..5 {
            std::fs::write(dir.path().join(format!("f{index}")), [0xff]).unwrap();
        }
        let mut remaining = 2;
        let mut count = 0;
        count_directory(dir.path(), 0, &mut remaining, &mut count).unwrap();
        assert_eq!(count, 2);
        assert_eq!(remaining, 0);
        assert_eq!(count_skill_dir(dir.path()).unwrap(), 5);
        let deep = dir.path().join("deep");
        let mut nested = deep.clone();
        for _ in 0..MAX_PATH_DEPTH {
            nested.push("nested");
        }
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("excluded"), "x").unwrap();
        assert_eq!(count_skill_dir(&deep).unwrap(), 0);
        for index in 5..MAX_FILES_PER_ENTRY + 2 {
            std::fs::write(dir.path().join(format!("f{index}")), "x").unwrap();
        }
        assert_eq!(count_skill_dir(dir.path()).unwrap(), MAX_FILES_PER_ENTRY);
    }

    #[test]
    fn skill_tree_collection_enforces_limits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("SKILL.md"), "main").unwrap();
        let mut nested = root.to_owned();
        for level in 0..MAX_PATH_DEPTH {
            nested.push(format!("d{level}"));
        }
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("deep.md"), "deep").unwrap();
        // 上限を超える階層は取り込みでは失敗、一覧では読み飛ばす。
        assert!(collect_skill_tree(root, &SkillLimits::DEFAULT).is_err());
        let (files, truncated) = list_skill_dir(root).unwrap();
        assert_eq!(files.len(), 1);
        assert!(!truncated);
        std::fs::remove_dir_all(root.join("d0")).unwrap();
        for index in 0..MAX_FILES_PER_ENTRY {
            std::fs::write(root.join(format!("f{index}.md")), "x").unwrap();
        }
        assert!(collect_skill_tree(root, &SkillLimits::DEFAULT).is_err());
        let (files, truncated) = list_skill_dir(root).unwrap();
        assert_eq!(files.len(), MAX_FILES_PER_ENTRY);
        assert!(truncated);
    }

    #[tokio::test]
    async fn linked_skills_follow_the_configured_limits_at_run_time() {
        use kotoyose_domain::SkillDef;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("SKILL.md"), "main").unwrap();
        std::fs::write(dir.path().join("big.bin"), vec![0xff; 3 * 1024 * 1024]).unwrap();
        std::fs::write(dir.path().join("small.bin"), [0xff; 10]).unwrap();
        let mut config = ConfigV2::default();
        config.skills.insert(
            "linked".into(),
            SkillDef {
                path: Some(dir.path().to_string_lossy().into_owned()),
                ..Default::default()
            },
        );
        let alias = kotoyose_domain::Alias {
            skills: vec!["linked".into()],
            ..Default::default()
        };
        let library = LibraryStore::default();
        let names = |trees: &[SkillTree]| {
            trees[0]
                .files
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(",")
        };
        let trees = resolve_skill_trees(&library, &config, &alias)
            .await
            .unwrap();
        assert_eq!(names(&trees), "SKILL.md,small.bin");
        config
            .set_skill_limits(SkillLimits {
                file_bytes: 4 * 1024 * 1024,
                skill_bytes: 16 * 1024 * 1024,
            })
            .unwrap();
        let trees = resolve_skill_trees(&library, &config, &alias)
            .await
            .unwrap();
        assert_eq!(names(&trees), "SKILL.md,big.bin,small.bin");
    }

    #[test]
    fn skill_tree_collection_keeps_binary_and_enforces_the_configured_total() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("SKILL.md"), "main").unwrap();
        std::fs::write(dir.path().join("logo.png"), [0x89, 0xff, 0]).unwrap();
        let files = collect_skill_tree(dir.path(), &SkillLimits::DEFAULT).unwrap();
        assert_eq!(
            files,
            [
                ("SKILL.md".to_owned(), SkillContent::from("main")),
                (
                    "logo.png".to_owned(),
                    SkillContent::Binary(vec![0x89, 0xff, 0])
                ),
            ]
        );
        let tight = SkillLimits {
            file_bytes: 64 * 1024,
            skill_bytes: 64 * 1024,
        };
        std::fs::write(dir.path().join("a.bin"), vec![0xff; 40_000]).unwrap();
        std::fs::write(dir.path().join("b.bin"), vec![0xff; 40_000]).unwrap();
        let error = collect_skill_tree(dir.path(), &tight).unwrap_err();
        assert!(error.detail.contains("in total"), "{}", error.detail);
    }
}
