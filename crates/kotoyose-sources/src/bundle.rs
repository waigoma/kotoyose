//! 選別済みのファイルからスキルとプラグインの構成を読み取る。

use std::collections::BTreeSet;

use kotoyose_domain::{SkillContent, config::valid_slug};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    error::SourceError,
    mcp_json::plugin_mcp_drafts,
    model::McpDraft,
    policy::Limits,
    tree::{FileTree, SkipReason, Skipped},
};

const SKILL_FILE: &str = "SKILL.md";
const PLUGIN_MANIFEST: &str = ".claude-plugin/plugin.json";
const NO_LAYOUT: &str = "no SKILL.md or .claude-plugin/plugin.json under the selected folder";
const DESCRIPTION_CHARS: usize = 1024;

/// 呼び出し元が指定するレイアウト判定のヒント。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutHint {
    Auto,
    Plugin,
}

/// 選択したフォルダー内のソース構成。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    ClaudePlugin,
    SingleSkill,
    SkillCollection,
}

/// プレビューに表示するスキル候補。
#[derive(Debug)]
pub struct SkillCandidate {
    /// 選択したフォルダーからの相対ディレクトリ。ルートは空文字。
    pub source_path: String,
    pub name: String,
    pub description: Option<String>,
    /// スキルディレクトリからの相対パス順のファイル。UTF-8 でないファイルはバイナリとして保持する。
    pub files: Vec<(String, SkillContent)>,
}

impl SkillCandidate {
    /// インストール前に改名を必要とする名前の競合を返す。
    pub fn conflict(&self) -> Option<&'static str> {
        (!valid_slug(&self.name)).then_some("invalid_name")
    }
}

/// 取り込み対象外のプラグイン構成要素。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginPart {
    Commands,
    Agents,
    Hooks,
    OutputStyles,
    LspServers,
    McpServer { name: String, reason: String },
}

impl PluginPart {
    /// プレビューに表示する英語の説明。
    pub fn message(&self) -> String {
        match self {
            Self::Commands => "Commands are not imported".into(),
            Self::Agents => "Agents are not imported".into(),
            Self::Hooks => "Hooks are not imported".into(),
            Self::OutputStyles => "Output styles are not imported".into(),
            Self::LspServers => "LSP servers are not imported".into(),
            Self::McpServer { name, reason } => format!("MCP server {name}: {reason}"),
        }
    }
}

/// 取り込み対象外の構成要素とその位置。
#[derive(Debug)]
pub struct Ignored {
    pub path: String,
    pub part: PluginPart,
}

/// バンドルから読み取ったプレビューの材料。
#[derive(Debug)]
pub struct Bundle {
    pub layout: Layout,
    pub skills: Vec<SkillCandidate>,
    pub mcp_drafts: Vec<McpDraft>,
    pub ignored: Vec<Ignored>,
    pub skipped: Vec<Skipped>,
}

/// SKILL.md のメタデータ。文字列として読み取れる項目だけを保持する。
#[derive(Debug, Default)]
pub struct Frontmatter {
    pub name: Option<String>,
    pub description: Option<String>,
}

/// 先頭と終端の区切り行の間を YAML として読み取る。
/// 区切りの欠落や不正な YAML では空のメタデータを返す。
pub fn parse_frontmatter(text: &str) -> Frontmatter {
    let mut lines = text.strip_prefix('\u{feff}').unwrap_or(text).lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Frontmatter::default();
    }
    let mut yaml = String::new();
    for line in lines {
        if line.trim_end() == "---" {
            let Ok(value) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&yaml) else {
                break;
            };
            return Frontmatter {
                name: value["name"].as_str().map(str::to_owned),
                description: value["description"]
                    .as_str()
                    .map(|text| text.trim().chars().take(DESCRIPTION_CHARS).collect()),
            };
        }
        yaml.push_str(line);
        yaml.push('\n');
    }
    Frontmatter::default()
}

fn is_collection_dir(dir: &str) -> bool {
    match dir.split_once('/') {
        Some(("skills", name)) => !name.contains('/'),
        Some(_) => false,
        None => !matches!(dir, "" | "skills"),
    }
}

type LayoutRule = (Layout, fn(&FileTree, &LayoutHint) -> bool);

