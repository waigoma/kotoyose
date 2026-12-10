use std::collections::{BTreeMap, BTreeSet};

use axum::http::StatusCode;
use kotoyose_domain::{
    ConfigV2,
    config::{SkillDef, valid_slug},
};
use kotoyose_sources::{
    bundle::{Bundle, SkillCandidate},
    model::{
        Declined, ItemKind, ItemRef, McpDraft, Provenance, Resolved, SourceRecord, SourceSpec,
    },
};
use serde::Deserialize;

pub(crate) use super::declared::{clear_declared_origin, set_declared_origin};
pub(crate) use super::drafts::{discard_draft, enable_draft};
use super::{
    find, load_all, skill_digest,
    tagging::tag_items,
    transaction::{Change, LibraryWrite, commit, library_files},
};
use crate::{error::AppError, state::AppState};

#[derive(Deserialize)]
pub(crate) struct SkillPick {
    pub source_path: String,
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct Selection {
    pub skills: Vec<SkillPick>,
    pub mcp_drafts: Vec<String>,
}

impl Selection {
    /// バンドルの候補のうち、この選択に含まれないもの。
    fn declined(&self, bundle: &Bundle) -> Declined {
        Declined {
            skills: bundle
                .skills
                .iter()
                .map(|skill| &skill.source_path)
                .filter(|path| !self.skills.iter().any(|pick| &pick.source_path == *path))
                .cloned()
                .collect(),
            mcp_drafts: bundle
                .mcp_drafts
                .iter()
                .map(|draft| &draft.name)
                .filter(|name| !self.mcp_drafts.contains(name))
                .cloned()
                .collect(),
        }
    }
}

/// 手元で編集されたスキルを更新で扱う方法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LocalChanges {
    Keep,
    Overwrite,
}

struct SelectedSkill<'a> {
    name: &'a str,
    candidate: &'a SkillCandidate,
}

/// 取り込み先の名前が config に無いのに Library に文書が残っている (孤児) 名前。
/// 自分のレコードが管理する名前は上書きしてよいので除く。
async fn orphan_names(
    state: &AppState,
    config: &ConfigV2,
    picks: &[SkillPick],
    owned: &BTreeSet<&str>,
) -> Result<BTreeSet<String>, AppError> {
    let mut orphans = BTreeSet::new();
    for pick in picks {
        let name = pick.name.as_str();
        if valid_slug(name)
            && !config.skills.contains_key(name)
            && !owned.contains(name)
            && !library_files(state, name).await?.is_empty()
        {
            orphans.insert(pick.name.clone());
        }
    }
    Ok(orphans)
}

/// 同名の競合を検出する。`owned` は呼び出し元のレコードが管理する名前 (上書きしてよい)。
fn select_skills<'a>(
    config: &ConfigV2,
    bundle: &'a Bundle,
    picks: &'a [SkillPick],
    owned: &BTreeSet<&str>,
    orphans: &BTreeSet<String>,
) -> Result<Vec<SelectedSkill<'a>>, AppError> {
    let mut names = BTreeSet::new();
    let mut conflicts = BTreeSet::new();
    let mut skills = Vec::with_capacity(picks.len());
    for pick in picks {
        let name = pick.name.as_str();
        if !valid_slug(name) {
            return Err(AppError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid skill name",
            ));
        }
        if !names.insert(name)
            || (config.skills.contains_key(name) && !owned.contains(name))
            || orphans.contains(name)
        {
            conflicts.insert(name);
        }
        let candidate = bundle
            .skills
            .iter()
            .find(|skill| skill.source_path == pick.source_path)
            .ok_or_else(|| {
                AppError::new(StatusCode::UNPROCESSABLE_ENTITY, "unknown skill selection")
            })?;
        skills.push(SelectedSkill { name, candidate });
    }
    if !conflicts.is_empty() {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            format!(
                "skills already exist: {}",
                conflicts.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    Ok(skills)
}

fn select_drafts(bundle: &Bundle, names: &[String]) -> Result<Vec<McpDraft>, AppError> {
    let mut seen = BTreeSet::new();
    names
        .iter()
        .filter(|name| seen.insert(name.as_str()))
        .map(|name| {
            bundle
                .mcp_drafts
                .iter()
                .find(|draft| draft.name == *name)
                .cloned()
                .ok_or_else(|| {
                    AppError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "unknown MCP draft selection",
                    )
                })
        })
        .collect()
}

fn skill_item(skill: &SelectedSkill) -> ItemRef {
    ItemRef {
        kind: ItemKind::Skill,
        name: skill.name.to_owned(),
        digest: Some(skill_digest(&skill.candidate.files)),
    }
}

async fn library_write(
    state: &AppState,
    skill: &SelectedSkill<'_>,
) -> Result<LibraryWrite, AppError> {
    Ok(LibraryWrite {
        name: skill.name.to_owned(),
        files: skill.candidate.files.clone(),
        previous: library_files(state, skill.name).await?,
    })
}

