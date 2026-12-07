//! 委譲用 worktree の作成と、記録済みの worktree の後処理。
use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

static GIT_MUTATION: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Created {
    pub path: PathBuf,
    pub branch: String,
    pub base: String,
    pub cwd: PathBuf,
    #[serde(skip)]
    marker: String,
    #[serde(skip)]
    ignored: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Finished {
    pub changed: bool,
    pub removed: bool,
}

/// HEAD を基点に、許可 root 内の cwd と作業コピーを用意する。
pub fn create(cwd: &Path, task_id: &str, roots: &[PathBuf]) -> Result<Created, String> {
    if task_id.is_empty()
        || task_id.len() > 64
        || !task_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("invalid worktree task id".into());
    }
    if !crate::folders::contains(cwd, roots) {
        return Err("cwd is outside the place roots".into());
    }
    let cwd = canonical(cwd).map_err(|_| "cwd is unavailable")?;
    let repo = PathBuf::from(
        git(&cwd, &["rev-parse", "--show-toplevel"])
            .map_err(|_| "cwd is not inside a git repository")?,
    );
    let repo = canonical(&repo).map_err(|_| "repository path is unavailable")?;
    let relative = cwd
        .strip_prefix(&repo)
        .map_err(|_| "cwd is outside the repository")?;
    let common = git_common_dir(&repo)?;
    let main = common.parent().ok_or("main worktree root is unavailable")?;
    let directory = main.join(".worktrees");
    let path = directory.join(format!("kotoyose-{task_id}"));
    let child_cwd = path.join(relative);
    if !crate::folders::contains(&path, roots)
        || !crate::folders::contains(&child_cwd, roots)
        || directory.symlink_metadata().is_ok_and(|m| m.is_symlink())
    {
        return Err("worktree is outside the place roots".into());
    }
    let _guard = GIT_MUTATION
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let branch = format!("kotoyose/{task_id}");
    let base = git(&repo, &["rev-parse", "--verify", "HEAD"])?;
    if !relative.as_os_str().is_empty() {
        let tree = format!("{base}:{}", relative.to_string_lossy().replace('\\', "/"));
        if git(&repo, &["cat-file", "-t", &tree]).as_deref() != Ok("tree") {
            return Err("cwd does not exist in the repository HEAD".into());
        }
    }
    ignore_worktrees(main, &common)?;
    // 基点の取得後に親が HEAD を進めても、記録とチェックアウトを一致させる。
    git(
        &repo,
        &["worktree", "add", "-b", &branch, path_str(&path)?, &base],
    )?;
    let marker = uuid::Uuid::new_v4().simple().to_string();
    fs::write(marker_path(&path)?, &marker).map_err(|_| "could not record worktree ownership")?;
    let ignored = ignored_paths(&path)?;
    Ok(Created {
        path,
        branch,
        base,
        cwd: child_cwd,
        marker,
        ignored,
    })
}

/// 作成時の記録と現在の Git の状態が一致し、変更がないときだけ削除する。
pub fn finish(created: &Created) -> Result<Finished, String> {
    let _guard = GIT_MUTATION
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let Some(id) = created.branch.strip_prefix("kotoyose/") else {
        return Err("invalid worktree branch".into());
    };
    let path = &created.path;
    if path.file_name().and_then(|name| name.to_str()) != Some(&format!("kotoyose-{id}"))
        || path
            .parent()
            .and_then(Path::file_name)
            .and_then(|p| p.to_str())
            != Some(".worktrees")
    {
        return Err("invalid worktree path".into());
    }
    if canonical(path).as_deref().ok() != Some(path.as_path())
        || created.marker.is_empty()
        || fs::read_to_string(marker_path(path)?).as_deref().ok() != Some(&created.marker)
    {
        return Err("worktree ownership could not be verified".into());
    }
    let reference = format!("refs/heads/{}", created.branch);
    let changed = !git(path, &["status", "--porcelain", "--untracked-files=all"])?.is_empty()
        || ignored_paths(path)? != created.ignored
        || git(path, &["rev-parse", "HEAD"])? != created.base
        || git(path, &["symbolic-ref", "HEAD"]).as_deref() != Ok(&reference)
        || git(path, &["rev-parse", "--verify", &reference]).as_deref() != Ok(&created.base);
    if changed || has_nested_worktree(path)? {
        return Ok(Finished {
            changed,
            removed: false,
        });
    }
    let repo = path
        .parent()
        .and_then(Path::parent)
        .ok_or("invalid worktree path")?;
    // Git 本体に登録済みパスの照合と非強制の削除を任せる。
    git(repo, &["worktree", "remove", path_str(path)?])?;
    git(repo, &["branch", "-D", "--", &created.branch])?;
    Ok(Finished {
        changed,
        removed: true,
    })
}

fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize()
        .map(|path| PathBuf::from(crate::folders::shown(&path)))
}

fn marker_path(path: &Path) -> Result<PathBuf, String> {
    let admin = git(path, &["rev-parse", "--absolute-git-dir"])?;
    Ok(PathBuf::from(admin).join("kotoyose-owner"))
}

pub(crate) fn git_common_dir(repo: &Path) -> Result<PathBuf, String> {
    let common = git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    canonical(Path::new(&common)).map_err(|_| "git common directory is unavailable".into())
}

fn ignored_paths(path: &Path) -> Result<BTreeSet<String>, String> {
    let status = git(path, &["status", "--porcelain", "--ignored=matching", "-z"])?;
    // rename / copy は次の NUL 区切りもパスなので、状態行として読まない。
    let mut entries = status.split_terminator('\0');
    let mut ignored = BTreeSet::new();
    while let Some(entry) = entries.next() {
        if let Some(path) = entry.strip_prefix("!! ") {
            ignored.insert(path.to_owned());
        } else if entry
            .as_bytes()
            .get(..2)
            .is_some_and(|code| code.iter().any(|b| matches!(b, b'R' | b'C')))
        {
            entries.next();
        }
    }
    Ok(ignored)
}

fn has_nested_worktree(path: &Path) -> Result<bool, String> {
    let listed = git(path, &["worktree", "list", "--porcelain", "-z"])?;
    Ok(listed
        .split_terminator('\0')
        .filter_map(|entry| entry.strip_prefix("worktree "))
        .any(|entry| {
            let registered = Path::new(entry);
            let nested = |candidate: &Path| candidate != path && candidate.starts_with(path);
            nested(registered) || canonical(registered).is_ok_and(|resolved| nested(&resolved))
        }))
}

fn ignore_worktrees(repo: &Path, common: &Path) -> Result<(), String> {
    let check = command(repo, &["check-ignore", "-q", "--", ".worktrees/"])?;
    match check.status.code() {
        Some(0) => return Ok(()),
        Some(1) => {}
        _ => return Err(git_error("check-ignore", &check)),
    }
    append_exclude(common, "/.worktrees/")
}

pub(crate) fn append_exclude(common: &Path, rule: &str) -> Result<(), String> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().map_err(|_| "git exclude lock unavailable")?;
    let info = common.join("info");
    let path = info.join("exclude");
    match fs::read(&path) {
        Ok(content)
            if content
                .split(|byte| *byte == b'\n')
                .any(|line| line.strip_suffix(b"\r").unwrap_or(line) == rule.as_bytes()) =>
        {
            return Ok(());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("could not read git info/exclude".into()),
    }
    fs::create_dir_all(&info).map_err(|_| "could not prepare git info directory")?;
    let mut exclude = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|_| "could not open git info/exclude")?;
    exclude
        .write_all(format!("\n{rule}\n").as_bytes())
        .map_err(|_| "could not update git info/exclude".into())
}

fn path_str(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| "worktree path must be UTF-8".into())
}

fn command(cwd: &Path, args: &[&str]) -> Result<Output, String> {
    Command::new("git")
        .args([
            "-c",
            if cfg!(windows) {
                "core.hooksPath=NUL"
            } else {
                "core.hooksPath=/dev/null"
            },
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
        ])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .map_err(|_| "could not run git".into())
}

pub(crate) fn git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = command(cwd, args)?;
    if !output.status.success() {
        return Err(git_error(args[0], &output));
    }
    String::from_utf8(output.stdout)
        .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
        .map_err(|_| "git output must be UTF-8".into())
}

fn git_error(operation: &str, output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail: String = stderr
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(300)
        .collect();
    if detail.is_empty() {
        format!("git {operation} failed")
    } else {
        format!("git {operation} failed: {detail}")
    }
}

#[cfg(test)]
mod tests;