const LAYOUT_RULES: &[LayoutRule] = &[
    (Layout::ClaudePlugin, |tree, hint| {
        *hint == LayoutHint::Plugin || tree.get(PLUGIN_MANIFEST).is_some()
    }),
    (Layout::SingleSkill, |tree, _| {
        tree.get(SKILL_FILE).is_some()
    }),
    (Layout::SkillCollection, |tree, _| {
        tree.dirs_containing(SKILL_FILE)
            .iter()
            .any(|dir| is_collection_dir(dir))
    }),
];

#[derive(Deserialize)]
#[serde(untagged)]
enum SkillPaths {
    One(String),
    Many(Vec<String>),
}

#[derive(Default, Deserialize)]
struct PluginManifest {
    skills: Option<SkillPaths>,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

fn direct_child(parent: &str, dir: &str) -> bool {
    let relative = if parent.is_empty() {
        Some(dir)
    } else {
        dir.strip_prefix(parent)
            .and_then(|tail| tail.strip_prefix('/'))
    };
    relative.is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

fn plugin_skill_dirs(
    manifest: PluginManifest,
    all_dirs: &[String],
) -> Result<BTreeSet<String>, SourceError> {
    let paths = match manifest.skills {
        Some(SkillPaths::One(path)) => vec![path],
        Some(SkillPaths::Many(paths)) => paths,
        None => vec!["skills".into()],
    };
    let mut dirs = BTreeSet::new();
    for path in paths {
        let root = path.trim_start_matches("./").trim_end_matches('/');
        let root = match root {
            "." => "",
            _ => root,
        };
        if path.is_empty()
            || path.starts_with('/')
            || (!root.is_empty()
                && root.split('/').any(|part| {
                    part.is_empty()
                        || part == "."
                        || part == ".."
                        || part.trim() != part
                        || part
                            .chars()
                            .any(|c| c == ':' || c == '\\' || c.is_control())
                }))
        {
            return Err(SourceError::Invalid("invalid plugin skills path".into()));
        }
        if let Ok(index) = all_dirs.binary_search_by(|dir| dir.as_str().cmp(root)) {
            dirs.insert(all_dirs[index].clone());
        } else {
            dirs.extend(
                all_dirs
                    .iter()
                    .filter(|dir| direct_child(root, dir))
                    .cloned(),
            );
        }
    }
    Ok(dirs)
}

fn ignored_parts(tree: &FileTree, manifest: &PluginManifest) -> Vec<Ignored> {
    let mut ignored: Vec<_> = [
        ("commands/", PluginPart::Commands),
        ("agents/", PluginPart::Agents),
        ("hooks/", PluginPart::Hooks),
        ("output-styles/", PluginPart::OutputStyles),
    ]
    .into_iter()
    .filter(|(prefix, _)| tree.paths().any(|path| path.starts_with(prefix)))
    .map(|(path, part)| Ignored {
        path: path.into(),
        part,
    })
    .collect();
    if manifest.extra.contains_key("lspServers") {
        ignored.push(Ignored {
            path: PLUGIN_MANIFEST.into(),
            part: PluginPart::LspServers,
        });
    }
    ignored
}

fn skill_candidate(
    tree: &FileTree,
    dir: String,
    fallback_name: &str,
    limits: &Limits,
    skipped: &mut Vec<Skipped>,
) -> Result<Option<SkillCandidate>, SourceError> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let subtree = tree.subtree(&dir);
    let files: Vec<_> = subtree
        .paths()
        .filter(|relative| {
            // スキル内の階層はスキルのルートから数える (Library の格納上限と同じ基準)。
            let fits = relative.split('/').count() <= limits.depth;
            if !fits {
                skipped.push(Skipped {
                    path: format!("{prefix}{relative}"),
                    reason: SkipReason::TooDeep,
                });
            }
            fits
        })
        .map(|relative| {
            let bytes = subtree.get(relative).expect("enumerated file exists");
            (
                relative.to_owned(),
                SkillContent::from_bytes(bytes.to_vec()),
            )
        })
        .collect();
    let Some((_, main)) = files.iter().find(|(path, _)| path == SKILL_FILE) else {
        return Ok(None);
    };
    // SKILL.md は UTF-8 テキストでなければならない。読めない場合はスキルとして扱わない。
    let Some(text) = main.as_text() else {
        skipped.push(Skipped {
            path: format!("{prefix}{SKILL_FILE}"),
            reason: SkipReason::NotUtf8,
        });
        return Ok(None);
    };
    let Frontmatter { name, description } = parse_frontmatter(text);
    let name = name.filter(|name| valid_slug(name)).unwrap_or_else(|| {
        if dir.is_empty() {
            fallback_name.to_owned()
        } else {
            dir.rsplit('/').next().unwrap_or(&dir).to_owned()
        }
    });
    if files.len() > limits.files_per_skill {
        let label = if valid_slug(&name) {
            &name
        } else if dir.is_empty() {
            "."
        } else {
            &dir
        };
        return Err(SourceError::TooLarge(format!(
            "skill {label} has more than {} files",
            limits.files_per_skill
        )));
    }
    Ok(Some(SkillCandidate {
        source_path: dir,
        name,
        description,
        files,
    }))
}

/// 選別済みのツリーを解釈する。ルートの名前は呼び出し元の候補名で補う。
/// 未対応のレイアウト、不正なプラグイン設定、ファイル数超過はエラーを返す。
pub fn interpret(
    tree: FileTree,
    mut skipped: Vec<Skipped>,
    hint: LayoutHint,
    fallback_name: &str,
    limits: &Limits,
) -> Result<Bundle, SourceError> {
    let layout = LAYOUT_RULES
        .iter()
        .find(|(_, rule)| rule(&tree, &hint))
        .map(|(layout, _)| *layout)
        .ok_or_else(|| SourceError::Invalid(NO_LAYOUT.into()))?;
    let all_dirs = tree.dirs_containing(SKILL_FILE);
    let (dirs, ignored, mcp_drafts) = match layout {
        Layout::ClaudePlugin => {
            let invalid_manifest =
                |_| SourceError::Invalid("invalid .claude-plugin/plugin.json".into());
            let value: Option<Value> = tree
                .get(PLUGIN_MANIFEST)
                .map(serde_json::from_slice)
                .transpose()
                .map_err(invalid_manifest)?;
            let manifest = match &value {
                Some(value) => PluginManifest::deserialize(value).map_err(invalid_manifest)?,
                None => PluginManifest::default(),
            };
            let mut ignored = ignored_parts(&tree, &manifest);
            let (drafts, mcp_ignored) = plugin_mcp_drafts(&tree, value.as_ref());
            ignored.extend(mcp_ignored);
            (plugin_skill_dirs(manifest, &all_dirs)?, ignored, drafts)
        }
        Layout::SingleSkill => (BTreeSet::from([String::new()]), Vec::new(), Vec::new()),
        Layout::SkillCollection => (
            all_dirs
                .into_iter()
                .filter(|dir| is_collection_dir(dir))
                .collect(),
            Vec::new(),
            Vec::new(),
        ),
    };
    let mut skills = Vec::new();
    for dir in dirs {
        if let Some(skill) = skill_candidate(&tree, dir, fallback_name, limits, &mut skipped)? {
            skills.push(skill);
        }
    }
    Ok(Bundle {
        layout,
        skills,
        mcp_drafts,
        ignored,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_layout_collects_skills_drafts_and_ignored_parts() {
        let mut tree = FileTree::default();
        tree.insert(
            ".mcp.json".into(),
            br#"{"fallback":{"command":"run"}}"#.to_vec(),
        );
        tree.insert(
            PLUGIN_MANIFEST.into(),
            br#"{"mcpServers":{"chosen":{"command":"run"},"ignored":{"type":"ws"}}}"#.to_vec(),
        );
        tree.insert("skills/demo/SKILL.md".into(), b"# Demo".to_vec());
        tree.insert("commands/demo.md".into(), b"# Demo".to_vec());

        let bundle = interpret(tree, Vec::new(), LayoutHint::Auto, "demo", &Limits::DEFAULT)
            .expect("valid plugin");
        assert_eq!(bundle.skills[0].name, "demo");
        assert_eq!(bundle.mcp_drafts.len(), 1);
        assert_eq!(bundle.mcp_drafts[0].name, "chosen");
        assert_eq!(bundle.ignored.len(), 2);
        assert!(
            bundle
                .ignored
                .iter()
                .any(|item| item.part == PluginPart::Commands)
        );
        assert!(bundle.ignored.iter().any(|item| item.path == PLUGIN_MANIFEST && matches!(&item.part, PluginPart::McpServer { name, .. } if name == "ignored")));
    }
}
