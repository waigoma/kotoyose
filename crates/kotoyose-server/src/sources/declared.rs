//! 手動で登録した MCP の出所 (npm / GitHub)。取得記録を持たないので更新確認の対象にだけなる。

use axum::http::StatusCode;
use kotoyose_sources::model::{ItemKind, ItemRef, Provenance, SourceRecord, SourceSpec};

use super::{load_all, owner, save};
use crate::{error::AppError, state::AppState};

fn imported() -> AppError {
    AppError::new(StatusCode::CONFLICT, "MCP comes from an imported source")
}

pub(crate) async fn set_declared_origin(
    state: &AppState,
    mcp: &str,
    origin: SourceSpec,
) -> Result<SourceRecord, AppError> {
    if !matches!(origin, SourceSpec::Npm(_) | SourceSpec::Github(_)) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "declared origin must be npm or github",
        ));
    }
    let config = state.config.write().await;
    if !config.mcps.contains_key(mcp) {
        return Err(AppError::new(StatusCode::NOT_FOUND, "MCP not found"));
    }
    let records = load_all(state).await?;
    let record = match owner(&records, ItemKind::Mcp, mcp) {
        Some(existing) if existing.provenance == Provenance::Declared => SourceRecord {
            origin,
            last_check: None,
            ..existing.clone()
        },
        Some(_) => return Err(imported()),
        None => SourceRecord {
            id: uuid::Uuid::new_v4().to_string(),
            origin,
            provenance: Provenance::Declared,
            items: vec![ItemRef {
                kind: ItemKind::Mcp,
                name: mcp.to_owned(),
                digest: None,
            }],
            drafts: vec![],
            last_check: None,
            declined: Default::default(),
        },
    };
    save(state, &record).await?;
    Ok(record)
}

/// 宣言を消して、あったかを返す。MCP 自体は消さない。
pub(crate) async fn clear_declared_origin(state: &AppState, mcp: &str) -> Result<bool, AppError> {
    let _config = state.config.write().await;
    let records = load_all(state).await?;
    match owner(&records, ItemKind::Mcp, mcp) {
        None => Ok(false),
        Some(record) if record.provenance == Provenance::Declared => {
            Ok(state.source_store.delete(&record.id).await?)
        }
        Some(_) => Err(imported()),
    }
}
