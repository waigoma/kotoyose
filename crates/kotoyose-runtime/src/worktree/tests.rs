use super::*;

const FIRST: &str = "00000000000000000000000000000001";
const SECOND: &str = "00000000000000000000000000000002";

#[test]
fn creates_at_head_and_only_removes_unchanged_worktrees() {
    let root = tempfile::tempdir().unwrap();
    let repo = canonical(root.path()).unwrap();
    if command(&repo, &["--version"]).is_err() {
        eprintln!("skipping worktree test: git is unavailable");
        return;
    }
    let roots = [repo.clone()];
    assert_eq!(
        create(&repo, FIRST, &roots).unwrap_err(),
        "cwd is not inside a git repository"
    );
    git(&repo, &["init"]).unwrap();
    let sub = repo.join("sub");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("file"), "base").unwrap();
    git(&repo, &["add", "sub"]).unwrap();
    git(
        &repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "base",
        ],
    )
    .unwrap();
    fs::write(sub.join("file"), "parent edit").unwrap();
    assert_eq!(
        create(&sub, FIRST, std::slice::from_ref(&sub)).unwrap_err(),
        "worktree is outside the place roots"
    );
    assert!(!repo.join(".worktrees").exists());
    let first = create(&sub, FIRST, &roots).unwrap();
    let second = create(&sub, SECOND, &roots).unwrap();
    assert_ne!(first.cwd, second.cwd);
    assert_eq!(first.cwd, first.path.join("sub"));
    assert_eq!(fs::read_to_string(first.cwd.join("file")).unwrap(), "base");
    assert!(finish(&first).unwrap().removed);
    assert!(!first.path.exists());
    assert!(git(&repo, &["rev-parse", "--verify", &first.branch]).is_err());
    fs::write(second.cwd.join("file"), "child edit").unwrap();
    let result = finish(&second).unwrap();
    assert!(result.changed);
    assert!(!result.removed);
    git(&second.cwd, &["add", "file"]).unwrap();
    git(
        &second.cwd,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "child",
        ],
    )
    .unwrap();
    assert!(finish(&second).unwrap().changed);
    assert!(second.path.exists());
}

fn repository() -> Option<(tempfile::TempDir, PathBuf)> {
    let root = tempfile::tempdir().unwrap();
    let repo = canonical(root.path()).unwrap();
    if command(&repo, &["--version"]).is_err() {
        eprintln!("skipping worktree test: git is unavailable");
        return None;
    }
    git(&repo, &["init"]).unwrap();
    fs::create_dir(repo.join("sub")).unwrap();
    fs::write(repo.join("sub/file"), "base").unwrap();
    fs::write(repo.join(".gitignore"), "*.ignored\n").unwrap();
    git(&repo, &["add", "."]).unwrap();
    git(
        &repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "base",
        ],
    )
    .unwrap();
    Some((root, repo))
}

#[test]
fn linked_worktree_creates_a_sibling_and_maps_its_own_subdirectory() {
    let Some((_root, repo)) = repository() else {
        return;
    };
    let roots = [repo.clone()];
    let first = create(&repo.join("sub"), FIRST, &roots).unwrap();
    let second = create(&first.cwd, SECOND, &roots).unwrap();
    assert_eq!(second.path.parent(), first.path.parent());
    assert_eq!(second.cwd, second.path.join("sub"));
    fs::write(second.cwd.join("saved"), "saved").unwrap();
    assert!(finish(&first).unwrap().removed);
    assert!(second.cwd.join("saved").exists());
}

#[test]
fn finish_preserves_an_unchanged_worktree_with_a_registered_nested_worktree() {
    let Some((_root, repo)) = repository() else {
        return;
    };
    let mut first = create(&repo, FIRST, std::slice::from_ref(&repo)).unwrap();
    let nested = first.path.join("nested.ignored");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--detach",
            path_str(&nested).unwrap(),
            "HEAD",
        ],
    )
    .unwrap();
    // すでに無視対象だった入れ子でも、追加変更なしの親を消してはいけない。
    first.ignored = ignored_paths(&first.path).unwrap();
    let result = finish(&first).unwrap();
    assert!(!result.changed);
    assert!(!result.removed);
    assert!(nested.join("sub/file").exists());
    // 登録済みパスを移動した場合も、Git の登録が残る間は親を残す。
    fs::rename(&nested, repo.join("moved")).unwrap();
    first.ignored = ignored_paths(&first.path).unwrap();
    let result = finish(&first).unwrap();
    assert!(!result.changed);
    assert!(!result.removed);
    assert!(first.path.exists());
}

#[test]
fn ignored_files_created_by_the_child_are_preserved() {
    let Some((_root, repo)) = repository() else {
        return;
    };
    let created = create(&repo, FIRST, std::slice::from_ref(&repo)).unwrap();
    fs::write(created.cwd.join("output.ignored"), "saved").unwrap();
    let result = finish(&created).unwrap();
    assert!(result.changed);
    assert!(!result.removed);
    assert!(created.cwd.join("output.ignored").exists());
}

#[cfg(unix)]
#[test]
fn create_does_not_run_post_checkout_hooks() {
    use std::os::unix::fs::PermissionsExt;
    let Some((_root, repo)) = repository() else {
        return;
    };
    let hook = repo.join(".git/hooks/post-checkout");
    fs::write(&hook, "#!/bin/sh\ntouch hook-marker\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let created = create(&repo, FIRST, std::slice::from_ref(&repo)).unwrap();
    assert!(!created.cwd.join("hook-marker").exists());
    assert!(!repo.join("hook-marker").exists());
}

#[test]
fn exclude_rule_is_not_duplicated_when_negated() {
    let Some((_root, repo)) = repository() else {
        return;
    };
    let common = git_common_dir(&repo).unwrap();
    let exclude = common.join("info/exclude");
    fs::write(&exclude, "/.worktrees/\n").unwrap();
    fs::write(repo.join(".gitignore"), "!/.worktrees/\n").unwrap();
    ignore_worktrees(&repo, &common).unwrap();
    assert_eq!(fs::read_to_string(exclude).unwrap(), "/.worktrees/\n");
}

#[test]
fn git_errors_limit_the_trimmed_first_line() {
    let Some((_root, repo)) = repository() else {
        return;
    };
    let mut output = command(&repo, &["--version"]).unwrap();
    output.stderr = format!("  {}  \nnot returned", "字".repeat(301)).into_bytes();
    let error = git_error("test", &output);
    assert_eq!(error, format!("git test failed: {}", "字".repeat(300)));
}
