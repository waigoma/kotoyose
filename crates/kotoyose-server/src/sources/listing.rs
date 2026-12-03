//! 取り込み元の一覧。レコード・config・Library の現在の内容を突き合わせる。

use std::collections::BTreeMap;

use kotoyose_sources::model::SourceRecord;

use super::{
    apply::modified_skills,
    load_all,
    view::{ListView, SourceView, list_view, source_view},
};
use crate::{error::AppError, state::AppState};

pub(crate) async fn overview(state: &AppState) -> Result<ListView, AppError> {
    let records = load_all(state).await?;
    let mut modified = BTreeMap::new();
    for record in &records {
        modified.insert(record.id.clone(), modified_skills(state, record).await?);
    }
    let config = state.config.read().await.clone();
    Ok(list_view(
        state.source_store.backend(),
        &records,
        &config,
        &modified,
    ))
}

/// 1 件のレコードを、config と Library の現在の内容に照らしたビューにする。
pub(crate) async fn view_of(
    state: &AppState,
    record: &SourceRecord,
) -> Result<SourceView, AppError> {
    let modified = modified_skills(state, record).await?;
    let config = state.config.read().await.clone();
    Ok(source_view(record, &config, &modified))
}
