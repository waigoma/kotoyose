//! Library のリンク先からホストの資格情報と Kotoyose の状態を除外する。
use crate::error::AppError;
use axum::http::StatusCode;
use std::path::{Component, Path, PathBuf};

// 新規ファイルも既存の最も近い親を解決し、symlink の先で判定する。
fn resolve(path: &Path) -> std::io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let absolute = std::path::absolute(path)?;
            let parent = absolute.parent().ok_or(error)?;
            let mut resolved = resolve(parent)?;
            match absolute.components().next_back() {
                Some(Component::ParentDir) => {
                    resolved.pop();
                }
                Some(Component::Normal(name)) => resolved.push(name),
                _ => {}
            }
            Ok(resolved)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn validate(path: &Path) -> Result<PathBuf, AppError> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut denied: Vec<PathBuf> = ["/proc", "/sys", "/dev"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    if let Some(home) = home {
        denied.push(home.join(".local/share/kotoyose"));
        denied.extend(
            kotoyose_runtime::isolation::CREDENTIAL_DIRECTORIES
                .iter()
                .map(|p| home.join(p)),
        );
        // CLI の skill 置き場は使えるまま、認証ファイルと認証用ディレクトリを拒否する。
        denied.extend(
            [
                ".netrc",
                ".claude.json",
                ".claude/.credentials.json",
                ".codex/auth.json",
                ".gemini",
            ]
            .iter()
            .map(|p| home.join(p)),
        );
    }
    for name in ["KOTOYOSE_MASTER_KEY_FILE", "KOTOYOSE_SECRETS_PATH"] {
        if let Some(path) = std::env::var_os(name).filter(|v| !v.is_empty()) {
            let path = std::path::absolute(PathBuf::from(path)).map_err(|_| {
                AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "state path cannot be resolved",
                )
            })?;
            if let Some(parent) = path.parent() {
                denied.push(parent.to_owned());
            }
            if let Ok(resolved) = resolve(&path)
                && let Some(parent) = resolved.parent()
            {
                denied.push(parent.to_owned());
            }
        }
    }
    for name in [
        "KOTOYOSE_SKILL_CACHE_DIR",
        "KOTOYOSE_PROVIDER_DECLARATIONS_DIR",
        "KOTOYOSE_CHILD_HOME",
        "KOTOYOSE_CHILD_UPDATES_DIR",
    ] {
        if let Some(path) = std::env::var_os(name).filter(|v| !v.is_empty()) {
            denied.push(PathBuf::from(path));
        }
    }
    denied.push(PathBuf::from("secrets.v2.json"));
    let resolved = validate_against(path, &denied)?;
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for cli in [".claude", ".codex"] {
            let root = resolve(&home.join(cli)).map_err(|_| {
                AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "credential path cannot be resolved",
                )
            })?;
            let skills = resolve(&home.join(cli).join("skills")).map_err(|_| {
                AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "skill path cannot be resolved",
                )
            })?;
            if resolved.starts_with(root) && !resolved.starts_with(skills) {
                return Err(AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "linked path is denied: CLI credential directories cannot be linked (skills are allowed)",
                ));
            }
        }
    }
    Ok(resolved)
}

fn validate_against(path: &Path, denied: &[PathBuf]) -> Result<PathBuf, AppError> {
    let resolved = resolve(path).map_err(|_| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "linked path cannot be resolved",
        )
    })?;
    if denied.iter().any(|root| {
        // 元の場所と symlink の解決先を両方保護する。
        std::path::absolute(root).is_ok_and(|root| resolved.starts_with(root))
            || resolve(root).is_ok_and(|root| resolved.starts_with(root))
    }) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "linked path is denied: Kotoyose state, system files and host credentials cannot be linked",
        ));
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolved_denied_paths_and_missing_descendants_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let denied = dir.path().join("credentials");
        std::fs::create_dir(&denied).unwrap();
        let roots = vec![denied.clone()];
        assert!(validate_against(&denied.join("new/deep/key"), &roots).is_err());
        assert!(validate_against(&dir.path().join("programming/file.md"), &roots).is_ok());
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&denied, &link).unwrap();
            assert!(validate_against(&link.join("new/key"), &roots).is_err());
            assert!(validate_against(&denied, &[link]).is_err());
        }
    }
}
