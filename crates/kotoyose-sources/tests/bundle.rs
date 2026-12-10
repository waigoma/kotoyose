use kotoyose_domain::SkillContent;
use kotoyose_sources::{
    bundle::{Layout, LayoutHint, PluginPart, interpret, parse_frontmatter},
    error::SourceError,
    policy::Limits,
    tree::{FileTree, SkipReason, Skipped},
};

fn tree(files: &[(&str, &str)]) -> FileTree {
    let mut tree = FileTree::default();
    for (path, text) in files {
        tree.insert((*path).into(), text.as_bytes().to_vec());
    }
    tree
}

#[test]
fn single_skill_root_uses_frontmatter_name() {
    let bundle = interpret(
        tree(&[
            (
                "SKILL.md",
                "---\r\nname: custom\r\ndescription: ' Hello '\r\n---\r\nBody",
            ),
            ("nested/SKILL.md", ""),
        ]),
        vec![],
        LayoutHint::Auto,
        "fallback",
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(bundle.layout, Layout::SingleSkill);
    assert_eq!(serde_json::to_value(bundle.layout).unwrap(), "single_skill");
    assert_eq!(bundle.skills.len(), 1);
    assert_eq!(bundle.skills[0].name, "custom");
    assert_eq!(bundle.skills[0].description.as_deref(), Some("Hello"));
    assert_eq!(bundle.skills[0].source_path, "");
}

#[test]
fn skill_collection_finds_each_skill_dir() {
    let bundle = interpret(
        tree(&[
            ("skills/z/SKILL.md", "---\nname: bad name\n---"),
            ("a/SKILL.md", ""),
            ("deep/nested/SKILL.md", ""),
        ]),
        vec![],
        LayoutHint::Auto,
        "fallback",
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(bundle.layout, Layout::SkillCollection);
    assert_eq!(
        bundle
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>(),
        ["a", "z"]
    );
    assert_eq!(bundle.skills[1].source_path, "skills/z");
    assert_eq!(bundle.skills[1].conflict(), None);
}

#[test]
fn plugin_layout_collects_skills_and_ignored_parts() {
    let bundle = interpret(
        tree(&[
            (".claude-plugin/plugin.json", r#"{"lspServers":{}}"#),
            ("SKILL.md", ""),
            ("skills/a/SKILL.md", ""),
            ("outside/SKILL.md", ""),
            ("commands/x.md", ""),
            ("agents/x.md", ""),
            ("hooks/config.json", ""),
            ("output-styles/x.md", ""),
        ]),
        vec![],
        LayoutHint::Auto,
        "fallback",
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(bundle.layout, Layout::ClaudePlugin);
    assert_eq!(bundle.skills.len(), 1);
    assert_eq!(bundle.skills[0].name, "a");
    assert_eq!(
        bundle
            .ignored
            .iter()
            .map(|item| &item.part)
            .collect::<Vec<_>>(),
        [
            &PluginPart::Commands,
            &PluginPart::Agents,
            &PluginPart::Hooks,
            &PluginPart::OutputStyles,
            &PluginPart::LspServers
        ]
    );
    assert!(
        bundle
            .ignored
            .iter()
            .all(|item| !item.path.is_empty() && !item.part.message().is_empty())
    );
}

#[test]
fn plugin_json_custom_skill_paths() {
    for paths in [r#""./custom/""#, r#"["./custom/", "custom/a", "custom/b"]"#] {
        let manifest = format!(r#"{{"skills":{paths}}}"#);
        let bundle = interpret(
            tree(&[
                (".claude-plugin/plugin.json", &manifest),
                ("custom/a/SKILL.md", ""),
                ("custom/b/SKILL.md", ""),
                ("skills/default/SKILL.md", ""),
            ]),
            vec![],
            LayoutHint::Auto,
            "fallback",
            &Limits::DEFAULT,
        )
        .unwrap();
        assert_eq!(
            bundle
                .skills
                .iter()
                .map(|skill| skill.name.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
    }
}

#[test]
fn plugin_hint_uses_default_skill_directory() {
    let bundle = interpret(
        tree(&[("skills/a/SKILL.md", "")]),
        vec![],
        LayoutHint::Plugin,
        "fallback",
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(bundle.layout, Layout::ClaudePlugin);
    assert_eq!(bundle.skills[0].name, "a");
}

#[test]
fn invalid_derived_name_is_a_conflict() {
    let bundle = interpret(
        tree(&[("SKILL.md", "---\nname: bad name\n---")]),
        vec![],
        LayoutHint::Auto,
        "bad folder",
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(bundle.skills[0].name, "bad folder");
    assert_eq!(bundle.skills[0].conflict(), Some("invalid_name"));
}

#[test]
fn non_utf8_skill_file_is_kept_as_binary() {
    let mut tree = tree(&[("skills/a/SKILL.md", ""), ("skills/a/z.txt", "z")]);
    tree.insert("skills/a/b.bin".into(), vec![255]);
    tree.insert("skills/a/nul.txt".into(), b"a\0b".to_vec());
    let earlier = Skipped {
        path: "link".into(),
        reason: SkipReason::Link,
    };
    let bundle = interpret(
        tree,
        vec![earlier.clone()],
        LayoutHint::Auto,
        "fallback",
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(bundle.skipped, [earlier]);
    assert_eq!(
        bundle.skills[0].files,
        [
            ("SKILL.md".into(), "".into()),
            ("b.bin".into(), SkillContent::Binary(vec![255])),
            ("nul.txt".into(), SkillContent::Binary(b"a\0b".to_vec())),
            ("z.txt".into(), "z".into())
        ]
    );
}

/// スキル内の階層の上限 (`depth`) は、ソースのルートではなくスキルのルートから数える。
#[test]
fn skill_depth_is_counted_from_the_skill_root() {
    let kept = "skills/kit/a/b/c/d/e/f/g/kept.md";
    let deep = "skills/kit/a/b/c/d/e/f/g/h/deep.md";
    let bundle = interpret(
        tree(&[("skills/kit/SKILL.md", "# Kit"), (kept, "k"), (deep, "d")]),
        vec![],
        LayoutHint::Auto,
        "fallback",
        &Limits::DEFAULT,
    )
    .unwrap();
    let paths: Vec<_> = bundle.skills[0]
        .files
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(paths, ["SKILL.md", "a/b/c/d/e/f/g/kept.md"]);
    assert_eq!(
        bundle.skipped,
        [Skipped {
            path: deep.into(),
            reason: SkipReason::TooDeep,
        }]
    );
}

#[test]
fn no_skill_found_is_invalid() {
    assert!(
        matches!(interpret(tree(&[("deep/nested/SKILL.md", "")]), vec![],
        LayoutHint::Auto, "fallback", &Limits::DEFAULT),
        Err(SourceError::Invalid(message)) if message == "no SKILL.md or .claude-plugin/plugin.json under the selected folder")
    );
}

#[test]
fn file_count_limit_includes_skill_markdown() {
    let limits = Limits {
        files_per_skill: 1,
        ..Limits::DEFAULT
    };
    assert!(
        interpret(
            tree(&[("SKILL.md", "")]),
            vec![],
            LayoutHint::Auto,
            "demo",
            &limits
        )
        .is_ok()
    );
    assert!(
        matches!(interpret(tree(&[("SKILL.md", ""), ("extra", "")]), vec![],
        LayoutHint::Auto, "demo", &limits), Err(SourceError::TooLarge(message))
        if message == "skill demo has more than 1 files")
    );
}

#[test]
fn frontmatter_requires_delimiters_and_valid_yaml() {
    for text in [
        "body\n---\nname: x\n---",
        "---\nname: x",
        "---\nname: x\ndescription: [\n---",
    ] {
        let parsed = parse_frontmatter(text);
        assert_eq!((parsed.name, parsed.description), (None, None));
    }
    let description = "猫".repeat(1025);
    let parsed = parse_frontmatter(&format!("---\nname: 123\ndescription: {description}\n---"));
    assert_eq!(parsed.name, None);
    assert_eq!(parsed.description.unwrap(), "猫".repeat(1024));
}

#[test]
fn invalid_plugin_settings_are_rejected() {
    for (manifest, expected) in [
        ("{", "invalid .claude-plugin/plugin.json"),
        (r#"{"skills":42}"#, "invalid .claude-plugin/plugin.json"),
        (r#"{"skills":"../outside"}"#, "invalid plugin skills path"),
        (r#"{"skills":"/"}"#, "invalid plugin skills path"),
    ] {
        assert!(matches!(
            interpret(tree(&[(".claude-plugin/plugin.json", manifest)]), vec![],
                LayoutHint::Auto, "fallback", &Limits::DEFAULT),
            Err(SourceError::Invalid(message)) if message == expected
        ));
    }
}

#[test]
fn non_utf8_skill_markdown_cannot_form_a_candidate() {
    let mut tree = FileTree::default();
    tree.insert("SKILL.md".into(), vec![255]);
    let bundle = interpret(tree, vec![], LayoutHint::Auto, "fallback", &Limits::DEFAULT).unwrap();
    assert!(bundle.skills.is_empty());
    assert_eq!(
        bundle.skipped,
        [Skipped {
            path: "SKILL.md".into(),
            reason: SkipReason::NotUtf8
        }]
    );
}

#[test]
fn frontmatter_accepts_bom_and_trailing_delimiter_spaces() {
    let parsed = parse_frontmatter("\u{feff}---  \r\nname: demo\r\n---  \r\nBody");
    assert_eq!(parsed.name.as_deref(), Some("demo"));
}

#[test]
fn skills_directory_is_reserved_in_collections() {
    let bundle = interpret(
        tree(&[("skills/SKILL.md", ""), ("skills/demo/SKILL.md", "")]),
        vec![],
        LayoutHint::Auto,
        "fallback",
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(bundle.skills.len(), 1);
    assert_eq!(bundle.skills[0].source_path, "skills/demo");
    assert!(matches!(
        interpret(
            tree(&[("skills/SKILL.md", "")]),
            vec![],
            LayoutHint::Auto,
            "fallback",
            &Limits::DEFAULT
        ),
        Err(SourceError::Invalid(_))
    ));
}

#[test]
fn invalid_directory_name_is_a_conflict() {
    let bundle = interpret(
        tree(&[("skills/bad name/SKILL.md", "")]),
        vec![],
        LayoutHint::Auto,
        "fallback",
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(bundle.skills[0].name, "bad name");
    assert_eq!(bundle.skills[0].conflict(), Some("invalid_name"));
}

#[test]
fn plugin_skills_dot_paths_select_the_root() {
    for path in [".", "./"] {
        let manifest = format!(r#"{{"skills":"{path}"}}"#);
        let bundle = interpret(
            tree(&[
                (".claude-plugin/plugin.json", &manifest),
                ("SKILL.md", ""),
                ("other/SKILL.md", ""),
            ]),
            vec![],
            LayoutHint::Plugin,
            "fallback",
            &Limits::DEFAULT,
        )
        .unwrap();
        assert_eq!(bundle.skills.len(), 1);
        assert_eq!(bundle.skills[0].source_path, "");
    }
}

#[test]
fn file_count_limit_uses_source_path_for_invalid_skill_names() {
    let limits = Limits {
        files_per_skill: 1,
        ..Limits::DEFAULT
    };
    for label in [".", "skills/bad name"] {
        let files = [
            (format!("{label}/SKILL.md"), ""),
            (format!("{label}/extra"), ""),
        ];
        let tree = tree(
            &files
                .each_ref()
                .map(|(path, text)| (path.trim_start_matches("./"), *text)),
        );
        assert!(
            matches!(interpret(tree, vec![], LayoutHint::Auto, "bad name", &limits),
            Err(SourceError::TooLarge(message)) if message == format!("skill {label} has more than 1 files"))
        );
    }
}