pub(crate) async fn install(
    state: &AppState,
    origin: SourceSpec,
    resolved: Resolved,
    bundle: Bundle,
    selection: Selection,
) -> Result<SourceRecord, AppError> {
    let mut config = state.config.write().await;
    let identity = origin.identity();
    if load_all(state).await?.iter().any(|record| {
        matches!(record.provenance, Provenance::Imported { .. })
            && record.origin.identity() == identity
    }) {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "already imported; use Update",
        ));
    }

    let declined = selection.declined(&bundle);
    let orphans = orphan_names(state, &config, &selection.skills, &BTreeSet::new()).await?;
    let skills = select_skills(
        &config,
        &bundle,
        &selection.skills,
        &BTreeSet::new(),
        &orphans,
    )?;
    let drafts = select_drafts(&bundle, &selection.mcp_drafts)?;
    let mut next = config.clone();
    let mut items = Vec::with_capacity(skills.len());
    let mut writes = Vec::with_capacity(skills.len());
    for skill in &skills {
        next.skills.insert(
            skill.name.to_owned(),
            SkillDef {
                path: None,
                description: skill.candidate.description.clone(),
            },
        );
        items.push(skill_item(skill));
        writes.push(library_write(state, skill).await?);
    }
    next.validate()?;
    let record = SourceRecord {
        id: uuid::Uuid::new_v4().to_string(),
        origin,
        provenance: Provenance::Imported {
            resolved,
            installed_at: chrono::Utc::now(),
        },
        items,
        drafts,
        last_check: None,
        declined,
    };
    commit(
        state,
        &mut config,
        Change {
            writes,
            record: record.clone(),
            previous_record: None,
            next,
        },
    )
    .await?;
    tag_items(state, &record.origin, &record.items).await;
    Ok(record)
}

/// Library の現在の内容が記録した digest と異なる管理スキル。文書が無いものは守る内容がないので除く。
pub(crate) async fn modified_skills(
    state: &AppState,
    record: &SourceRecord,
) -> Result<BTreeSet<String>, AppError> {
    let mut modified = BTreeSet::new();
    for item in &record.items {
        let (ItemKind::Skill, Some(digest)) = (&item.kind, &item.digest) else {
            continue;
        };
        let files = library_files(state, &item.name).await?;
        if !files.is_empty() && skill_digest(&files) != *digest {
            modified.insert(item.name.clone());
        }
    }
    Ok(modified)
}

/// このレコードが有効化した MCP (別名で有効化したものを含む) と同じ内容の下書きは再登録しない。
/// 有効な MCP が編集・削除されていれば下書きを残す。レコードの管理外の同名 MCP は見ない。
fn refresh_drafts(
    config: &ConfigV2,
    record: &SourceRecord,
    drafts: Vec<McpDraft>,
) -> Vec<McpDraft> {
    let enabled: Vec<_> = record
        .items
        .iter()
        .filter(|item| item.kind == ItemKind::Mcp)
        .filter_map(|item| config.mcps.get(&item.name))
        .collect();
    drafts
        .into_iter()
        .filter(|draft| !enabled.contains(&&draft.server))
        .collect()
}

pub(crate) async fn update(
    state: &AppState,
    id: &str,
    resolved: Resolved,
    bundle: Bundle,
    selection: Selection,
    local: Option<LocalChanges>,
) -> Result<(SourceRecord, Vec<ItemRef>), AppError> {
    let mut config = state.config.write().await;
    let previous = find(state, id).await?;
    if !matches!(previous.provenance, Provenance::Imported { .. }) {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "source is not an imported source",
        ));
    }
    let modified = modified_skills(state, &previous).await?;
    if !modified.is_empty() && local.is_none() {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            format!(
                "skills edited locally: {}; choose keep or overwrite",
                modified.iter().cloned().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    let owned: BTreeSet<&str> = previous
        .items
        .iter()
        .filter(|item| item.kind == ItemKind::Skill)
        .map(|item| item.name.as_str())
        .collect();
    let declined = selection.declined(&bundle);
    let orphans = orphan_names(state, &config, &selection.skills, &owned).await?;
    let skills = select_skills(&config, &bundle, &selection.skills, &owned, &orphans)?;
    let drafts = refresh_drafts(
        &config,
        &previous,
        select_drafts(&bundle, &selection.mcp_drafts)?,
    );

    let keep = |name: &str| local == Some(LocalChanges::Keep) && modified.contains(name);
    let picked: BTreeMap<&str, &SelectedSkill> =
        skills.iter().map(|skill| (skill.name, skill)).collect();
    let mut next = config.clone();
    let mut items = Vec::new();
    let mut detached = Vec::new();
    for item in &previous.items {
        match (&item.kind, picked.get(item.name.as_str())) {
            (ItemKind::Skill, None) => detached.push(item.clone()),
            (ItemKind::Skill, Some(_)) if keep(&item.name) => items.push(item.clone()),
            (ItemKind::Skill, Some(skill)) => items.push(skill_item(skill)),
            _ => items.push(item.clone()),
        }
    }
    let mut writes = Vec::new();
    for skill in &skills {
        let def = SkillDef {
            path: None,
            description: skill.candidate.description.clone(),
        };
        if keep(skill.name) {
            // 手元の編集は残す (Library は書かない)。保存途中で落ちて config から欠けていれば定義だけ戻す。
            next.skills.entry(skill.name.to_owned()).or_insert(def);
            continue;
        }
        if !owned.contains(skill.name) {
            items.push(skill_item(skill));
        }
        next.skills.insert(skill.name.to_owned(), def);
        writes.push(library_write(state, skill).await?);
    }
    next.validate()?;
    let record = SourceRecord {
        provenance: Provenance::Imported {
            resolved,
            installed_at: chrono::Utc::now(),
        },
        items,
        drafts,
        last_check: None,
        declined,
        ..previous.clone()
    };
    commit(
        state,
        &mut config,
        Change {
            writes,
            record: record.clone(),
            previous_record: Some(previous),
            next,
        },
    )
    .await?;
    tag_items(state, &record.origin, &record.items).await;
    Ok((record, detached))
}

pub(crate) async fn forget(state: &AppState, id: &str) -> Result<Vec<ItemRef>, AppError> {
    // 他の config 書き込み (install / update) と直列化するためにロックを取る。
    let _config = state.config.write().await;
    let record = find(state, id).await?;
    if !state.source_store.delete(id).await? {
        return Err(AppError::new(StatusCode::NOT_FOUND, "source not found"));
    }
    Ok(record.items)
}
