//! Skill ツリーの展開とシステムプロンプトへの注入。
//!
//! skill のファイルツリーを Kotoyose のデータ領域 (`<root>/<content-hash>/<skill>/`) へ読み取り専用で
//! 展開し、index (名前・説明・`SKILL.md` のパス) または inline (`SKILL.md` 本文) の形で
//! システムプロンプトに渡す。展開先は内容のハッシュで決まるため、同じ内容の turn は同じ
//! ディレクトリを再利用する。CLI の自動探索パスや作業ディレクトリには書き込まない。
//!
//! Host と Child の両方が同じ処理を使う。Child が受け取ったツリーは信頼せず、ここで再検証する。
use kotoyose_domain::{SkillContent, SkillLimits, SkillsMode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// Skill の主文書。
pub const SKILL_MAIN: &str = "SKILL.md";
/// 1 ファイルの既定の上限 (バイト)。設定 `skill_limits` で変えられる。Library ストアと同じ値。
pub const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
/// 1 つの skill が持てるファイル数の上限。Library ストアと同じ値。
pub const MAX_FILES: usize = 256;
/// 相対パスの最大階層数。Library ストアと同じ値。
pub const MAX_PATH_DEPTH: usize = 8;
/// 相対パスの最大長 (バイト)。Library ストアと同じ値。
pub const MAX_PATH_BYTES: usize = 512;
/// これより長く使われていないキャッシュ項目は GC で消す。
pub const CACHE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// 隔離実行で skill ディレクトリを公開する sandbox 内のパス。`<dir>/<skill>` に読み取り専用で bind する。
pub const SANDBOX_SKILLS_DIR: &str = "/run/kotoyose/skills";
/// index 方式の見出しと案内文。
pub const INDEX_HEADER: &str = "# Skills\nThe following skills are available. Read a skill's SKILL.md before using it; read files under its directory only when needed.";

const LAST_USED: &str = ".last-used";
const GC_MARKER: &str = ".gc";
/// 転送途中のファイルを置く、キャッシュ直下のディレクトリ名。完成したツリーはここには置かない。
pub const INCOMING_DIR: &str = ".incoming";
const STAGING_PREFIX: &str = ".tmp-";
const GC_INTERVAL: Duration = Duration::from_secs(60 * 60);
const STAGING_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const DESCRIPTION_MAX_CHARS: usize = 200;

/// 1 つの skill の全ファイル。`files` のキーは `/` 区切りの相対パスで、`SKILL.md` を必ず含む。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillTree {
    pub name: String,
    /// 設定上の説明。あれば `SKILL.md` の frontmatter より優先する。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub files: BTreeMap<String, SkillContent>,
}

/// 展開・検証の失敗。パスや本文は含めない。
#[derive(Debug, thiserror::Error)]
pub enum SkillError {
    #[error("invalid skill: {0}")]
    Invalid(String),
    #[error("skill cache I/O failed")]
    Io(#[from] std::io::Error),
}

/// 隔離実行で sandbox に公開する読み取り専用ディレクトリ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyMount {
    pub source: PathBuf,
    pub target: PathBuf,
}

/// システムプロンプトの skill 部分と、隔離実行で必要な bind。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreparedSkills {
    /// システムプロンプトへ順に追加する段落。
    pub blocks: Vec<String>,
    pub mounts: Vec<ReadOnlyMount>,
}

impl SkillTree {
    /// `SKILL.md` の本文。検証済みのツリーでは常に存在する。
    pub fn main_text(&self) -> &str {
        self.files
            .get(SKILL_MAIN)
            .and_then(SkillContent::as_text)
            .unwrap_or_default()
    }

    /// 名前・パス・件数・サイズを検証する。`SKILL.md` は UTF-8 テキストでなければならない。
    pub fn validate(&self, limits: &SkillLimits) -> Result<(), SkillError> {
        if !valid_skill_name(&self.name) {
            return Err(SkillError::Invalid("invalid skill name".into()));
        }
        if !self.files.contains_key(SKILL_MAIN) {
            return Err(SkillError::Invalid(format!(
                "'{}' has no SKILL.md",
                self.name
            )));
        }
        if self
            .files
            .get(SKILL_MAIN)
            .is_none_or(SkillContent::is_binary)
        {
            return Err(SkillError::Invalid(format!(
                "'{}' has a SKILL.md that is not UTF-8 text",
                self.name
            )));
        }
        if self.files.len() > MAX_FILES {
            return Err(SkillError::Invalid(format!(
                "'{}' has more than {MAX_FILES} files",
                self.name
            )));
        }
        for (path, content) in &self.files {
            if !valid_relative_path(path) {
                return Err(SkillError::Invalid(format!(
                    "'{}' has an invalid file path",
                    self.name
                )));
            }
            if content.len() > limits.file_bytes {
                return Err(SkillError::Invalid(format!(
                    "'{}' has a file larger than {} bytes",
                    self.name, limits.file_bytes
                )));
            }
        }
        let total: usize = self.files.values().map(SkillContent::len).sum();
        if total > limits.skill_bytes {
            return Err(SkillError::Invalid(format!(
                "'{}' is larger than {} bytes in total",
                self.name, limits.skill_bytes
            )));
        }
        // ファイルとディレクトリが同じ名前を取り合うツリー (`a` と `a/b`) は展開できない。
        for path in self.files.keys() {
            let segments: Vec<_> = path.split('/').collect();
            if (1..segments.len()).any(|end| self.files.contains_key(&segments[..end].join("/"))) {
                return Err(SkillError::Invalid(format!(
                    "'{}' has a file that is also a directory",
                    self.name
                )));
            }
        }
        Ok(())
    }

