use std::collections::BTreeSet;

use axum::http::StatusCode;
use kotoyose_domain::{
    ConfigV2,
    config::{SkillDef, valid_slug},
};
use kotoyose_sources::{
    bundle::{Bundle, SkillCandidate},
    model::{ItemKind, ItemRef, McpDraft, Provenance, Resolved, SourceRecord, SourceSpec},
};
use kotoyose_storage::library::LibraryKind;

use super::{commit_config, load_all, save, skill_digest};
use crate::{error::AppError, state::AppState};

pub(crate) struct SkillPick {
    pub source_path: String,
    pub name: String,
}

pub(crate) struct Selection {
    pub skills: Vec<SkillPick>,
    pub mcp_drafts: Vec<String>,
}

struct SelectedSkill<'a> {
    name: &'a str,
    candidate: &'a SkillCandidate,
}

fn select_skills<'a>(
    config: &ConfigV2,
    bundle: &'a Bundle,
    picks: &'a [SkillPick],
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
        if !names.insert(name) || config.skills.contains_key(name) {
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

    let skills = select_skills(&config, &bundle, &selection.skills)?;
    let drafts = select_drafts(&bundle, &selection.mcp_drafts)?;
    let mut next = config.clone();
    let mut items = Vec::with_capacity(skills.len());
    let mut snapshots = Vec::with_capacity(skills.len());
    for skill in &skills {
        next.skills.insert(
            skill.name.to_owned(),
            SkillDef {
                path: None,
                description: skill.candidate.description.clone(),
            },
        );
        items.push(ItemRef {
            kind: ItemKind::Skill,
            name: skill.name.to_owned(),
            digest: Some(skill_digest(&skill.candidate.files)),
        });
        snapshots.push(
            state
                .library
                .get_all(LibraryKind::Skills, skill.name)
                .await?
                .into_iter()
                .map(|doc| (doc.path, doc.content))
                .collect::<Vec<_>>(),
        );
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
    };

    let mut attempted = 0;
    let mut record_attempted = false;
    let result = async {
        for skill in &skills {
            attempted += 1;
            state
                .library
                .replace_all(LibraryKind::Skills, skill.name, &skill.candidate.files)
                .await?;
        }
        record_attempted = true;
        save(state, &record).await?;
        commit_config(state, &mut config, next).await
    }
    .await;

    if let Err(error) = result {
        for (skill, files) in skills.iter().zip(&snapshots).take(attempted).rev() {
            if state
                .library
                .replace_all(LibraryKind::Skills, skill.name, files)
                .await
                .is_err()
            {
                tracing::warn!("failed to restore library documents after source install");
            }
        }
        if record_attempted && state.source_store.delete(&record.id).await.is_err() {
            tracing::warn!("failed to remove source record after source install");
        }
        return Err(error);
    }
    Ok(record)
}

pub(crate) async fn forget(state: &AppState, id: &str) -> Result<Vec<ItemRef>, AppError> {
    let _config = state.config.write().await;
    let missing = || AppError::new(StatusCode::NOT_FOUND, "source not found");
    let row = state.source_store.get(id).await?.ok_or_else(missing)?;
    let record: SourceRecord = serde_json::from_value(row.record).map_err(super::record_error)?;
    if !state.source_store.delete(id).await? {
        return Err(missing());
    }
    Ok(record.items)
}
