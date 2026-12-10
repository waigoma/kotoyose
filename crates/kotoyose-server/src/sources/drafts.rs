//! プラグイン由来の MCP 下書きの有効化と破棄。下書きは由来レコードにだけ置く。

use axum::http::StatusCode;
use kotoyose_sources::model::{ItemKind, ItemRef};

use super::{
    find,
    tagging::tag_items,
    transaction::{Change, commit},
};
use crate::{error::AppError, state::AppState};

fn not_found() -> AppError {
    AppError::new(StatusCode::NOT_FOUND, "draft not found")
}

/// 下書きを config.mcps へ登録して管理対象にする。登録した MCP 名を返す。
pub(crate) async fn enable_draft(
    state: &AppState,
    id: &str,
    draft: &str,
    name: Option<String>,
) -> Result<String, AppError> {
    let mut config = state.config.write().await;
    let previous = find(state, id).await?;
    let mut record = previous.clone();
    let index = record
        .drafts
        .iter()
        .position(|candidate| candidate.name == draft)
        .ok_or_else(not_found)?;
    let draft = record.drafts.remove(index);
    let target = name.unwrap_or_else(|| draft.name.clone());
    if config.mcps.contains_key(&target) {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            format!("MCP already exists: {target}"),
        ));
    }
    let mut next = config.clone();
    next.mcps.insert(target.clone(), draft.server);
    next.validate()?;
    record
        .items
        .retain(|item| !(item.kind == ItemKind::Mcp && item.name == target));
    let item = ItemRef {
        kind: ItemKind::Mcp,
        name: target.clone(),
        digest: None,
    };
    record.items.push(item.clone());
    let origin = record.origin.clone();
    commit(
        state,
        &mut config,
        Change {
            writes: vec![],
            record,
            previous_record: Some(previous),
            next,
        },
    )
    .await?;
    tag_items(state, &origin, &[item]).await;
    Ok(target)
}

pub(crate) async fn discard_draft(state: &AppState, id: &str, draft: &str) -> Result<(), AppError> {
    // install / update と同じレコードを読み書きするので config ロックで直列化する。
    let _config = state.config.write().await;
    let mut record = find(state, id).await?;
    let before = record.drafts.len();
    record.drafts.retain(|candidate| candidate.name != draft);
    if record.drafts.len() == before {
        return Err(not_found());
    }
    super::save(state, &record).await
}
