pub(crate) mod apply;
#[cfg(test)]
mod apply_tests;
mod declared;
mod drafts;
mod error_map;
pub(crate) mod listing;
pub(crate) mod mutate;
pub(crate) mod preview;
mod tagging;
mod transaction;
#[cfg(test)]
mod update_tests;
pub(crate) mod view;

pub(crate) use error_map::{scrub, source_error};

use std::path::Path;

use axum::http::StatusCode;
use kotoyose_domain::{ConfigV2, SkillContent};
use kotoyose_sources::{
    LocalReader,
    error::{SourceError, Token},
    local::read_local_tree,
    model::{CatalogLocation, ItemKind, Resolved, SourceRecord, SourceSpec},
    policy::Limits,
    tree::{FileTree, Skipped},
};

use crate::{error::AppError, state::AppState};

fn record_error(_: serde_json::Error) -> AppError {
    AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid source record")
}

pub(crate) async fn load_all(state: &AppState) -> Result<Vec<SourceRecord>, AppError> {
    state
        .source_store
        .list()
        .await?
        .into_iter()
        .map(|row| serde_json::from_value(row.record).map_err(record_error))
        .collect()
}

pub(crate) async fn save(state: &AppState, record: &SourceRecord) -> Result<(), AppError> {
    let value = serde_json::to_value(record).map_err(record_error)?;
    state.source_store.put(&record.id, &value).await?;
    Ok(())
}

pub(crate) async fn find(state: &AppState, id: &str) -> Result<SourceRecord, AppError> {
    let row = state
        .source_store
        .get(id)
        .await?
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "source not found"))?;
    serde_json::from_value(row.record).map_err(record_error)
}

pub(crate) fn owner<'a>(
    records: &'a [SourceRecord],
    kind: ItemKind,
    name: &str,
) -> Option<&'a SourceRecord> {
    records.iter().find(|record| {
        record
            .items
            .iter()
            .any(|item| item.kind == kind && item.name == name)
    })
}

/// 取得に使う認証トークンと、エラー文から伏せる値 (解決済みの Secret) の組。
pub(crate) async fn credential(
    state: &AppState,
    origin: &SourceSpec,
) -> Result<(Option<Token>, Vec<String>), AppError> {
    let secret = token_secret(state, origin).await?;
    Ok((secret.clone().map(Token::new), secret.into_iter().collect()))
}

/// 取得 (fetch) に使う認証トークンと伏せる値。マーケットプレイスのプラグインはカタログと
/// 別の取得先 (`resolved.concrete`) に別の Secret を使うことがあるので、両方の値を伏せる。
pub(crate) async fn fetch_credential(
    state: &AppState,
    origin: &SourceSpec,
    resolved: &Resolved,
) -> Result<(Option<Token>, Vec<String>), AppError> {
    let first = token_secret(state, origin).await?;
    let second = token_secret(state, &resolved.concrete).await?;
    let mut secrets: Vec<String> = Vec::new();
    for secret in first.iter().chain(second.iter()) {
        if !secrets.contains(secret) {
            secrets.push(secret.clone());
        }
    }
    let token = first.or(second).map(Token::new);
    Ok((token, secrets))
}

/// カタログの取得元に対する `credential`。
pub(crate) async fn catalog_credential(
    state: &AppState,
    at: &CatalogLocation,
) -> Result<(Option<Token>, Vec<String>), AppError> {
    let origin = match at {
        CatalogLocation::Github(spec) => SourceSpec::Github(spec.clone()),
        CatalogLocation::Local(spec) => SourceSpec::Local(spec.clone()),
    };
    credential(state, &origin).await
}

pub(crate) async fn token_secret(
    state: &AppState,
    origin: &SourceSpec,
) -> Result<Option<String>, AppError> {
    let github = match origin {
        SourceSpec::Github(spec)
        | SourceSpec::Marketplace(kotoyose_sources::model::MarketplaceSpec {
            catalog: CatalogLocation::Github(spec),
            ..
        }) => spec,
        _ => return Ok(None),
    };
    let Some(name) = &github.token_secret else {
        return Ok(None);
    };
    let store = state.secrets.read().await;
    let value = match store.as_ref() {
        Some(store) => store.get_async(name).await?,
        None => None,
    };
    value.map(Some).ok_or_else(|| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("secret '{name}' not found"),
        )
    })
}

// ロック順は config → Library / SourceStore。改名フックは config を保持した呼び出し元から実行する。
pub(crate) async fn follow_rename(state: &AppState, kind: ItemKind, old: &str, new: &str) {
    let result = async {
        let records = load_all(state).await?;
        if let Some(record) = owner(&records, kind.clone(), old) {
            let mut record = record.clone();
            for item in &mut record.items {
                if item.kind == kind && item.name == old {
                    item.name = new.to_owned();
                }
            }
            save(state, &record).await?;
        }
        Ok::<(), AppError>(())
    }
    .await;
    if let Err(err) = result {
        // 名前と種別だけを記録する (Secret や URL は含まれない)。
        tracing::warn!(
            kind = ?kind,
            old,
            new,
            status = %err.status,
            "failed to follow source item rename"
        );
    }
}

pub(crate) struct PolicyLocalReader {
    limits: Limits,
}

/// 使用時点の設定の Skill 上限を適用した取得クライアントとローカル読み取り。
pub(crate) async fn limited_tools(
    state: &AppState,
) -> (kotoyose_sources::SourceClient, PolicyLocalReader) {
    let skill = state.config.read().await.skill_limits();
    (
        state.source_client.with_skill_limits(skill),
        PolicyLocalReader {
            limits: Limits::DEFAULT.applying(skill),
        },
    )
}

#[async_trait::async_trait]
impl LocalReader for PolicyLocalReader {
    async fn read(&self, path: &str) -> Result<(FileTree, Vec<Skipped>), SourceError> {
        let path = path.to_owned();
        let limits = self.limits;
        tokio::task::spawn_blocking(move || {
            let path = crate::linked_paths::validate(Path::new(&path))
                .map_err(|error| SourceError::Unsafe(error.detail))?;
            read_local_tree(&path, &limits)
        })
        .await
        .map_err(|_| SourceError::Invalid("local source read failed".into()))?
    }
}

pub(crate) fn skill_digest(files: &[(String, SkillContent)]) -> String {
    let mut tree = FileTree::default();
    for (path, content) in files {
        tree.insert(path.clone(), content.as_bytes().to_vec());
    }
    kotoyose_sources::skill_digest(&tree)
}

async fn commit_config(
    state: &AppState,
    current: &mut ConfigV2,
    next: ConfigV2,
) -> Result<(), AppError> {
    *current = state.commit_config(next).await?;
    Ok(())
}
