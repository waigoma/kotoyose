use std::path::Path;

use kotoyose_domain::Surface;

use crate::skills::{ReadOnlyMount, SANDBOX_SKILLS_DIR};

/// 隔離 turn のプロンプトに載せる実行環境節を、確定済みの作業場所・権限・マウントから生成する。
pub fn execution_environment(
    cwd: Option<&str>,
    surface: Surface,
    read_only_mounts: &[ReadOnlyMount],
) -> String {
    let working_directory = match cwd {
        Some(cwd) => {
            let access = match surface {
                Surface::Read => "read-only",
                Surface::Write | Surface::Full => "writable",
            };
            format!("- Working directory ({access}): {cwd}")
        }
        None => "- Working directory: none is mounted.".to_owned(),
    };
    let mut lines = vec![
        "# Execution environment".to_owned(),
        "You are running inside an isolated sandbox. Apart from system and tool directories, only the paths listed here are visible from the host.".to_owned(),
        working_directory,
    ];
    let skills_root = Path::new(SANDBOX_SKILLS_DIR);
    let (skills, other): (Vec<_>, Vec<_>) = read_only_mounts
        .iter()
        .partition(|mount| mount.target.starts_with(skills_root) && mount.target != skills_root);
    if !skills.is_empty() {
        lines.push(format!(
            "- Skills (read-only): {SANDBOX_SKILLS_DIR}. You may read any file under this directory."
        ));
    }
    lines.extend(
        other
            .into_iter()
            .map(|mount| format!("- Read-only: {}", mount.target.display())),
    );
    lines.extend([
        "- Scratch space: /tmp is writable and is discarded when the turn ends.".to_owned(),
        "- Everything else on the host filesystem is not visible, and files written outside the paths above are discarded when the turn ends.".to_owned(),
        "- Network: outbound access is not restricted.".to_owned(),
    ]);
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_execution_environment_from_effective_mounts() {
        let header = "# Execution environment\nYou are running inside an isolated sandbox. Apart from system and tool directories, only the paths listed here are visible from the host.";
        let footer = "- Scratch space: /tmp is writable and is discarded when the turn ends.\n- Everything else on the host filesystem is not visible, and files written outside the paths above are discarded when the turn ends.\n- Network: outbound access is not restricted.";
        let mounts = [
            ReadOnlyMount {
                source: "/host/review".into(),
                target: Path::new(SANDBOX_SKILLS_DIR).join("review"),
            },
            ReadOnlyMount {
                source: "/host/notes".into(),
                target: "/run/kotoyose/skills-notes".into(),
            },
        ];
        for (cwd, surface, mounts, expected) in [
            (
                Some("/workspace"),
                Surface::Write,
                &[][..],
                "- Working directory (writable): /workspace",
            ),
            (
                Some("/workspace"),
                Surface::Full,
                &[][..],
                "- Working directory (writable): /workspace",
            ),
            (
                Some("/workspace"),
                Surface::Read,
                &[][..],
                "- Working directory (read-only): /workspace",
            ),
            (
                None,
                Surface::Read,
                &[][..],
                "- Working directory: none is mounted.",
            ),
            (
                None,
                Surface::Read,
                &mounts[..],
                "- Working directory: none is mounted.\n- Skills (read-only): /run/kotoyose/skills. You may read any file under this directory.\n- Read-only: /run/kotoyose/skills-notes",
            ),
        ] {
            assert_eq!(
                execution_environment(cwd, surface, mounts),
                format!("{header}\n{expected}\n{footer}")
            );
        }
    }
}