    /// パス順の (パス, 本文) から求める SHA-256 (先頭 32 桁)。名前と説明は含めない。
    pub fn content_hash(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"kotoyose-skill-tree/1\0");
        for (path, content) in &self.files {
            hasher.update((path.len() as u64).to_be_bytes());
            hasher.update(path.as_bytes());
            hasher.update((content.len() as u64).to_be_bytes());
            hasher.update(content.as_bytes());
        }
        hex::encode(hasher.finalize())[..32].to_owned()
    }

    /// index に載せる 1 行の説明。設定の説明、frontmatter の `description`、本文の最初の行の順に使う。
    pub fn description(&self) -> String {
        if let Some(text) = self
            .description
            .as_deref()
            .map(one_line)
            .filter(|t| !t.is_empty())
        {
            return text;
        }
        let main = self.main_text();
        if let Some(text) = frontmatter_description(main) {
            return text;
        }
        split_frontmatter(main)
            .1
            .lines()
            .map(|line| one_line(line.trim().trim_start_matches('#')))
            .find(|line| !line.is_empty())
            .unwrap_or_default()
    }
}

/// 設定の slug と同じ規則 (英数字と `-` `_` `.`、`..` を含まない)。
pub fn valid_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && !name.contains("..")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

/// `/` 区切りの安全な相対パス。絶対パス・`..`・`.`・空の区切り・`\`・`:`・制御文字・前後空白を拒否する。
pub fn valid_relative_path(path: &str) -> bool {
    if path.is_empty() || path.len() > MAX_PATH_BYTES || path.starts_with('/') {
        return false;
    }
    if path
        .chars()
        .any(|c| c == '\\' || c == ':' || c.is_control())
    {
        return false;
    }
    let segments: Vec<_> = path.split('/').collect();
    segments.len() <= MAX_PATH_DEPTH
        && segments
            .iter()
            .all(|s| !s.is_empty() && *s != "." && *s != ".." && s.trim() == *s)
}

/// 先頭の `---` で囲まれた YAML frontmatter と、その後の本文に分ける。
fn split_frontmatter(text: &str) -> (Option<&str>, &str) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return (None, text);
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return (Some(&rest[..offset]), &rest[offset + line.len()..]);
        }
        offset += line.len();
    }
    (None, text)
}

/// `SKILL.md` の frontmatter にある `description`。無い・解析できない場合は None。
pub fn frontmatter_description(text: &str) -> Option<String> {
    let yaml = split_frontmatter(text).0?;
    let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).ok()?;
    let text = one_line(value.get("description")?.as_str()?);
    (!text.is_empty()).then_some(text)
}

fn one_line(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= DESCRIPTION_MAX_CHARS {
        return text;
    }
    let mut short: String = text.chars().take(DESCRIPTION_MAX_CHARS - 1).collect();
    short.push('…');
    short
}

