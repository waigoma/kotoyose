use anyhow::{Context, Result, bail, ensure};
use kotoyose_domain::SkillsMode;
use kotoyose_protocol::{MAX_SKILL_HAVE_DIGESTS, SkillRef, valid_skill_digest};
use kotoyose_runtime::skills::{self, SkillTree};
use serde_json::Value;
use std::path::Path;

/// Child の skill 展開先。Host と同じく `<dir>/<content-hash>/<skill>/` に読み取り専用で置く。
pub(super) fn skill_cache_dir(home: &Path) -> std::path::PathBuf {
    home.join("skill-cache")
}

/// prompts と skill からシステムプロンプトを作る。
///
/// `skill_refs` (`skill-cache/1`) があればキャッシュ済みのツリーを読み、無ければ
/// `skill_folders` (`skill-folders/1`) があればツリーを Child のデータ領域へ展開し、`skills_mode` に従って
/// index または inline の段落にする。`file_access` が偽 (openai) なら展開せず inline にする。
/// 無ければ従来の `skills` (`[{name, text}]`) を inline で使う。
pub(super) fn system_prompt(
    home: &Path,
    payload: &Value,
    file_access: bool,
) -> Result<Option<String>> {
    let mut texts = if let Some(system) = payload["system_prompt"].as_str() {
        vec![system.to_owned()]
    } else {
        payload["prompts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let root = skill_cache_dir(home);
    let trees: Option<Vec<SkillTree>> =
        if let Some(refs) = payload.get("skill_refs").filter(|v| !v.is_null()) {
            // `skill_cache` で先に送られた skill。キャッシュから読み直し、ダイジェストを再検証する。
            let refs: Vec<SkillRef> =
                serde_json::from_value(refs.clone()).context("invalid skill refs")?;
            ensure!(refs.len() <= MAX_SKILL_HAVE_DIGESTS, "too many skill refs");
            Some(
                refs.into_iter()
                    .map(|r| {
                        ensure!(valid_skill_digest(&r.digest), "invalid skill digest");
                        skills::load_cached(&root, &r.digest, &r.name, r.description)
                            .map_err(|e| anyhow::anyhow!("skill cache lookup failed: {e}"))
                    })
                    .collect::<Result<_>>()?,
            )
        } else if let Some(folders) = payload.get("skill_folders").filter(|v| !v.is_null()) {
            Some(serde_json::from_value(folders.clone()).context("invalid skill folders")?)
        } else {
            None
        };
    if let Some(trees) = trees {
        let mode = match payload["skills_mode"].as_str() {
            None | Some("index") => SkillsMode::Index,
            Some("inline") => SkillsMode::Inline,
            Some(_) => bail!("invalid skills mode"),
        };
        let prepared = // Child の上限は Host の設定と無関係に固定する (Host 側が設定の上限を適用済み)。
        skills::prepare(
            &root,
            &trees,
            mode,
            file_access,
            false,
            &kotoyose_domain::SkillLimits::CEILING,
        )
            .context("skill materialization failed")?;
        if file_access {
            skills::gc_if_due(&root);
        }
        texts.extend(prepared.blocks);
    } else {
        for skill in payload["skills"].as_array().into_iter().flatten() {
            let name = skill["name"].as_str().context("invalid skill name")?;
            let text = skill["text"].as_str().context("invalid skill text")?;
            ensure!(!name.is_empty(), "empty skill name");
            texts.push(skills::inline_block(name, text, None));
        }
    }
    texts.extend(payload["handoff_system"].as_str().map(str::to_owned));
    let text = texts.join("\n\n");
    Ok((!text.is_empty()).then_some(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Home(tempfile::TempDir);
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = skills::remove_cache(&skill_cache_dir(self.0.path()));
        }
    }

    #[test]
    fn combines_prompts_and_selected_skills() {
        let home = Home(tempfile::tempdir().unwrap());
        let home = home.0.path();
        assert_eq!(
            system_prompt(
                home,
                &json!({"prompts":["system"],"skills":[{"name":"review","text":"instructions"}]}),
                true,
            )
            .unwrap()
            .as_deref(),
            Some("system\n\n# Skill: review\n\ninstructions")
        );
        assert_eq!(system_prompt(home, &json!({}), true).unwrap(), None);
        assert!(system_prompt(home, &json!({"skills":[{"name":"review"}]}), true).is_err());
        // 旧形式では何も展開しない。
        assert!(!skill_cache_dir(home).exists());
    }

    #[test]
    fn handoff_system_follows_the_skills() {
        let home = Home(tempfile::tempdir().unwrap());
        let prompt = system_prompt(
            home.0.path(),
            &json!({
                "prompts":["system"], "skills":[{"name":"review","text":"instructions"}],
                "handoff_system": "handoff",
            }),
            true,
        )
        .unwrap();
        assert_eq!(
            prompt.as_deref(),
            Some("system\n\n# Skill: review\n\ninstructions\n\nhandoff")
        );
    }

    #[test]
    fn skill_folders_are_materialized_in_the_child_home() {
        let guard = Home(tempfile::tempdir().unwrap());
        let home = guard.0.path();
        let folders = json!([{
            "name": "review",
            "files": {
                "SKILL.md": "---\ndescription: Review code\n---\nSteps",
                "references/list.md": "checklist"
            }
        }]);
        let payload = json!({"prompts":["system"],"skill_folders":folders});
        let text = system_prompt(home, &payload, true).unwrap().unwrap();
        let root = skill_cache_dir(home);
        let dir = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().path().join("review"))
            .find(|p| p.is_dir())
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("references/list.md")).unwrap(),
            "checklist"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("SKILL.md"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o444);
        }
        assert_eq!(
            text,
            format!(
                "system\n\n{}\n- review: Review code — {}",
                skills::INDEX_HEADER,
                dir.join("SKILL.md").display()
            )
        );
        // inline 指定、ファイルを読めない driver、未知の方式。
        let mut inline = payload.clone();
        inline["skills_mode"] = json!("inline");
        assert!(
            system_prompt(home, &inline, true)
                .unwrap()
                .unwrap()
                .ends_with(&format!(
                    "Files referenced by this skill are under {}; read them only when needed.",
                    dir.display()
                ))
        );
        assert_eq!(
            system_prompt(home, &payload, false).unwrap().as_deref(),
            Some("system\n\n# Skill: review\n\n---\ndescription: Review code\n---\nSteps")
        );
        // 再利用時も Host と共通の検証を通し、改変済みの付属ファイルを渡さない。
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = dir.join("references/list.md");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
            std::fs::write(&file, "tampered").unwrap();
            system_prompt(home, &payload, true).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "checklist");
        }
        inline["skills_mode"] = json!("eager");
        assert!(system_prompt(home, &inline, true).is_err());
        // Host から来たツリーも検証する。
        for bad in [
            json!([{"name":"../x","files":{"SKILL.md":""}}]),
            json!([{"name":"x","files":{"SKILL.md":"","../escape":""}}]),
            json!([{"name":"x","files":{"README.md":""}}]),
            json!([{"name":"x"}]),
        ] {
            assert!(system_prompt(home, &json!({"skill_folders":bad}), true).is_err());
        }
    }

    #[test]
    fn skill_refs_are_loaded_from_the_cache_and_a_missing_entry_fails_the_turn() {
        let guard = Home(tempfile::tempdir().unwrap());
        let home = guard.0.path();
        let tree = SkillTree {
            name: "review".into(),
            description: Some("Configured".into()),
            files: [
                ("SKILL.md".to_owned(), "Steps".into()),
                (
                    "assets/logo.png".to_owned(),
                    kotoyose_domain::SkillContent::Binary(vec![0x89, 0, 255]),
                ),
            ]
            .into(),
        };
        let digest = tree.content_hash();
        let payload = json!({
            "prompts":["system"], "skills_mode":"index",
            "skill_refs":[{"name":"review","digest":digest,"description":"Configured"}]
        });
        // キャッシュに無ければ、SKILL.md の本文だけに黙って落とさずエラーにする。
        assert!(system_prompt(home, &payload, true).is_err());
        let root = skill_cache_dir(home);
        skills::materialize(&root, &tree).unwrap();
        let text = system_prompt(home, &payload, true).unwrap().unwrap();
        let dir = root.join(&digest).join("review");
        assert_eq!(
            text,
            format!(
                "system\n\n{}\n- review: Configured — {}",
                skills::INDEX_HEADER,
                dir.join("SKILL.md").display()
            )
        );
        assert_eq!(
            std::fs::read(dir.join("assets/logo.png")).unwrap(),
            [0x89, 0, 255]
        );
        for bad in [
            json!([{"name":"review","digest":"zz"}]),
            json!([{"name":"../x","digest":digest}]),
            json!("x"),
        ] {
            assert!(system_prompt(home, &json!({"skill_refs":bad}), true).is_err());
        }
    }
}
