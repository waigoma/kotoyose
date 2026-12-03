//! タグの一覧と設定。規則はドメインの `normalize_tags` が持ち、ここは項目の存在を確かめて保存する。
use super::chat::require_admin_csrf;
use crate::{auth::RequireAdmin, error::AppError, state::AppState};
use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, request::Parts},
};
use kotoyose_domain::{ConfigV2, DomainError, TagKind, normalize_tags};
use kotoyose_storage::StorageError;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Deserialize)]
pub struct TagsBody {
    tags: Vec<String>,
}

fn parse_kind(kind: &str) -> Result<TagKind, AppError> {
    TagKind::from_name(kind).ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "unknown tag kind"))
}

/// 種類ごとに、設定に項目があるかを引く。タグは存在する項目にだけ付けられる。
fn entity_exists(config: &ConfigV2, kind: TagKind, name: &str) -> bool {
    match kind {
        TagKind::Mcp => config.mcps.contains_key(name),
        TagKind::Prompt => config.prompts.contains_key(name),
        TagKind::Skill => config.skills.contains_key(name),
        TagKind::Toolset => config.toolsets.contains_key(name),
        TagKind::Alias => config.aliases.contains_key(name),
    }
}

/// 設定の保存の後に行うタグの付随処理の失敗を記録する。設定はもう保存済みなので、呼び出し元は成功を返す。
/// `operation` は記録の種類 (`delete` / `rename`)。
pub(crate) fn warn_tag_failure(
    result: Result<(), StorageError>,
    operation: &'static str,
    kind: TagKind,
    name: &str,
) {
    if let Err(error) = result {
        tracing::warn!(
            operation,
            kind = kind.as_str(),
            name,
            error = %error,
            "tags were not updated after the config change"
        );
    }
}

/// 規則違反は理由の文をそのまま 422 の detail にする (ドメインの種類名の接頭辞は付けない)。
fn normalize(tags: Vec<String>) -> Result<Vec<String>, AppError> {
    normalize_tags(tags).map_err(|error| match error {
        DomainError::Validation(message) => {
            AppError::new(StatusCode::UNPROCESSABLE_ENTITY, message)
        }
        other => other.into(),
    })
}

/// `GET /admin/tags` — タグを持つ項目を種類ごとに返す。タグのない種類も空の対応を含める。
pub async fn list(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, AppError> {
    let mut all = state.tags.all().await?;
    let tags: BTreeMap<&str, Value> = TagKind::ALL
        .iter()
        .map(|kind| (kind.as_str(), json!(all.remove(kind).unwrap_or_default())))
        .collect();
    Ok(Json(json!({ "tags": tags })))
}

/// `PUT /admin/tags/{kind}/{name}` — 項目のタグを丸ごと置き換え、正規化後の一覧を返す。
pub async fn put(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((kind, name)): Path<(String, String)>,
    parts: Parts,
    Json(body): Json<TagsBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let kind = parse_kind(&kind)?;
    // 項目の確認から保存までを設定の読み取りロックの中で行う。同時の削除は書き込みロックを待つので、
    // 消えた項目にタグが残ることはない。
    let config = state.config.read().await;
    if !entity_exists(&config, kind, &name) {
        return Err(AppError::new(StatusCode::NOT_FOUND, "entry not found"));
    }
    let tags = normalize(body.tags)?;
    state.tags.replace(kind, &name, &tags).await?;
    drop(config);
    Ok(Json(json!({ "tags": tags })))
}