/// skill のツリーを `<root>/<hash>/<name>/` へ展開し、そのパスを返す。
///
/// 既に同じ内容が展開済みならそれを再利用する。新規の展開は一時ディレクトリへ書いてから
/// rename で置き換え、ファイルは 0444、ディレクトリは 0555 (Windows はファイルの読み取り専用属性) にする。
/// ルート、hash ディレクトリ、利用時刻マーカーの symlink は拒否する。
/// 展開済みツリーの不整合 (symlink を含む) は辿らず隔離し、再生成する。
/// 構造の安全性は `SkillLimits::CEILING` で検証する。設定した上限は `prepare` が適用する。
pub fn materialize(root: &Path, tree: &SkillTree) -> Result<PathBuf, SkillError> {
    tree.validate(&SkillLimits::CEILING)?;
    if std::fs::symlink_metadata(root).is_ok_and(|m| crate::secure_files::is_link(&m)) {
        return Err(SkillError::Invalid("skill cache root is a link".into()));
    }
    std::fs::create_dir_all(root)?;
    let bucket = root.join(tree.content_hash());
    match std::fs::symlink_metadata(&bucket) {
        Ok(m) if m.is_dir() && !crate::secure_files::is_link(&m) => {}
        Ok(_) => {
            return Err(SkillError::Invalid(
                "skill cache entry is not a directory".into(),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::create_dir(&bucket) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(error) => return Err(error.into()),
    }
    let target = bucket.join(&tree.name);
    match existing_entry(&target, tree) {
        Ok(true) => {
            touch(&bucket.join(LAST_USED))?;
            return Ok(target);
        }
        Ok(false) => {}
        Err(SkillError::Invalid(_)) => {
            let quarantine = root.join(format!(".quarantine-{}", uuid::Uuid::new_v4()));
            // 親を変えるディレクトリ rename は source の `..` 更新にも書き込み権限が要る。
            if std::fs::symlink_metadata(&target)
                .is_ok_and(|m| m.is_dir() && !crate::secure_files::is_link(&m))
            {
                set_writable(&target, true)?;
            }
            std::fs::rename(&target, &quarantine)?;
            let _ = remove_tree(&quarantine);
        }
        Err(error) => return Err(error),
    }
    let staging = bucket.join(format!("{STAGING_PREFIX}{}", uuid::Uuid::new_v4()));
    let written = write_tree(&staging, tree);
    let result = written.and_then(|()| {
        std::fs::rename(&staging, &target).or_else(|error| {
            // 同じ内容を別の turn が先に展開した場合はそれを使う。
            if existing_entry(&target, tree).unwrap_or(false) {
                Ok(())
            } else {
                Err(SkillError::Io(error))
            }
        })
    });
    if result.is_err() || staging.exists() {
        let _ = remove_tree(&staging);
    }
    result?;
    if !existing_entry(&target, tree)? {
        return Err(SkillError::Invalid("skill cache entry disappeared".into()));
    }
    touch(&bucket.join(LAST_USED))?;
    Ok(target)
}

/// 展開済みの項目なら true。symlink やファイルは不正なキャッシュとして拒否する。
fn existing_entry(target: &Path, tree: &SkillTree) -> Result<bool, SkillError> {
    match std::fs::symlink_metadata(target) {
        Ok(m) if m.is_dir() && !crate::secure_files::is_link(&m) => {}
        Ok(_) => {
            return Err(SkillError::Invalid(
                "skill cache entry is not a directory".into(),
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    }
    fn verify(
        root: &Path,
        directory: &Path,
        tree: &SkillTree,
        seen: &mut usize,
    ) -> Result<(), SkillError> {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if crate::secure_files::is_link(&metadata) {
                return Err(SkillError::Invalid("skill cache contains a link".into()));
            }
            if metadata.is_dir()
                && tree
                    .files
                    .keys()
                    .any(|p| p.starts_with(&format!("{relative}/")))
            {
                verify(root, &path, tree, seen)?;
            } else if metadata.is_file()
                && tree.files.get(&relative).is_some_and(|expected| {
                    metadata.len() == expected.len() as u64
                        && std::fs::read(&path).is_ok_and(|actual| actual == expected.as_bytes())
                })
            {
                *seen += 1;
            } else {
                return Err(SkillError::Invalid("skill cache contents mismatch".into()));
            }
        }
        Ok(())
    }
    let mut seen = 0;
    verify(target, target, tree, &mut seen)?;
    if seen != tree.files.len() {
        return Err(SkillError::Invalid(
            "skill cache entry is incomplete".into(),
        ));
    }
    Ok(true)
}

fn touch(path: &Path) -> Result<(), SkillError> {
    if std::fs::symlink_metadata(path)
        .is_ok_and(|m| !m.is_file() || crate::secure_files::is_link(&m))
    {
        return Err(SkillError::Invalid(
            "skill cache marker is not a regular file".into(),
        ));
    }
    std::fs::write(path, b"")?;
    Ok(())
}

fn write_tree(staging: &Path, tree: &SkillTree) -> Result<(), SkillError> {
    use std::io::Write;
    std::fs::create_dir(staging)?;
    let mut directories = vec![staging.to_owned()];
    for (relative, content) in &tree.files {
        let mut path = staging.to_owned();
        let segments: Vec<_> = relative.split('/').collect();
        for segment in &segments[..segments.len() - 1] {
            path.push(segment);
            if !path.is_dir() {
                std::fs::create_dir(&path)?;
                directories.push(path.clone());
            }
        }
        path.push(segments[segments.len() - 1]);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        set_read_only(&path, false)?;
    }
    // 子から順に閉じる。ルートは同じ親の中で rename するため 0555 のままでよい。
    directories.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for directory in directories {
        set_read_only(&directory, true)?;
    }
    Ok(())
}

#[cfg(unix)]
fn set_read_only(path: &Path, directory: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(if directory { 0o555 } else { 0o444 }),
    )
}

#[cfg(not(unix))]
fn set_read_only(path: &Path, directory: bool) -> std::io::Result<()> {
    // Windows のディレクトリの読み取り専用属性は書き込みを防がないため、ファイルだけに付ける。
    if directory {
        return Ok(());
    }
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions)
}

#[cfg(unix)]
fn set_writable(path: &Path, directory: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(if directory { 0o700 } else { 0o600 }),
    )
}

#[cfg(not(unix))]
fn set_writable(path: &Path, _directory: bool) -> std::io::Result<()> {
    let mut permissions = std::fs::metadata(path)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(path, permissions)
}

/// 読み取り専用の展開を消す。symlink は辿らずリンク自体を消す。
fn remove_tree(path: &Path) -> std::io::Result<()> {
    fn unlock(path: &Path) -> std::io::Result<()> {
        let metadata = std::fs::symlink_metadata(path)?;
        if crate::secure_files::is_link(&metadata) {
            return Ok(());
        }
        if metadata.is_dir() {
            set_writable(path, true)?;
            for entry in std::fs::read_dir(path)? {
                unlock(&entry?.path())?;
            }
        } else {
            set_writable(path, false)?;
        }
        Ok(())
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if crate::secure_files::is_link(&m) || !m.is_dir() => std::fs::remove_file(path),
        Ok(_) => {
            unlock(path)?;
            std::fs::remove_dir_all(path)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// キャッシュ全体 (または 1 項目) を消す。読み取り専用の展開も消せる。テストや保守用。
pub fn remove_cache(root: &Path) -> std::io::Result<()> {
    remove_tree(root)
}

fn age(path: &Path, now: SystemTime) -> Option<Duration> {
    let modified = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
    Some(now.duration_since(modified).unwrap_or_default())
}

/// `max_age` より長く使われていない項目と、取り残された一時ディレクトリを消す。消した項目数を返す。
pub fn gc(root: &Path, max_age: Duration) -> usize {
    if !cache_root_is_directory(root) {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let now = SystemTime::now();
    remove_stale_incoming(root, now);
    let mut removed = 0;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() != 32
            || !name
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !metadata.is_dir()
            || crate::secure_files::is_link(&metadata)
        {
            continue;
        }
        let last_used = age(&path.join(LAST_USED), now).or_else(|| age(&path, now));
        if last_used.is_some_and(|age| age >= max_age) {
            if remove_tree(&path).is_ok() {
                removed += 1;
            }
            continue;
        }
        // 中断した展開の一時ディレクトリ。
        for staging in std::fs::read_dir(&path).into_iter().flatten().flatten() {
            if staging
                .file_name()
                .to_string_lossy()
                .starts_with(STAGING_PREFIX)
                && age(&staging.path(), now).is_some_and(|age| age > STAGING_MAX_AGE)
            {
                let _ = remove_tree(&staging.path());
            }
        }
    }
    removed
}

/// 中断した転送の一時ファイルのうち、古いものを消す。
fn remove_stale_incoming(root: &Path, now: SystemTime) {
    let dir = root.join(INCOMING_DIR);
    if !cache_root_is_directory(&dir) {
        return;
    }
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if age(&entry.path(), now).is_some_and(|age| age > STAGING_MAX_AGE) {
            let _ = remove_tree(&entry.path());
        }
    }
}

fn bucket_dir(root: &Path, digest: &str) -> Option<PathBuf> {
    if digest.len() != 32
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || !cache_root_is_directory(root)
    {
        return None;
    }
    let bucket = root.join(digest);
    std::fs::symlink_metadata(&bucket)
        .is_ok_and(|m| m.is_dir() && !crate::secure_files::is_link(&m))
        .then_some(bucket)
}

/// 展開済みの skill 名のディレクトリ (`<root>/<digest>/<name>`)。無ければ空。
fn cached_names(bucket: &Path) -> Vec<String> {
    std::fs::read_dir(bucket)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            !name.starts_with('.')
                && std::fs::symlink_metadata(e.path())
                    .is_ok_and(|m| m.is_dir() && !crate::secure_files::is_link(&m))
        })
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

/// そのダイジェストの skill が展開済みなら true。あれば利用時刻を更新し、GC に消されにくくする。
pub fn is_cached(root: &Path, digest: &str) -> bool {
    let Some(bucket) = bucket_dir(root, digest) else {
        return false;
    };
    if cached_names(&bucket).is_empty() {
        return false;
    }
    touch(&bucket.join(LAST_USED)).is_ok()
}

/// 展開済みの skill を読み、ダイジェストと構造を再検証してツリーに戻す。
///
/// 同じ内容を別の名前で展開済みなら、その内容を読んで `name` でも展開する。
/// 読む量は `SkillLimits::CEILING` で抑え、symlink は拒否する。
pub fn load_cached(
    root: &Path,
    digest: &str,
    name: &str,
    description: Option<String>,
) -> Result<SkillTree, SkillError> {
    let missing = || SkillError::Invalid("skill is not in the cache".into());
    let bucket = bucket_dir(root, digest).ok_or_else(missing)?;
    if !valid_skill_name(name) {
        return Err(SkillError::Invalid("invalid skill name".into()));
    }
    let names = cached_names(&bucket);
    let (source, same_name) = if names.iter().any(|n| n == name) {
        (name.to_owned(), true)
    } else {
        (names.into_iter().min().ok_or_else(missing)?, false)
    };
    let mut files = BTreeMap::new();
    let mut total = 0usize;
    read_tree_dir(
        &bucket.join(&source),
        &bucket.join(&source),
        &mut files,
        &mut total,
    )?;
    let tree = SkillTree {
        name: name.to_owned(),
        description,
        files,
    };
    tree.validate(&SkillLimits::CEILING)?;
    if tree.content_hash() != digest {
        return Err(SkillError::Invalid(
            "cached skill does not match its digest".into(),
        ));
    }
    if same_name {
        touch(&bucket.join(LAST_USED))?;
    } else {
        materialize(root, &tree)?;
    }
    Ok(tree)
}

fn read_tree_dir(
    base: &Path,
    directory: &Path,
    files: &mut BTreeMap<String, SkillContent>,
    total: &mut usize,
) -> Result<(), SkillError> {
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        let metadata = std::fs::symlink_metadata(&path)?;
        if crate::secure_files::is_link(&metadata) {
            return Err(SkillError::Invalid("skill cache contains a link".into()));
        }
        if metadata.is_dir() {
            read_tree_dir(base, &path, files, total)?;
        } else if metadata.is_file() {
            let size = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
            *total = total.saturating_add(size);
            if files.len() >= MAX_FILES
                || size > SkillLimits::CEILING.file_bytes
                || *total > SkillLimits::CEILING.skill_bytes
            {
                return Err(SkillError::Invalid("cached skill is too large".into()));
            }
            let relative = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            files.insert(relative, SkillContent::from_bytes(std::fs::read(&path)?));
        } else {
            return Err(SkillError::Invalid(
                "skill cache contains a special file".into(),
            ));
        }
    }
    Ok(())
}

fn tree_size(path: &Path) -> u64 {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if metadata.is_dir() && !crate::secure_files::is_link(&metadata) {
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| tree_size(&e.path()))
            .sum()
    } else {
        metadata.len()
    }
}

/// 展開済みの合計が `max_bytes` を超える間、利用時刻の古い項目から消す。`keep` のダイジェストは消さない。
/// 消した項目数を返す。
pub fn enforce_cache_cap(root: &Path, max_bytes: u64, keep: &[&str]) -> usize {
    if !cache_root_is_directory(root) {
        return 0;
    }
    let now = SystemTime::now();
    let mut entries: Vec<(Duration, PathBuf, u64, bool)> = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if bucket_dir(root, &name).is_none() {
            continue;
        }
        let used = age(&path.join(LAST_USED), now)
            .or_else(|| age(&path, now))
            .unwrap_or_default();
        entries.push((
            used,
            path,
            tree_size(&entry.path()),
            keep.contains(&name.as_str()),
        ));
    }
    let mut total: u64 = entries.iter().map(|e| e.2).sum();
    // 長く使われていない項目 (age が大きい) から消す。
    entries.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut removed = 0;
    for (_, path, size, keep) in entries {
        if total <= max_bytes {
            break;
        }
        if !keep && remove_tree(&path).is_ok() {
            total = total.saturating_sub(size);
            removed += 1;
        }
    }
    removed
}

