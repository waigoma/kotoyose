//! プレビュー (インストール・更新の前に取得内容と競合を見せる) の組み立て。

use std::collections::BTreeSet;

use kotoyose_domain::config::valid_slug;
use kotoyose_sources::{
    bundle::Bundle,
    model::{ItemKind, SourceRecord, SourceSpec},
};

use super::{
    PolicyLocalReader,
    apply::modified_skills,
    credential, fetch_credential, find, load_all, source_error,
    transaction::library_files,
    view::{PreviewContext, PreviewView, preview_view},
};
use crate::{error::AppError, state::AppState};

/// config に無いのに Library に文書が残っている名前。対象レコードが管理する名前は除く。
async fn orphan_names(
    state: &AppState,
    bundle: &Bundle,
    own: Option<&SourceRecord>,
) -> Result<BTreeSet<String>, AppError> {
    let config = state.config.read().await.clone();
    let mut orphans = BTreeSet::new();
    for skill in &bundle.skills {
        let owned = own.is_some_and(|record| {
            record
                .items
                .iter()
                .any(|item| item.kind == ItemKind::Skill && item.name == skill.name)
        });
        if valid_slug(&skill.name)
            && !owned
            && !config.skills.contains_key(&skill.name)
            && !library_files(state, &skill.name).await?.is_empty()
        {
            orphans.insert(skill.name.clone());
        }
    }
    Ok(orphans)
}

/// 取得元を解決して中身を読み、競合と編集の有無を付けて返す。何も書き込まない。
/// 取得 (ネットワーク) の間は config のロックを持たない。
pub(crate) async fn preview(
    state: &AppState,
    origin: SourceSpec,
    source_id: Option<&str>,
) -> Result<PreviewView, AppError> {
    let own = match source_id {
        Some(id) => Some(find(state, id).await?),
        None => None,
    };
    let (token, secrets) = credential(state, &origin).await?;
    let client = state.source_client.clone();
    let local = PolicyLocalReader;
    let resolved = client
        .resolve(&origin, token.as_ref(), &local)
        .await
        .map_err(|err| source_error(err, &secrets))?;
    // マーケットプレイスのプラグインはカタログと別の Secret を使うことがあるので、取得で改めて解決する。
    let (token, secrets) = fetch_credential(state, &origin, &resolved).await?;
    let bundle = client
        .fetch(&origin, &resolved, token.as_ref(), &local)
        .await
        .map_err(|err| source_error(err, &secrets))?;

    let records = load_all(state).await?;
    let modified = match &own {
        Some(record) => modified_skills(state, record).await?,
        None => BTreeSet::new(),
    };
    let orphans = orphan_names(state, &bundle, own.as_ref()).await?;
    let config = state.config.read().await.clone();
    Ok(preview_view(
        origin,
        resolved,
        &bundle,
        &PreviewContext {
            config: &config,
            records: &records,
            own: own.as_ref(),
            modified: &modified,
            orphans: &orphans,
        },
    ))
}
