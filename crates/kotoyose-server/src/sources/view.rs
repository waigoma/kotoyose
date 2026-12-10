//! Console へ返す取り込み元のビュー。永続レコードや取得結果をそのまま出さず、ここで形を決める。

use std::collections::{BTreeMap, BTreeSet};

use kotoyose_domain::{ConfigV2, McpServer};
use kotoyose_sources::{
    bundle::{Bundle, Ignored, Layout, SkillCandidate},
    marketplace::{Catalog, PluginSource},
    model::{
        CheckResult, Declined, DraftWarning, ItemKind, ItemRef, McpDraft, Pin, Provenance,
        Resolved, SourceRecord, SourceSpec, UpdateState,
    },
    tree::Skipped,
};
use serde::Serialize;
use serde_json::Value;

use super::owner;

/// 更新確認の結果。`state` の値は `UpdateState` のタグと同じ。
#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct CheckView {
    checked_at: chrono::DateTime<chrono::Utc>,
    #[serde(flatten)]
    state: UpdateState,
}

impl From<&CheckResult> for CheckView {
    fn from(check: &CheckResult) -> Self {
        Self {
            checked_at: check.checked_at,
            state: check.state.clone(),
        }
    }
}

fn state_tag(state: &UpdateState) -> &'static str {
    match state {
        UpdateState::UpToDate => "up_to_date",
        UpdateState::Available { .. } => "available",
        UpdateState::Unpinned { .. } => "unpinned",
        UpdateState::Unknown { .. } => "unknown",
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct ItemStatus {
    kind: ItemKind,
    name: String,
    present: bool,
    modified: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct DraftView {
    name: String,
    server: Value,
    warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum SourceKind {
    Imported,
    Declared,
}

#[derive(Debug, Serialize)]
pub(crate) struct SourceView {
    id: String,
    origin: SourceSpec,
    label: String,
    kind: SourceKind,
    version: Option<String>,
    installed_at: Option<chrono::DateTime<chrono::Utc>>,
    items: Vec<ItemStatus>,
    drafts: Vec<DraftView>,
    check: Option<CheckView>,
}

/// Skills / MCPs 一覧に出す、項目から見た取り込み元の要約。
#[derive(Debug, Serialize)]
pub(crate) struct ItemView {
    source_id: String,
    label: String,
    version: Option<String>,
    update: Option<&'static str>,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct ItemIndex {
    skills: BTreeMap<String, ItemView>,
    mcps: BTreeMap<String, ItemView>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ListView {
    storage: &'static str,
    sources: Vec<SourceView>,
    items: ItemIndex,
}

fn warning_text(warning: &DraftWarning) -> String {
    match warning {
        DraftWarning::Secret { name } => {
            format!("Uses secret '{name}'; create it in Secrets before enabling")
        }
        DraftWarning::PluginRoot => {
            "Refers to the plugin folder (CLAUDE_PLUGIN_ROOT), which is not available here".into()
        }
        DraftWarning::Variable { name } => {
            format!("Contains the variable ${{{name}}}; replace it with a value before enabling")
        }
        DraftWarning::InvalidVariable => "Contains a variable reference that cannot be used".into(),
        DraftWarning::OmittedFields => {
            "Some fields of the original definition were left out".into()
        }
        DraftWarning::NeedsRuntime { command } => {
            format!(
                "Needs '{command}' installed on this server; Kotoyose does not install packages"
            )
        }
    }
}

/// 管理 API 向けに伏せた MCP 定義 1 件。
fn masked_server(name: &str, server: &McpServer) -> Value {
    let one = BTreeMap::from([(name.to_owned(), server.clone())]);
    crate::mcp::masked_mcps(&one)
        .get_mut(name)
        .map(Value::take)
        .unwrap_or(Value::Null)
}

fn draft_view(draft: &McpDraft) -> DraftView {
    DraftView {
        name: draft.name.clone(),
        server: masked_server(&draft.name, &draft.server),
        warnings: draft.warnings.iter().map(warning_text).collect(),
    }
}

fn version_of(record: &SourceRecord) -> Option<String> {
    match &record.provenance {
        Provenance::Imported { resolved, .. } => Some(resolved.pin.display()),
        Provenance::Declared => None,
    }
}

fn present(config: &ConfigV2, item: &ItemRef) -> bool {
    match item.kind {
        ItemKind::Skill => config.skills.contains_key(&item.name),
        ItemKind::Mcp => config.mcps.contains_key(&item.name),
    }
}

/// `modified` は Library の内容が記録した digest と異なる管理スキルの名前。
pub(crate) fn source_view(
    record: &SourceRecord,
    config: &ConfigV2,
    modified: &BTreeSet<String>,
) -> SourceView {
    let (kind, installed_at) = match &record.provenance {
        Provenance::Imported { installed_at, .. } => (SourceKind::Imported, Some(*installed_at)),
        Provenance::Declared => (SourceKind::Declared, None),
    };
    SourceView {
        id: record.id.clone(),
        origin: record.origin.clone(),
        label: record.origin.label(),
        kind,
        version: version_of(record),
        installed_at,
        items: record
            .items
            .iter()
            .map(|item| ItemStatus {
                kind: item.kind.clone(),
                name: item.name.clone(),
                present: present(config, item),
                modified: item.kind == ItemKind::Skill && modified.contains(&item.name),
            })
            .collect(),
        drafts: record.drafts.iter().map(draft_view).collect(),
        check: record.last_check.as_ref().map(CheckView::from),
    }
}

/// 取り込み元から切り離した項目 (名前と種別だけを返す)。
#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct DetachedView {
    kind: ItemKind,
    name: String,
}

pub(crate) fn detached_view(items: &[ItemRef]) -> Vec<DetachedView> {
    items
        .iter()
        .map(|item| DetachedView {
            kind: item.kind.clone(),
            name: item.name.clone(),
        })
        .collect()
}

fn item_view(record: &SourceRecord) -> ItemView {
    ItemView {
        source_id: record.id.clone(),
        label: record.origin.label(),
        version: version_of(record),
        update: record
            .last_check
            .as_ref()
            .map(|check| state_tag(&check.state)),
    }
}

/// 同じ名前を複数のレコードが持つ場合は、先頭のレコードを正とする (`owner` と同じ規則)。
fn item_index(records: &[SourceRecord]) -> ItemIndex {
    let mut index = ItemIndex::default();
    for record in records {
        for item in &record.items {
            let bucket = match item.kind {
                ItemKind::Skill => &mut index.skills,
                ItemKind::Mcp => &mut index.mcps,
            };
            bucket
                .entry(item.name.clone())
                .or_insert_with(|| item_view(record));
        }
    }
    index
}

pub(crate) fn list_view(
    storage: &'static str,
    records: &[SourceRecord],
    config: &ConfigV2,
    modified: &BTreeMap<String, BTreeSet<String>>,
) -> ListView {
    let none = BTreeSet::new();
    ListView {
        storage,
        sources: records
            .iter()
            .map(|record| source_view(record, config, modified.get(&record.id).unwrap_or(&none)))
            .collect(),
        items: item_index(records),
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct CatalogPluginView {
    name: String,
    description: Option<String>,
    version: Option<String>,
    source: &'static str,
    supported: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct CatalogView {
    name: String,
    version: String,
    plugins: Vec<CatalogPluginView>,
}

fn plugin_source(source: &PluginSource) -> (&'static str, bool) {
    match source {
        PluginSource::Relative(_) => ("relative", true),
        PluginSource::Github { .. } => ("github", true),
        PluginSource::Npm { .. } => ("npm", true),
        PluginSource::Unsupported { .. } => ("unsupported", false),
    }
}

pub(crate) fn catalog_view(catalog: &Catalog, pin: &Pin) -> CatalogView {
    CatalogView {
        name: catalog.name.clone(),
        version: pin.display(),
        plugins: catalog
            .plugins
            .iter()
            .map(|plugin| {
                let (source, supported) = plugin_source(&plugin.source);
                CatalogPluginView {
                    name: plugin.name.clone(),
                    description: plugin.description.clone(),
                    version: plugin.version.clone(),
                    source,
                    supported,
                }
            })
            .collect(),
    }
}

/// プレビューの競合判定に使う現在の状態。
pub(crate) struct PreviewContext<'a> {
    pub config: &'a ConfigV2,
    pub records: &'a [SourceRecord],
    /// 更新プレビューの対象レコード。そのレコードが管理する項目は競合にしない。
    pub own: Option<&'a SourceRecord>,
    /// 対象レコードの管理スキルのうち、手元で編集されたもの。
    pub modified: &'a BTreeSet<String>,
    /// config に無いのに Library に文書が残っている名前。
    pub orphans: &'a BTreeSet<String>,
}

impl PreviewContext<'_> {
    fn owns(&self, kind: ItemKind, name: &str) -> bool {
        self.own.is_some_and(|record| {
            record
                .items
                .iter()
                .any(|item| item.kind == kind && item.name == name)
        })
    }

    fn skill_conflict(&self, skill: &SkillCandidate) -> Option<&'static str> {
        if let Some(conflict) = skill.conflict() {
            return Some(conflict);
        }
        if self.owns(ItemKind::Skill, &skill.name) {
            return None;
        }
        if owner(self.records, ItemKind::Skill, &skill.name).is_some() {
            return Some("other_source");
        }
        (self.config.skills.contains_key(&skill.name) || self.orphans.contains(&skill.name))
            .then_some("exists")
    }

    /// 初期選択。更新では、前回選ばれなかった候補だけを外す。
    fn declined(&self) -> Option<&Declined> {
        self.own.map(|record| &record.declined)
    }

    fn draft_conflict(&self, draft: &McpDraft) -> Option<&'static str> {
        (self.config.mcps.contains_key(&draft.name) && !self.owns(ItemKind::Mcp, &draft.name))
            .then_some("exists")
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct PreviewSkill {
    source_path: String,
    name: String,
    description: Option<String>,
    files: usize,
    bytes: usize,
    conflict: Option<&'static str>,
    modified: bool,
    /// 選択欄の初期値。
    selected: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct PreviewDraft {
    name: String,
    server: Value,
    warnings: Vec<String>,
    conflict: Option<&'static str>,
    /// 選択欄の初期値。
    selected: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct Note {
    path: String,
    reason: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct PreviewView {
    origin: SourceSpec,
    resolved: Resolved,
    version: String,
    layout: Layout,
    skills: Vec<PreviewSkill>,
    mcp_drafts: Vec<PreviewDraft>,
    ignored: Vec<Note>,
    skipped: Vec<Note>,
    existing_source_id: Option<String>,
}

fn ignored_note(item: &Ignored) -> Note {
    Note {
        path: item.path.clone(),
        reason: item.part.message(),
    }
}

fn skipped_note(item: &Skipped) -> Note {
    Note {
        path: item.path.clone(),
        reason: item.reason.message().to_owned(),
    }
}

pub(crate) fn preview_view(
    origin: SourceSpec,
    resolved: Resolved,
    bundle: &Bundle,
    ctx: &PreviewContext<'_>,
) -> PreviewView {
    let identity = origin.identity();
    let existing_source_id = ctx
        .records
        .iter()
        .find(|record| {
            matches!(record.provenance, Provenance::Imported { .. })
                && record.origin.identity() == identity
        })
        .map(|record| record.id.clone());
    PreviewView {
        version: resolved.pin.display(),
        origin,
        resolved,
        layout: bundle.layout,
        skills: bundle
            .skills
            .iter()
            .map(|skill| PreviewSkill {
                source_path: skill.source_path.clone(),
                name: skill.name.clone(),
                description: skill.description.clone(),
                files: skill.files.len(),
                bytes: skill.files.iter().map(|(_, text)| text.len()).sum(),
                conflict: ctx.skill_conflict(skill),
                modified: ctx.owns(ItemKind::Skill, &skill.name)
                    && ctx.modified.contains(&skill.name),
                selected: !ctx
                    .declined()
                    .is_some_and(|declined| declined.skill(&skill.source_path)),
            })
            .collect(),
        mcp_drafts: bundle
            .mcp_drafts
            .iter()
            .map(|draft| PreviewDraft {
                name: draft.name.clone(),
                server: masked_server(&draft.name, &draft.server),
                warnings: draft.warnings.iter().map(warning_text).collect(),
                conflict: ctx.draft_conflict(draft),
                selected: !ctx
                    .declined()
                    .is_some_and(|declined| declined.mcp_draft(&draft.name)),
            })
            .collect(),
        ignored: bundle.ignored.iter().map(ignored_note).collect(),
        skipped: bundle.skipped.iter().map(skipped_note).collect(),
        existing_source_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotoyose_domain::SkillDef;
    use kotoyose_sources::model::LocalSpec;
    use serde_json::json;

    fn to_json<T: Serialize>(value: &T) -> Value {
        json!(value)
    }

    fn origin() -> SourceSpec {
        SourceSpec::Local(LocalSpec { path: "/o".into() })
    }

    #[test]
    fn detached_view_drops_digests() {
        let items = [
            ItemRef {
                kind: ItemKind::Skill,
                name: "alpha".into(),
                digest: Some("sha".into()),
            },
            ItemRef {
                kind: ItemKind::Mcp,
                name: "srv".into(),
                digest: None,
            },
        ];
        assert_eq!(
            to_json(&detached_view(&items)),
            json!([{"kind": "skill", "name": "alpha"}, {"kind": "mcp", "name": "srv"}])
        );
    }

    fn record(id: &str, items: Vec<ItemRef>) -> SourceRecord {
        SourceRecord {
            id: id.into(),
            origin: origin(),
            provenance: Provenance::Imported {
                resolved: Resolved {
                    concrete: origin(),
                    pin: Pin::Content {
                        sha256: "abcdef0123456789".into(),
                    },
                    catalog_pin: None,
                },
                installed_at: chrono::Utc::now(),
            },
            items,
            drafts: vec![],
            last_check: None,
            declined: Default::default(),
        }
    }

    fn skill(name: &str) -> ItemRef {
        ItemRef {
            kind: ItemKind::Skill,
            name: name.into(),
            digest: None,
        }
    }

    fn candidate(name: &str) -> SkillCandidate {
        SkillCandidate {
            source_path: name.into(),
            name: name.into(),
            description: None,
            files: vec![],
        }
    }

    #[test]
    fn check_view_flattens_the_state_tag() {
        let check = CheckResult {
            checked_at: chrono::Utc::now(),
            state: UpdateState::Unknown {
                reason: "rate limited".into(),
            },
        };
        let value = to_json(&CheckView::from(&check));
        assert_eq!(value["state"], "unknown");
        assert_eq!(value["reason"], "rate limited");
        assert!(value["checked_at"].is_string());
        assert!(value.get("latest").is_none());
    }

    #[test]
    fn state_tag_matches_the_serialized_tag_for_every_state() {
        for state in [
            UpdateState::UpToDate,
            UpdateState::Available { latest: "2".into() },
            UpdateState::Unpinned { latest: "2".into() },
            UpdateState::Unknown { reason: "r".into() },
        ] {
            assert_eq!(json!(state)["state"], state_tag(&state));
        }
    }

    #[test]
    fn item_index_keeps_the_first_owner_of_a_name() {
        let records = [
            record("first", vec![skill("alpha")]),
            record("second", vec![skill("alpha"), skill("beta")]),
        ];
        let index = item_index(&records);
        assert_eq!(index.skills["alpha"].source_id, "first");
        assert_eq!(index.skills["beta"].source_id, "second");
        assert!(index.mcps.is_empty());
    }

    #[test]
    fn modified_applies_to_skills_only_and_present_follows_config() {
        let mut config = ConfigV2::default();
        config.skills.insert("alpha".into(), SkillDef::default());
        let mut rec = record("r", vec![skill("alpha"), skill("gone")]);
        rec.items.push(ItemRef {
            kind: ItemKind::Mcp,
            name: "alpha".into(),
            digest: None,
        });
        let modified = BTreeSet::from(["alpha".to_owned()]);
        let view = to_json(&source_view(&rec, &config, &modified));
        assert_eq!(view["items"][0]["modified"], true);
        assert_eq!(view["items"][0]["present"], true);
        assert_eq!(view["items"][1]["present"], false);
        assert_eq!(view["items"][2]["modified"], false);
        assert_eq!(view["items"][2]["present"], false);
    }

    #[test]
    fn every_warning_has_text_naming_its_subject() {
        let named = [
            DraftWarning::Secret { name: "KEY".into() },
            DraftWarning::Variable { name: "VAR".into() },
            DraftWarning::NeedsRuntime {
                command: "npx".into(),
            },
        ];
        for (warning, subject) in named.iter().zip(["KEY", "VAR", "npx"]) {
            assert!(warning_text(warning).contains(subject));
        }
        for warning in [
            DraftWarning::PluginRoot,
            DraftWarning::InvalidVariable,
            DraftWarning::OmittedFields,
        ] {
            assert!(!warning_text(&warning).is_empty());
        }
    }

    #[test]
    fn masked_server_hides_direct_header_values() {
        let server = McpServer::Http {
            url: "https://example.test".into(),
            headers: [("X-Key".to_owned(), "plain".to_owned())].into(),
        };
        let value = masked_server("srv", &server);
        assert_eq!(value["headers"]["X-Key"], "***");
    }

    #[test]
    fn skill_conflict_order_is_invalid_own_other_exists() {
        let mut config = ConfigV2::default();
        config.skills.insert("mine".into(), SkillDef::default());
        config.skills.insert("theirs".into(), SkillDef::default());
        config.skills.insert("loose".into(), SkillDef::default());
        let own = record("own", vec![skill("mine")]);
        let other = record("other", vec![skill("theirs")]);
        let records = [own.clone(), other];
        let orphans = BTreeSet::from(["orphan".to_owned()]);
        let modified = BTreeSet::new();
        let ctx = PreviewContext {
            config: &config,
            records: &records,
            own: Some(&own),
            modified: &modified,
            orphans: &orphans,
        };
        assert_eq!(
            ctx.skill_conflict(&candidate("bad name")),
            Some("invalid_name")
        );
        assert_eq!(ctx.skill_conflict(&candidate("mine")), None);
        assert_eq!(
            ctx.skill_conflict(&candidate("theirs")),
            Some("other_source")
        );
        assert_eq!(ctx.skill_conflict(&candidate("loose")), Some("exists"));
        assert_eq!(ctx.skill_conflict(&candidate("orphan")), Some("exists"));
        assert_eq!(ctx.skill_conflict(&candidate("fresh")), None);

        // 対象レコードを指定しなければ、同じレコードの項目も他の取り込み元として扱う。
        let ctx = PreviewContext { own: None, ..ctx };
        assert_eq!(ctx.skill_conflict(&candidate("mine")), Some("other_source"));
    }

    #[test]
    fn draft_conflict_ignores_mcps_owned_by_the_target_record() {
        let mut config = ConfigV2::default();
        for name in ["owned", "loose"] {
            config.mcps.insert(
                name.into(),
                McpServer::Stdio {
                    command: "run".into(),
                    args: vec![],
                    env: Default::default(),
                },
            );
        }
        let mut own = record("own", vec![]);
        own.items.push(ItemRef {
            kind: ItemKind::Mcp,
            name: "owned".into(),
            digest: None,
        });
        let (modified, orphans) = (BTreeSet::new(), BTreeSet::new());
        let records = [own.clone()];
        let ctx = PreviewContext {
            config: &config,
            records: &records,
            own: Some(&own),
            modified: &modified,
            orphans: &orphans,
        };
        let draft = |name: &str| McpDraft {
            name: name.into(),
            server: McpServer::Stdio {
                command: "run".into(),
                args: vec![],
                env: Default::default(),
            },
            warnings: vec![],
        };
        assert_eq!(ctx.draft_conflict(&draft("owned")), None);
        assert_eq!(ctx.draft_conflict(&draft("loose")), Some("exists"));
        assert_eq!(ctx.draft_conflict(&draft("new")), None);
    }

    #[test]
    fn update_preview_preselects_everything_except_declined_candidates() {
        let config = ConfigV2::default();
        let mut own = record("own", vec![]);
        own.declined = Declined {
            skills: vec!["skipped".into()],
            mcp_drafts: vec!["off".into()],
        };
        let records = [own.clone()];
        let (modified, orphans) = (BTreeSet::new(), BTreeSet::new());
        let ctx = PreviewContext {
            config: &config,
            records: &records,
            own: Some(&own),
            modified: &modified,
            orphans: &orphans,
        };
        let draft = |name: &str| McpDraft {
            name: name.into(),
            server: McpServer::Stdio {
                command: "run".into(),
                args: vec![],
                env: Default::default(),
            },
            warnings: vec![],
        };
        let bundle = Bundle {
            layout: kotoyose_sources::bundle::Layout::SkillCollection,
            skills: vec![candidate("kept"), candidate("skipped"), candidate("fresh")],
            mcp_drafts: vec![draft("on"), draft("off")],
            ignored: vec![],
            skipped: vec![],
        };
        let resolved = Resolved {
            concrete: origin(),
            pin: Pin::Content {
                sha256: "abcdef0123456789".into(),
            },
            catalog_pin: None,
        };
        let view = json!(preview_view(origin(), resolved.clone(), &bundle, &ctx));
        let selected = |list: &str| -> Vec<(String, bool)> {
            view[list]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| {
                    (
                        item["name"].as_str().unwrap().to_owned(),
                        item["selected"].as_bool().unwrap(),
                    )
                })
                .collect()
        };
        assert_eq!(
            selected("skills"),
            [
                ("kept".into(), true),
                ("skipped".into(), false),
                ("fresh".into(), true)
            ]
        );
        assert_eq!(
            selected("mcp_drafts"),
            [("on".into(), true), ("off".into(), false)]
        );

        // 新規追加のプレビューは、すべて選んだ状態で始める。
        let ctx = PreviewContext { own: None, ..ctx };
        let view = json!(preview_view(origin(), resolved, &bundle, &ctx));
        assert_eq!(view["skills"][1]["selected"], true);
        assert_eq!(view["mcp_drafts"][1]["selected"], true);
    }

    #[test]
    fn plugin_source_marks_only_unsupported_as_unsupported() {
        assert_eq!(
            plugin_source(&PluginSource::Relative("./p".into())),
            ("relative", true)
        );
        assert_eq!(
            plugin_source(&PluginSource::Npm {
                package: "p".into(),
                version: None
            }),
            ("npm", true)
        );
        assert_eq!(
            plugin_source(&PluginSource::Unsupported { kind: "url".into() }),
            ("unsupported", false)
        );
    }
}