fn cache_root_is_directory(root: &Path) -> bool {
    std::fs::symlink_metadata(root).is_ok_and(|m| m.is_dir() && !crate::secure_files::is_link(&m))
}

/// 前回から 1 時間以上たっていれば GC する。走査は root 直下と各項目の直下だけで軽い。
pub fn gc_if_due(root: &Path) -> usize {
    if !cache_root_is_directory(root) {
        return 0;
    }
    let marker = root.join(GC_MARKER);
    if age(&marker, SystemTime::now()).is_some_and(|age| age < GC_INTERVAL) {
        return 0;
    }
    if !root.is_dir() || touch(&marker).is_err() {
        return 0;
    }
    gc(root, CACHE_MAX_AGE)
}

/// skill をシステムプロンプトの段落にする。
///
/// `file_access` が偽 (ファイルを読めない driver) なら展開せず、`SKILL.md` 本文だけを inline で渡す。
/// `sandbox` が真なら、プロンプトには sandbox 内のパスを書き、対応する bind を返す。
/// `limits` を超えるツリーはエラーにする。
pub fn prepare(
    root: &Path,
    trees: &[SkillTree],
    mode: SkillsMode,
    file_access: bool,
    sandbox: bool,
    limits: &SkillLimits,
) -> Result<PreparedSkills, SkillError> {
    let mut prepared = PreparedSkills::default();
    let mut placed = Vec::with_capacity(trees.len());
    for tree in trees {
        tree.validate(limits)?;
        let directory = if file_access {
            let source = materialize(root, tree)?;
            Some(if sandbox {
                let target = Path::new(SANDBOX_SKILLS_DIR).join(&tree.name);
                prepared.mounts.push(ReadOnlyMount {
                    source,
                    target: target.clone(),
                });
                target
            } else {
                source
            })
        } else {
            None
        };
        placed.push((tree, directory));
    }
    prepared.blocks = prompt_blocks(placed, mode);
    Ok(prepared)
}

