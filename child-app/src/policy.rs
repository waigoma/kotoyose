use crate::messages;
use std::{
    io,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::{
    link::fingerprint,
    state::{self, Policy},
};

#[derive(Serialize)]
pub struct Versioned {
    pub policy: Policy,
    pub revision: String,
    pub available_adapters: Vec<String>,
    pub error: Option<&'static str>,
    pub warnings: Vec<String>,
}

fn parse_saved(raw: io::Result<Option<Vec<u8>>>) -> Result<Policy, &'static str> {
    let Some(raw) = raw.map_err(|_| messages::POLICY_READ)? else {
        return Ok(Policy::default());
    };
    let text = std::str::from_utf8(&raw).map_err(|_| messages::POLICY_UTF8)?;
    let invalid = messages::POLICY_INVALID;
    let policy = Policy::parse(text).map_err(|_| invalid)?;
    policy.validate().map_err(|_| invalid)?;
    Ok(policy)
}

pub fn load(home: &Path, available_adapters: Vec<String>) -> Versioned {
    let (revision, raw) = state::revision(&home.join("policy.json"));
    let (policy, error) = match parse_saved(raw) {
        Ok(policy) => (policy, None),
        Err(error) => (Policy::default(), Some(error)),
    };
    Versioned {
        warnings: root_warnings(&policy),
        policy,
        revision,
        available_adapters,
        error,
    }
}

pub fn check_revision(home: &Path, expected: &str) -> Result<()> {
    state::check_revision(&home.join("policy.json"), expected)
}

pub fn save(home: &Path, expected: &str, contents: &[u8]) -> Result<String> {
    state::replace_checked(
        &home.join("policy.json"),
        contents,
        state::protect_secret,
        || check_revision(home, expected),
    )?;
    Ok(fingerprint(contents))
}

fn pasted(text: &str, windows: bool) -> String {
    let text = text.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
        .unwrap_or(text)
        .trim();
    if windows {
        text.replace('/', "\\")
    } else {
        text.to_owned()
    }
}

fn check_root(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), messages::ROOT_ABSOLUTE);
    ensure!(
        !path
            .components()
            .any(|component| component == Component::ParentDir),
        messages::ROOT_PARENT
    );
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if let Some(Component::Prefix(prefix)) = path.components().next()
            && matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
        {
            return Ok(());
        }
    }
    ensure!(path.is_dir(), messages::ROOT_MISSING);
    Ok(())
}

