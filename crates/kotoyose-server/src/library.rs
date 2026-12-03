//! Library (Prompt / Skill) の本文解決と、リンク型ファイルの安全な読み書き。
//!
//! 管理型 (設定に `path` がない) の本文は [`LibraryStore`] から、リンク型はファイルから読む。
//! リンク型は拒否ポリシーを適用し、解決済みルート内の許可された対象だけを原子的に置き換える。
use crate::error::AppError;
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use kotoyose_domain::{ConfigV2, PromptFile, ToolsetRef, rewrite_toolset_refs};
use kotoyose_runtime::skills::SkillTree;
use kotoyose_storage::{
    LibraryKind, LibraryStore,
    library::{
        MAX_FILE_BYTES, MAX_FILES_PER_ENTRY, MAX_PATH_DEPTH, SKILL_MAIN, validate_relative_path,
    },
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
        let refs = match kind {
            LibraryKind::Prompts => &mut alias.prompts,
            LibraryKind::Skills => &mut alias.skills,
        };
        refs.iter_mut()
            .filter(|r| r.as_str() == old)
            .for_each(|r| *r = new.into());
    }
    let toolset_kind = match kind {
        LibraryKind::Prompts => ToolsetRef::Prompt,
        LibraryKind::Skills => ToolsetRef::Skill,
    };
    rewrite_toolset_refs(config, toolset_kind, old, new);
    Ok(())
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
            .map(|doc| doc.content)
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
    let mut trees = Vec::new();
    for name in &alias.skills {
        let definition = config
            .skills
            .get(name)
            .ok_or_else(|| server_error("skill not configured"))?;
        let files = match &definition.path {
            Some(path) => {
                let path = PathBuf::from(path);
                tokio::task::spawn_blocking(move || linked_skill_files(&path))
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
/// 非 UTF-8・上限超過・深すぎる階層を読み飛ばし、件数の上限で打ち切る。
fn linked_skill_files(path: &Path) -> Result<BTreeMap<String, String>, AppError> {
    let resolved = crate::linked_paths::validate(path)?;
    let path = resolved.as_path();
    let read_failed = || server_error("skill read failed");
    if !path.is_dir() {
        let (text, _) = read_text_file(path)
            .map_err(|_| read_failed())?
            .ok_or_else(read_failed)?;
        return Ok(BTreeMap::from([(SKILL_MAIN.to_owned(), text)]));
    }
    let (text, _) = read_skill_file(path, SKILL_MAIN)
        .map_err(|_| read_failed())?
        .ok_or_else(read_failed)?;
    let mut files = BTreeMap::from([(SKILL_MAIN.to_owned(), text)]);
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
            let text = (metadata.len() <= MAX_FILE_BYTES as u64
                && validate_relative_path(relative).is_ok())
            .then(|| {
                read_skill_file(path, relative)
                    .ok()
                    .flatten()
                    .map(|(text, _)| text)
            })
            .flatten();
            match text {
                Some(text) => {
                    files.insert(relative.to_owned(), text);
                }
                None => skipped += 1,
            }
            Ok(true)
        },
        false,
    )?;
    if skipped > 0 {
        tracing::warn!(
            skipped,
            "some linked skill files were not materialized (binary, too large, or over the file limit)"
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
    pub updated_at: Option<DateTime<Utc>>,
}

fn modified(metadata: &std::fs::Metadata) -> Option<DateTime<Utc>> {
    metadata.modified().ok().map(DateTime::<Utc>::from)
}

/// UTF-8 のテキストファイルを上限付きで読む。存在しなければ None。
pub(crate) fn read_text_file(path: &Path) -> Result<Option<(String, FileInfo)>, AppError> {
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
    if metadata.len() > MAX_FILE_BYTES as u64 {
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
        updated_at: modified(&metadata),
    };
    Ok(Some((text, info)))
}

pub(crate) fn check_content_size(content: &str) -> Result<(), AppError> {
    if content.contains('\0') {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "content must not contain NUL characters",
        ));
    }
    if content.len() > MAX_FILE_BYTES {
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
pub(crate) fn atomic_write(path: &Path, content: &str) -> Result<FileInfo, AppError> {
    check_content_size(content)?;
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

pub(crate) fn read_skill_file(
    root: &Path,
    relative: &str,
) -> Result<Option<(String, FileInfo)>, AppError> {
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
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| server_error("file read failed"))?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(AppError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file too large",
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| AppError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "file is not UTF-8 text"))?;
    Ok(Some((
        text,
        FileInfo {
            path: relative.into(),
            size: metadata.len(),
            updated_at: modified(&metadata),
        },
    )))
}

pub(crate) fn write_skill_file(
    root: &Path,
    relative: &str,
    content: &str,
) -> Result<FileInfo, AppError> {
    check_content_size(content)?;
    let metadata = skill_dir_file(root, relative, true)?
        .write(content.as_bytes())
        .map_err(|_| AppError::new(StatusCode::CONFLICT, "file write failed (links refused)"))?;
    Ok(FileInfo {
        path: relative.into(),
        size: metadata.len(),
        updated_at: modified(&metadata),
    })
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

/// 取り込み用に skill ディレクトリの全ファイルを読む。上限超過・symlink・非 UTF-8 は全体を失敗にする。
pub(crate) fn collect_skill_tree(root: &Path) -> Result<Vec<(String, String)>, AppError> {
    crate::linked_paths::validate(root)?;
    let mut files = Vec::new();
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
            if metadata.len() > MAX_FILE_BYTES as u64 {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("file '{relative}' exceeds {MAX_FILE_BYTES} bytes"),
                ));
            }
            validate_relative_path(relative).map_err(|_| {
                AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("file name '{relative}' is not supported"),
                )
            })?;
            let (text, _) = read_skill_file(root, relative)
                .map_err(|error| {
                    if error.status == StatusCode::UNSUPPORTED_MEDIA_TYPE {
                        AppError::new(StatusCode::UNPROCESSABLE_ENTITY, error.detail)
                    } else {
                        error
                    }
                })?
                .ok_or_else(|| server_error("file read failed"))?;
            files.push((relative.to_owned(), text));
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
        // バイナリ・symlink・.git は渡さない。
        assert_eq!(
            summary,
            [
                ("single", "file skill", vec!["SKILL.md"]),
                ("tree", "dir skill", vec!["SKILL.md", "references/a.md"]),
                (
                    "managed",
                    "stored skill",
                    vec!["SKILL.md", "scripts/run.sh"]
                ),
            ]
        );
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
        assert!(collect_skill_tree(root).is_err());
        let (files, truncated) = list_skill_dir(root).unwrap();
        assert_eq!(files.len(), 1);
        assert!(!truncated);
        std::fs::remove_dir_all(root.join("d0")).unwrap();
        for index in 0..MAX_FILES_PER_ENTRY {
            std::fs::write(root.join(format!("f{index}.md")), "x").unwrap();
        }
        assert!(collect_skill_tree(root).is_err());
        let (files, truncated) = list_skill_dir(root).unwrap();
        assert_eq!(files.len(), MAX_FILES_PER_ENTRY);
        assert!(truncated);
    }
}