/// 展開せずに、prompt へ入る段落の見込みを作る (Child へ送る skill の大きさの見積もり用)。
/// 展開先は Child 側で決まるため、`skills/<name>` を仮の場所として使う。
pub fn estimated_blocks(trees: &[SkillTree], mode: SkillsMode, file_access: bool) -> Vec<String> {
    prompt_blocks(
        trees.iter().map(|tree| {
            let directory = file_access.then(|| Path::new("skills").join(&tree.name));
            (tree, directory)
        }),
        mode,
    )
}

fn prompt_blocks<'a>(
    placed: impl IntoIterator<Item = (&'a SkillTree, Option<PathBuf>)>,
    mode: SkillsMode,
) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut index = Vec::new();
    for (tree, directory) in placed {
        match (mode, directory) {
            (SkillsMode::Index, Some(directory)) => {
                let description = tree.description();
                let main = directory.join(SKILL_MAIN);
                index.push(if description.is_empty() {
                    format!("- {}: {}", tree.name, main.display())
                } else {
                    format!("- {}: {description} — {}", tree.name, main.display())
                });
            }
            (_, directory) => blocks.push(inline_block(
                &tree.name,
                tree.main_text(),
                directory.filter(|_| tree.files.len() > 1).as_deref(),
            )),
        }
    }
    if !index.is_empty() {
        blocks.push(format!("{INDEX_HEADER}\n{}", index.join("\n")));
    }
    blocks
}