fn root_warnings(policy: &Policy) -> Vec<String> {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        policy
            .workspace_roots
            .iter()
            .filter_map(|root| {
                let mut components = root.components();
                let Some(Component::Prefix(prefix)) = components.next() else {
                    return None;
                };
                (matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
                    && components.next() == Some(Component::RootDir)
                    && components.next().is_none())
                .then(|| messages::drive_warning(root))
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        let _ = policy;
        Vec::new()
    }
}

pub fn validate(
    home: &Path,
    mut policy: Policy,
    available: Vec<String>,
) -> Result<(Vec<u8>, Vec<String>)> {
    for root in &mut policy.workspace_roots {
        let text = root.to_str().context(messages::ROOT_INVALID)?;
        *root = PathBuf::from(pasted(text, cfg!(windows)));
        check_root(root)?;
    }
    policy.validate()?;
    let saved = load(home, available);
    ensure!(
        policy.adapters.iter().all(|adapter| {
            saved.available_adapters.contains(adapter) || saved.policy.adapters.contains(adapter)
        }),
        messages::ADAPTER_MISSING
    );

    for spec in policy.mcp.values() {
        let valid_name = |name: &str| !name.trim().is_empty() && !name.contains('\0');
        let valid_value = |value: &str| !value.contains('\0');
        ensure!(
            spec["command"].as_str().is_some_and(valid_name)
                && spec["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().all(|v| v.as_str().is_some_and(valid_value)))
                && spec["env"]
                    .as_object()
                    .is_none_or(|env| env.iter().all(|(key, value)| {
                        valid_name(key)
                            && !key.contains('=')
                            && value.as_str().is_some_and(valid_value)
                    })),
            messages::MCP_INVALID
        );
    }
    let mut contents = serde_json::to_vec_pretty(&policy)?;
    contents.push(b'\n');
    // The legacy policy reader also accepts unescaped Windows paths.
    let text = std::str::from_utf8(&contents)?;
    ensure!(
        state::parse_policy_text(text)? == serde_json::to_value(&policy)?,
        messages::POLICY_CONTROL_CHARS
    );
    Ok((contents, root_warnings(&policy)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::fs;

    #[test]
    fn accepts_paths_pasted_from_explorer() {
        assert_eq!(pasted(r#"  "D:/work/project"  "#, true), r"D:\work\project");
        assert_eq!(pasted(r"D:\tmp\new", true), r"D:\tmp\new");
        assert_eq!(
            pasted(r#" "\\server/share/project" "#, true),
            r"\\server\share\project"
        );
    }

    #[test]
    fn codex_sandbox_max_defaults_and_round_trips() {
        let home = tempfile::tempdir().unwrap();
        let defaults = Policy::parse(state::EMPTY_POLICY).unwrap();
        assert_eq!(
            serde_json::to_value(defaults).unwrap()["codex_sandbox_max"],
            "workspace-write"
        );
        for sandbox in ["read-only", "workspace-write", "danger-full-access"] {
            let mut policy = serde_json::from_str::<Value>(state::EMPTY_POLICY).unwrap();
            policy["codex_sandbox_max"] = sandbox.into();
            let (raw, _) = validate(
                home.path(),
                Policy::parse(&policy.to_string()).unwrap(),
                Vec::new(),
            )
            .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&raw).unwrap()["codex_sandbox_max"],
                sandbox
            );
        }
        let mut policy = serde_json::from_str::<Value>(state::EMPTY_POLICY).unwrap();
        for invalid in [serde_json::json!("full-access"), Value::Null] {
            policy["codex_sandbox_max"] = invalid;
            assert!(Policy::parse(&policy.to_string()).is_err());
        }
    }

    #[test]
    fn validates_local_roots_and_mcp_fields() {
        let home = tempfile::tempdir().unwrap();
        let mut policy = Policy::parse(state::EMPTY_POLICY).unwrap();
        policy.workspace_roots = vec![PathBuf::from(format!("  \"{}\"  ", home.path().display()))];
        policy.mcp.insert("files".into(), serde_json::json!({
            "command": "files", "description": "files", "args": ["", "test"], "env": {"EXAMPLE": "value"}
        }));
        let (raw, warnings) = validate(home.path(), policy, Vec::new()).unwrap();
        assert!(warnings.is_empty());
        let mut policy = Policy::parse(std::str::from_utf8(&raw).unwrap()).unwrap();
        assert_eq!(policy.workspace_roots, [home.path()]);
        policy.workspace_roots.push(PathBuf::from("relative"));
        assert!(validate(home.path(), policy, Vec::new()).is_err());
        let mut policy = Policy::parse(std::str::from_utf8(&raw).unwrap()).unwrap();
        policy.workspace_roots.push(home.path().join("missing"));
        assert!(validate(home.path(), policy, Vec::new()).is_err());
        let mut policy = Policy::parse(std::str::from_utf8(&raw).unwrap()).unwrap();
        policy.workspace_roots.push(
            home.path()
                .join("..")
                .join(home.path().file_name().unwrap()),
        );
        assert!(
            validate(home.path(), policy, Vec::new())
                .unwrap_err()
                .to_string()
                .contains("..")
        );
        let mut policy = Policy::parse(std::str::from_utf8(&raw).unwrap()).unwrap();
        policy.mcp.get_mut("files").unwrap()["env"] = serde_json::json!({"A=B": "value"});
        assert!(validate(home.path(), policy, Vec::new()).is_err());
    }

    #[test]
    fn mcp_names_accept_only_the_ascii_alphabet_and_length_limit() {
        let home = tempfile::tempdir().unwrap();
        for (name, valid) in [
            ("a".into(), true),
            ("A_0.z-".into(), true),
            ("a".repeat(64), true),
            ("a".repeat(65), false),
            ("".into(), false),
            (" a".into(), false),
            ("a/b".into(), false),
            ("名前".into(), false),
        ] {
            let mut policy = Policy::default();
            policy
                .mcp
                .insert(name, serde_json::json!({"command": "files", "args": []}));
            assert_eq!(validate(home.path(), policy, Vec::new()).is_ok(), valid);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_pasted_drive_root_is_saved_with_a_warning() {
        let home = tempfile::tempdir().unwrap();
        let drive = home.path().ancestors().last().unwrap();
        let pasted = format!("  \"{}\"  ", drive.display().to_string().replace('\\', "/"));
        let policy = Policy {
            workspace_roots: vec![pasted.into(), home.path().into()],
            ..Policy::default()
        };
        let (contents, warnings) = validate(home.path(), policy, Vec::new()).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains(&drive.display().to_string()));
        save(home.path(), "missing", &contents).unwrap();
        assert_eq!(load(home.path(), Vec::new()).warnings, warnings);
    }

    #[test]
    fn invalid_policy_exposes_its_raw_revision_and_can_be_repaired() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("policy.json");
        for raw in [
            b"broken".as_slice(),
            b"\xff",
            br#"{"adapters":["missing.adapter"],"mcp":{"x":null},"workspace_roots":[]}"#,
        ] {
            fs::write(&path, raw).unwrap();
            let loaded = load(home.path(), Vec::new());
            assert_eq!(loaded.revision, fingerprint(raw));
            assert!(loaded.error.is_some());
            assert!(loaded.policy.adapters.is_empty());
            assert!(loaded.policy.mcp.is_empty());

            let mut fresh = Policy::default();
            fresh.adapters.push("missing.adapter".into());
            assert!(validate(home.path(), fresh, Vec::new()).is_err());

            let (contents, _) = validate(home.path(), loaded.policy, Vec::new()).unwrap();
            save(home.path(), &loaded.revision, &contents).unwrap();
            assert!(load(home.path(), Vec::new()).error.is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_policy_can_be_replaced_when_the_directory_is_writable() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("policy.json");
        std::os::unix::fs::symlink(home.path().join("missing"), &path).unwrap();
        let loaded = load(home.path(), Vec::new());
        assert!(loaded.error.is_some());
        assert!(loaded.revision.starts_with("unreadable:"));
        let (contents, _) = validate(home.path(), loaded.policy, Vec::new()).unwrap();
        save(home.path(), &loaded.revision, &contents).unwrap();
        assert!(load(home.path(), Vec::new()).error.is_none());
    }

    #[test]
    fn edits_compare_the_original_bytes_at_commit() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("policy.json");
        let raw = state::EMPTY_POLICY.as_bytes();
        let original = load(home.path(), Vec::new()).revision;
        let written = save(home.path(), &original, raw).unwrap();
        assert_eq!(written, load(home.path(), Vec::new()).revision);
        assert!(
            save(home.path(), &original, raw)
                .unwrap_err()
                .is::<state::Conflict>()
        );
        let edited = format!("{}\n", state::EMPTY_POLICY);
        fs::write(&path, &edited).unwrap();
        assert!(
            save(home.path(), &written, raw)
                .unwrap_err()
                .is::<state::Conflict>()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), edited);
        save(home.path(), &load(home.path(), Vec::new()).revision, raw).unwrap();
    }
}