/// 従来の inline 形式。付属ファイルがあれば展開先を 1 行添える。
pub fn inline_block(name: &str, text: &str, directory: Option<&Path>) -> String {
    let mut block = format!("# Skill: {name}\n\n{text}");
    if let Some(directory) = directory {
        block.push_str(&format!(
            "\n\nFiles referenced by this skill are under {}; read them only when needed.",
            directory.display()
        ));
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 読み取り専用の展開は TempDir の削除で消えないため、先に書き込み可能にして消す。
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = remove_cache(&self.0);
        }
    }

    fn tree(name: &str, files: &[(&str, &str)]) -> SkillTree {
        SkillTree {
            name: name.into(),
            description: None,
            files: files
                .iter()
                .map(|(p, c)| ((*p).to_owned(), (*c).into()))
                .collect(),
        }
    }

    #[test]
    fn estimated_blocks_match_the_shape_of_prepared_blocks() {
        let trees = [
            tree("a", &[("SKILL.md", "---\ndescription: does a\n---\nmain")]),
            tree("b", &[("SKILL.md", "body b"), ("x.md", "x")]),
        ];
        let index = estimated_blocks(&trees, SkillsMode::Index, true);
        assert_eq!(index.len(), 1);
        assert!(index[0].contains("- a: does a — skills/a/SKILL.md"));
        let inline = estimated_blocks(&trees, SkillsMode::Inline, false);
        assert_eq!(inline.len(), 2);
        assert!(inline[1].starts_with("# Skill: b\n\nbody b"));
        assert!(!inline[1].contains("Files referenced"));
    }

    #[test]
    fn hash_is_stable_and_depends_only_on_files() {
        let a = tree("a", &[("SKILL.md", "main"), ("references/x.md", "x")]);
        let mut b = tree("b", &[("references/x.md", "x"), ("SKILL.md", "main")]);
        b.description = Some("ignored".into());
        assert_eq!(a.content_hash(), b.content_hash());
        assert_eq!(a.content_hash().len(), 32);
        // 区切りの位置が違えば別の内容。
        let c = tree("a", &[("SKILL.md", "mainreferences/x.md"), ("x", "")]);
        assert_ne!(a.content_hash(), c.content_hash());
        assert_ne!(
            a.content_hash(),
            tree("a", &[("SKILL.md", "main2"), ("references/x.md", "x")]).content_hash()
        );
    }

    #[test]
    fn validation_rejects_unsafe_trees() {
        let limits = SkillLimits::DEFAULT;
        assert!(tree("ok", &[("SKILL.md", "")]).validate(&limits).is_ok());
        for bad in [
            tree("../x", &[("SKILL.md", "")]),
            tree("a/b", &[("SKILL.md", "")]),
            tree("ok", &[("README.md", "")]),
            tree("ok", &[("SKILL.md", ""), ("../escape", "")]),
            tree("ok", &[("SKILL.md", ""), ("/abs", "")]),
            tree("ok", &[("SKILL.md", ""), ("a\\b", "")]),
            tree("ok", &[("SKILL.md", ""), ("c:x", "")]),
            tree("ok", &[("SKILL.md", ""), ("a/./b", "")]),
            tree("ok", &[("SKILL.md", ""), ("a", ""), ("a/b", "")]),
        ] {
            assert!(bad.validate(&limits).is_err(), "{bad:?}");
        }
        let big = "x".repeat(MAX_FILE_BYTES + 1);
        assert!(tree("ok", &[("SKILL.md", &big)]).validate(&limits).is_err());
    }

    #[test]
    fn descriptions_prefer_config_then_frontmatter_then_first_line() {
        let main = "---\nname: demo\ndescription: >\n  Reviews pull\n  requests\n---\n# Demo\nbody";
        let mut t = tree("demo", &[("SKILL.md", main)]);
        assert_eq!(t.description(), "Reviews pull requests");
        t.description = Some("  From config ".into());
        assert_eq!(t.description(), "From config");
        let t = tree(
            "demo",
            &[("SKILL.md", "---\nname: demo\n---\n\n# Heading line\nbody")],
        );
        assert_eq!(t.description(), "Heading line");
        let t = tree(
            "demo",
            &[(
                "SKILL.md",
                "\u{feff}---\r\ndescription: crlf\r\n---\r\nbody",
            )],
        );
        assert_eq!(t.description(), "crlf");
        // 閉じない frontmatter は本文として扱う。
        let t = tree("demo", &[("SKILL.md", "---\ndescription: open")]);
        assert_eq!(t.description(), "---");
        let long = "y".repeat(400);
        let t = tree("demo", &[("SKILL.md", &long)]);
        assert_eq!(t.description().chars().count(), DESCRIPTION_MAX_CHARS);
        assert_eq!(frontmatter_description("description: no fence"), None);
    }

    #[test]
    fn materialize_is_atomic_read_only_and_reused() {
        let root = tempfile::tempdir().unwrap();
        let _cleanup = Cleanup(root.path().to_owned());
        let t = tree(
            "demo",
            &[("SKILL.md", "main"), ("references/a/b.md", "deep")],
        );
        let first = materialize(root.path(), &t).unwrap();
        assert_eq!(first, root.path().join(t.content_hash()).join("demo"));
        assert_eq!(
            std::fs::read_to_string(first.join("SKILL.md")).unwrap(),
            "main"
        );
        assert_eq!(
            std::fs::read_to_string(first.join("references/a/b.md")).unwrap(),
            "deep"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&first.join("SKILL.md")), 0o444);
            assert_eq!(mode(&first.join("references/a/b.md")), 0o444);
            assert_eq!(mode(&first), 0o555);
            assert_eq!(mode(&first.join("references/a")), 0o555);
        }
        #[cfg(not(unix))]
        assert!(
            std::fs::metadata(first.join("SKILL.md"))
                .unwrap()
                .permissions()
                .readonly()
        );
        // 一時ディレクトリは残らない。
        let bucket = first.parent().unwrap();
        let names: Vec<_> = std::fs::read_dir(bucket)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().all(|n| !n.starts_with(STAGING_PREFIX)),
            "{names:?}"
        );
        // 同じ内容は再利用し、内容が変われば別の場所に展開する。
        assert_eq!(materialize(root.path(), &t).unwrap(), first);
        let changed = tree("demo", &[("SKILL.md", "main v2")]);
        let second = materialize(root.path(), &changed).unwrap();
        assert_ne!(second, first);
        assert_eq!(
            std::fs::read_to_string(first.join("SKILL.md")).unwrap(),
            "main"
        );
        // 読み取り専用の展開も GC で消せる。
        assert_eq!(gc(root.path(), Duration::ZERO), 2);
        assert!(!first.exists() && !second.exists());
    }

    #[cfg(unix)]
    #[test]
    fn materialize_refuses_linked_buckets_and_markers_and_recovers_linked_entries() {
        let root = tempfile::tempdir().unwrap();
        let _cleanup = Cleanup(root.path().to_owned());
        let elsewhere = tempfile::tempdir().unwrap();
        let t = tree("demo", &[("SKILL.md", "main")]);
        let bucket = root.path().join(t.content_hash());
        std::os::unix::fs::symlink(elsewhere.path(), &bucket).unwrap();
        assert!(materialize(root.path(), &t).is_err());
        std::fs::remove_file(&bucket).unwrap();
        std::fs::create_dir(&bucket).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), bucket.join("demo")).unwrap();
        assert!(materialize(root.path(), &t).is_ok());
        remove_tree(&bucket.join("demo")).unwrap();
        std::fs::remove_file(bucket.join(LAST_USED)).unwrap();
        std::os::unix::fs::symlink(elsewhere.path().join("m"), bucket.join(LAST_USED)).unwrap();
        assert!(materialize(root.path(), &t).is_err());
        assert!(!elsewhere.path().join("m").exists());
        // GC は symlink の先を消さない。
        std::fs::write(elsewhere.path().join("keep"), "x").unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), root.path().join("linked")).unwrap();
        gc(root.path(), Duration::ZERO);
        assert!(elsewhere.path().join("keep").exists());
    }

    #[cfg(unix)]
    #[test]
    fn failed_recovery_does_not_refresh_last_used() {
        let root = tempfile::tempdir().unwrap();
        let _cleanup = Cleanup(root.path().to_owned());
        let t = tree("demo", &[("SKILL.md", "main")]);
        let target = materialize(root.path(), &t).unwrap();
        set_writable(&target.join("SKILL.md"), false).unwrap();
        std::fs::write(target.join("SKILL.md"), "bad").unwrap();
        let bucket = target.parent().unwrap();
        let marker = bucket.join(LAST_USED);
        std::fs::write(&marker, "previous").unwrap();
        set_read_only(bucket, true).unwrap();
        assert!(materialize(root.path(), &t).is_err());
        assert_eq!(std::fs::read_to_string(marker).unwrap(), "previous");
    }

    #[test]
    fn reuse_recovers_modified_missing_and_extra_files() {
        for mutation in 0..4 {
            let root = tempfile::tempdir().unwrap();
            let _cleanup = Cleanup(root.path().to_owned());
            let t = tree("demo", &[("SKILL.md", "main"), ("refs/a", "ref")]);
            let target = materialize(root.path(), &t).unwrap();
            set_writable(&target, true).unwrap();
            set_writable(&target.join("refs"), true).unwrap();
            set_writable(&target.join("refs/a"), false).unwrap();
            match mutation {
                0 => std::fs::write(target.join("refs/a"), "tampered").unwrap(),
                1 => std::fs::remove_file(target.join("refs/a")).unwrap(),
                2 => std::fs::write(target.join("extra"), "extra").unwrap(),
                _ => {
                    std::fs::remove_file(target.join("refs/a")).unwrap();
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(target.join("SKILL.md"), target.join("refs/a"))
                        .unwrap();
                }
            }
            assert_eq!(materialize(root.path(), &t).unwrap(), target);
            assert!(existing_entry(&target, &t).unwrap(), "mutation {mutation}");
            assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn gc_refuses_link_roots_and_preserves_non_hash_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cache");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("unrelated")).unwrap();
        let t = tree("demo", &[("SKILL.md", "main")]);
        let target = materialize(&root, &t).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert_eq!(gc(&link, Duration::ZERO), 0);
        assert_eq!(gc_if_due(&link), 0);
        assert!(!root.join(GC_MARKER).exists());
        assert!(target.exists());
        assert_eq!(gc(&root, Duration::ZERO), 1);
        assert!(root.join("unrelated").exists());
    }

    #[test]
    fn gc_keeps_recent_entries_and_runs_at_most_hourly() {
        let root = tempfile::tempdir().unwrap();
        let t = tree("demo", &[("SKILL.md", "main")]);
        let _cleanup = Cleanup(root.path().to_owned());
        let dir = materialize(root.path(), &t).unwrap();
        assert_eq!(gc(root.path(), CACHE_MAX_AGE), 0);
        assert_eq!(gc_if_due(root.path()), 0);
        assert!(root.path().join(GC_MARKER).exists());
        assert!(dir.exists());
        assert_eq!(gc(root.path().join("missing").as_path(), Duration::ZERO), 0);
    }

    #[test]
    fn index_and_inline_prompts() {
        let root = tempfile::tempdir().unwrap();
        let _cleanup = Cleanup(root.path().to_owned());
        let trees = [
            tree(
                "review",
                &[
                    ("SKILL.md", "---\ndescription: Review code\n---\nSteps"),
                    ("references/checklist.md", "list"),
                ],
            ),
            tree("plain", &[("SKILL.md", "Just text")]),
        ];
        let index = prepare(
            root.path(),
            &trees,
            SkillsMode::Index,
            true,
            false,
            &SkillLimits::DEFAULT,
        )
        .unwrap();
        let review = materialize(root.path(), &trees[0]).unwrap();
        let plain = materialize(root.path(), &trees[1]).unwrap();
        assert_eq!(
            index.blocks,
            [format!(
                "{INDEX_HEADER}\n- review: Review code — {}\n- plain: Just text — {}",
                review.join("SKILL.md").display(),
                plain.join("SKILL.md").display()
            )]
        );
        assert!(index.mounts.is_empty());

        let inline = prepare(
            root.path(),
            &trees,
            SkillsMode::Inline,
            true,
            false,
            &SkillLimits::DEFAULT,
        )
        .unwrap();
        assert_eq!(
            inline.blocks,
            [
                format!(
                    "# Skill: review\n\n---\ndescription: Review code\n---\nSteps\n\nFiles referenced by this skill are under {}; read them only when needed.",
                    review.display()
                ),
                "# Skill: plain\n\nJust text".to_owned(),
            ]
        );

        // ファイルを読めない driver は index を指定しても inline で、展開もしない。
        let empty = tempfile::tempdir().unwrap();
        let no_files = prepare(
            empty.path(),
            &trees,
            SkillsMode::Index,
            false,
            true,
            &SkillLimits::DEFAULT,
        )
        .unwrap();
        assert_eq!(
            no_files.blocks,
            [
                "# Skill: review\n\n---\ndescription: Review code\n---\nSteps".to_owned(),
                "# Skill: plain\n\nJust text".to_owned(),
            ]
        );
        assert!(no_files.mounts.is_empty());
        assert_eq!(std::fs::read_dir(empty.path()).unwrap().count(), 0);

        // 隔離実行では sandbox 内のパスを書き、該当 skill だけを bind する。
        let sandboxed = prepare(
            root.path(),
            &trees,
            SkillsMode::Index,
            true,
            true,
            &SkillLimits::DEFAULT,
        )
        .unwrap();
        assert!(
            sandboxed.blocks[0]
                .contains("- review: Review code — /run/kotoyose/skills/review/SKILL.md")
        );
        assert_eq!(
            sandboxed.mounts,
            [
                ReadOnlyMount {
                    source: review,
                    target: "/run/kotoyose/skills/review".into()
                },
                ReadOnlyMount {
                    source: plain,
                    target: "/run/kotoyose/skills/plain".into()
                },
            ]
        );
    }
    #[test]
    fn binary_files_are_written_byte_for_byte_and_text_hashes_are_unchanged() {
        let png = vec![0x89, b'P', b'N', b'G', 0, 0xff, 0xfe, 0];
        let mut t = tree("demo", &[("SKILL.md", "main")]);
        t.files
            .insert("assets/logo.png".into(), SkillContent::Binary(png.clone()));
        let root = tempfile::tempdir().unwrap();
        let _cleanup = Cleanup(root.path().to_owned());
        let target = materialize(root.path(), &t).unwrap();
        assert_eq!(std::fs::read(target.join("assets/logo.png")).unwrap(), png);
        assert_eq!(std::fs::read(target.join("SKILL.md")).unwrap(), b"main");
        // 展開済みの再利用でも内容を検証する。
        assert_eq!(materialize(root.path(), &t).unwrap(), target);
        // テキストだけのツリーのハッシュは従来の定義 (パスと生のバイト) のまま。
        let text = tree("a", &[("SKILL.md", "main"), ("references/x.md", "x")]);
        let mut hasher = Sha256::new();
        hasher.update(b"kotoyose-skill-tree/1\0");
        for (path, content) in [("SKILL.md", "main"), ("references/x.md", "x")] {
            hasher.update((path.len() as u64).to_be_bytes());
            hasher.update(path.as_bytes());
            hasher.update((content.len() as u64).to_be_bytes());
            hasher.update(content.as_bytes());
        }
        assert_eq!(text.content_hash(), hex::encode(hasher.finalize())[..32]);
    }

    #[test]
    fn configured_limits_apply_per_file_and_per_skill() {
        let limits = SkillLimits {
            file_bytes: SkillLimits::MIN_FILE_BYTES,
            skill_bytes: 2 * SkillLimits::MIN_FILE_BYTES,
        };
        let block = |len: usize| SkillContent::Binary(vec![1; len]);
        let mut t = tree("demo", &[("SKILL.md", "main")]);
        t.files.insert("a.bin".into(), block(limits.file_bytes));
        assert!(t.validate(&limits).is_ok());
        t.files.insert("b.bin".into(), block(limits.file_bytes));
        let error = t.validate(&limits).unwrap_err().to_string();
        assert!(error.contains("total"), "{error}");
        t.files.remove("b.bin");
        t.files.insert("a.bin".into(), block(limits.file_bytes + 1));
        assert!(t.validate(&limits).is_err());
        // 既定より大きい上限なら通る。
        let wide = SkillLimits {
            file_bytes: 3 * 1024 * 1024,
            skill_bytes: 8 * 1024 * 1024,
        };
        t.files.insert("a.bin".into(), block(3 * 1024 * 1024));
        assert!(t.validate(&SkillLimits::DEFAULT).is_err());
        assert!(t.validate(&wide).is_ok());
        let root = tempfile::tempdir().unwrap();
        let _cleanup = Cleanup(root.path().to_owned());
        assert!(
            prepare(
                root.path(),
                &[t.clone()],
                SkillsMode::Index,
                true,
                false,
                &SkillLimits::DEFAULT
            )
            .is_err()
        );
        assert!(prepare(root.path(), &[t], SkillsMode::Index, true, false, &wide).is_ok());
    }

    #[test]
    fn skill_markdown_must_be_text() {
        let mut t = tree("demo", &[("SKILL.md", "main")]);
        t.files
            .insert("SKILL.md".into(), SkillContent::Binary(vec![0xff]));
        assert!(t.validate(&SkillLimits::DEFAULT).is_err());
    }

    #[test]
    fn cached_skills_are_found_reloaded_and_renamed_by_digest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cache");
        let _cleanup = Cleanup(root.clone());
        let mut original = tree("demo", &[("SKILL.md", "main"), ("a/b.bin", "x")]);
        original
            .files
            .insert("logo.png".into(), SkillContent::Binary(vec![0x89, 0xff, 0]));
        let digest = original.content_hash();
        assert!(!is_cached(&root, &digest));
        materialize(&root, &original).unwrap();
        assert!(is_cached(&root, &digest));
        assert!(!is_cached(&root, "not-a-digest"));
        let loaded = load_cached(&root, &digest, "demo", Some("d".into())).unwrap();
        assert_eq!(loaded.files, original.files);
        assert_eq!(loaded.description.as_deref(), Some("d"));
        // 同じ内容を別の名前で呼ぶと、その名前でも展開される。
        let renamed = load_cached(&root, &digest, "other", None).unwrap();
        assert_eq!(renamed.name, "other");
        assert!(root.join(&digest).join("other/SKILL.md").is_file());
        // 未知のダイジェストと不正な名前。
        assert!(load_cached(&root, &"0".repeat(32), "demo", None).is_err());
        assert!(load_cached(&root, &digest, "../x", None).is_err());
    }

    #[test]
    fn a_cached_entry_that_no_longer_matches_its_digest_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cache");
        let _cleanup = Cleanup(root.clone());
        let original = tree("demo", &[("SKILL.md", "main")]);
        let digest = original.content_hash();
        materialize(&root, &original).unwrap();
        let file = root.join(&digest).join("demo/SKILL.md");
        set_writable(&file, false).unwrap();
        std::fs::write(&file, "tampered").unwrap();
        assert!(load_cached(&root, &digest, "demo", None).is_err());
    }

    #[test]
    fn the_cache_cap_evicts_the_least_recently_used_entries_and_keeps_the_pinned_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cache");
        let _cleanup = Cleanup(root.clone());
        let big = "x".repeat(10_000);
        let trees: Vec<_> = (0..3)
            .map(|i| tree("demo", &[("SKILL.md", &format!("{big}{i}"))]))
            .collect();
        for (i, t) in trees.iter().enumerate() {
            materialize(&root, t).unwrap();
            let marker = root.join(t.content_hash()).join(LAST_USED);
            let old = SystemTime::now() - Duration::from_secs(1000 * (3 - i as u64));
            std::fs::File::options()
                .write(true)
                .open(&marker)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let digests: Vec<_> = trees.iter().map(SkillTree::content_hash).collect();
        // 3 件で約 30 KB。20 KB に収めると最も古い 1 件だけが消える。
        assert_eq!(enforce_cache_cap(&root, 25_000, &[]), 1);
        assert!(!root.join(&digests[0]).exists());
        assert!(root.join(&digests[1]).exists() && root.join(&digests[2]).exists());
        // 固定した項目は上限を超えていても消さない。
        assert_eq!(enforce_cache_cap(&root, 0, &[&digests[1], &digests[2]]), 0);
    }

    #[test]
    fn gc_removes_stale_incoming_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cache");
        std::fs::create_dir_all(root.join(INCOMING_DIR)).unwrap();
        let stale = root.join(INCOMING_DIR).join("old.part");
        let fresh = root.join(INCOMING_DIR).join("new.part");
        std::fs::write(&stale, b"x").unwrap();
        std::fs::write(&fresh, b"x").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3 * 24 * 3600))
            .unwrap();
        gc(&root, CACHE_MAX_AGE);
        assert!(!stale.exists() && fresh.exists());
    }
}
