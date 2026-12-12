//! 取り込み元の変更系ユースケース。取得 (ネットワーク) → 適用 (apply) → ビューの順に束ねる。
//! 取得の間は config のロックを持たない。ロックは apply 側が取る。

use std::collections::BTreeMap;

use axum::http::StatusCode;
use kotoyose_sources::{
    bundle::Bundle,
    model::{CheckResult, ItemRef, Provenance, Resolved, SourceRecord, SourceSpec, UpdateState},
};

use super::{
    apply::{self, LocalChanges, Selection},
    fetch_credential, find, listing, load_all, save, scrub, source_error,
    view::{CheckView, SourceView},
};
use crate::{error::AppError, state::AppState};

/// 解決済みの版を取得してバンドルにする。
async fn fetch_bundle(
    state: &AppState,
    origin: &SourceSpec,
    resolved: &Resolved,
) -> Result<Bundle, AppError> {
    let (token, secrets) = fetch_credential(state, origin, resolved).await?;
    let (client, local) = super::limited_tools(state).await;
    client
        .fetch(origin, resolved, token.as_ref(), &local)
        .await
        .map_err(|err| source_error(err, &secrets))
}

pub(crate) async fn install(
    state: &AppState,
    origin: SourceSpec,
    resolved: Resolved,
    selection: Selection,
) -> Result<SourceView, AppError> {
    let bundle = fetch_bundle(state, &origin, &resolved).await?;
    let record = apply::install(state, origin, resolved, bundle, selection).await?;
    let record = check_after_apply(state, record).await;
    listing::view_of(state, &record).await
}

/// 更新のリクエスト。`origin` は送られたときだけ記録と突き合わせる。
pub(crate) struct UpdateRequest {
    pub origin: Option<SourceSpec>,
    pub resolved: Resolved,
    pub selection: Selection,
    pub local_changes: Option<LocalChanges>,
}

pub(crate) async fn update(
    state: &AppState,
    id: &str,
    request: UpdateRequest,
) -> Result<(SourceView, Vec<ItemRef>), AppError> {
    let record = find(state, id).await?;
    if request
        .origin
        .as_ref()
        .is_some_and(|origin| origin.identity() != record.origin.identity())
    {
        // identity() は reference と token_secret を見ない。ここは取り違え防止の簡易確認で、
        // 取得元の拘束は record.origin での取得と verify_origin が担う。厳密にしなくてよい。
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "origin does not match the source",
        ));
    }
    let bundle = fetch_bundle(state, &record.origin, &request.resolved).await?;
    let (record, detached) = apply::update(
        state,
        id,
        request.resolved,
        bundle,
        request.selection,
        request.local_changes,
    )
    .await?;
    let record = check_after_apply(state, record).await;
    Ok((listing::view_of(state, &record).await?, detached))
}

/// 記録の取得先に使う認証。取り込み済みなら固定した取得先の Secret も対象にする。
async fn record_credential(
    state: &AppState,
    record: &SourceRecord,
) -> Result<(Option<kotoyose_sources::error::Token>, Vec<String>), AppError> {
    match &record.provenance {
        Provenance::Imported { resolved, .. } => {
            fetch_credential(state, &record.origin, resolved).await
        }
        Provenance::Declared => super::credential(state, &record.origin).await,
    }
}

/// 更新の有無を調べる。結果は返すだけで保存しない。
async fn run_check(state: &AppState, record: &SourceRecord) -> Result<CheckResult, AppError> {
    let (token, secrets) = record_credential(state, record).await?;
    let (client, local) = super::limited_tools(state).await;
    let result = match client.check(record, token.as_ref(), &local).await {
        UpdateState::Unknown { reason } => UpdateState::Unknown {
            reason: scrub(&reason, &secrets),
        },
        known => known,
    };
    Ok(CheckResult {
        checked_at: chrono::Utc::now(),
        state: result,
    })
}

/// 取り込み・更新の直後に確認し、結果を記録へ残す。取り込んだ版が最新なら Up to date になる。
/// 取り込み自体は済んでいるので、取得元に届かないときや保存できないときは未確認のままにする。
async fn check_after_apply(state: &AppState, record: SourceRecord) -> SourceRecord {
    let Ok(result) = run_check(state, &record).await else {
        return record;
    };
    if matches!(result.state, UpdateState::Unknown { .. })
        || save_check(state, &record, &result).await.is_err()
    {
        return record;
    }
    SourceRecord {
        last_check: Some(result),
        ..record
    }
}

/// 確認の間に記録が書き換わっていなければ、結果を記録へ保存する。
async fn save_check(
    state: &AppState,
    checked: &SourceRecord,
    result: &CheckResult,
) -> Result<(), AppError> {
    // install / update と同じレコードを書くので config ロックで直列化する。
    let _config = state.config.write().await;
    let mut fresh = find(state, &checked.id).await?;
    if fresh.origin != checked.origin || fresh.provenance != checked.provenance {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "source changed during the check",
        ));
    }
    fresh.last_check = Some(result.clone());
    save(state, &fresh).await
}

pub(crate) async fn check(state: &AppState, id: &str) -> Result<CheckView, AppError> {
    let record = find(state, id).await?;
    let result = run_check(state, &record).await?;
    save_check(state, &record, &result).await?;
    Ok(CheckView::from(&result))
}

/// 全記録を順に確認する。1 件の失敗 (取得元の消失など) は Unknown として返して記録にも残し、残りを続ける。
pub(crate) async fn check_all(state: &AppState) -> Result<BTreeMap<String, CheckView>, AppError> {
    let mut checks = BTreeMap::new();
    for record in load_all(state).await? {
        let result = match run_check(state, &record).await {
            Ok(result) => result,
            Err(err) => CheckResult {
                checked_at: chrono::Utc::now(),
                state: UpdateState::Unknown { reason: err.detail },
            },
        };
        // 保存に失敗しても (確認中に記録が変わった等) 結果は返し、残りの確認を続ける。
        if let Err(err) = save_check(state, &record, &result).await {
            tracing::warn!(status = %err.status, "failed to save a source check result");
        }
        checks.insert(record.id, CheckView::from(&result));
    }
    Ok(checks)
}

/// 手動登録した MCP の出所を宣言する。npm / GitHub の指定として正しいものだけ受け付ける。
pub(crate) async fn declare_origin(
    state: &AppState,
    mcp: &str,
    origin: SourceSpec,
) -> Result<SourceView, AppError> {
    origin.validate().map_err(|err| source_error(err, &[]))?;
    let record = apply::set_declared_origin(state, mcp, origin).await?;
    listing::view_of(state, &record).await
}

pub(crate) async fn clear_origin(state: &AppState, mcp: &str) -> Result<(), AppError> {
    if apply::clear_declared_origin(state, mcp).await? {
        Ok(())
    } else {
        Err(AppError::new(StatusCode::NOT_FOUND, "origin not declared"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::apply_tests::state;
    use super::*;
    use kotoyose_sources::model::{GithubSpec, LocalSpec, MarketplaceSpec, NpmSpec, Pin};
    use kotoyose_storage::SecretStore;

    fn github(secret: &str) -> GithubSpec {
        GithubSpec {
            repo: "o/r".into(),
            reference: None,
            path: None,
            token_secret: Some(secret.into()),
        }
    }

    #[tokio::test]
    async fn token_secret_reads_a_postgres_backed_store() {
        let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
            return;
        };
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        let store = SecretStore::new_postgres(pool, [7; 32]);
        store.ensure_schema().await.unwrap();
        let name = format!("source-pat-{}", uuid::Uuid::new_v4());
        store.set_async(&name, "pat-123", None).await.unwrap();
        let state = state(None);
        *state.secrets.write().await = Some(store);
        let origin = SourceSpec::Marketplace(MarketplaceSpec {
            catalog: kotoyose_sources::model::CatalogLocation::Github(github(&name)),
            plugin: "demo".into(),
        });
        let token = super::super::token_secret(&state, &origin).await.unwrap();
        assert_eq!(token.as_deref(), Some("pat-123"));
        let store = state.secrets.read().await;
        store.as_ref().unwrap().delete_async(&name).await.unwrap();
    }

    #[tokio::test]
    async fn fetch_credential_hides_the_catalog_and_the_plugin_secret() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretStore::new(dir.path().join("secrets.json"), [7; 32]);
        store.set("catalog", "cat-1", None).unwrap();
        store.set("plugin", "plug-2", None).unwrap();
        let state = state(None);
        *state.secrets.write().await = Some(store);
        let origin = SourceSpec::Marketplace(MarketplaceSpec {
            catalog: kotoyose_sources::model::CatalogLocation::Github(github("catalog")),
            plugin: "demo".into(),
        });
        let resolved = Resolved {
            concrete: SourceSpec::Github(github("plugin")),
            pin: Pin::Content { sha256: "x".into() },
            catalog_pin: None,
        };
        let (token, secrets) = fetch_credential(&state, &origin, &resolved).await.unwrap();
        assert!(token.is_some());
        assert_eq!(secrets, vec!["cat-1".to_owned(), "plug-2".to_owned()]);

        let local = SourceSpec::Local(LocalSpec { path: "/x".into() });
        let npm = Resolved {
            concrete: SourceSpec::Npm(NpmSpec {
                package: "p".into(),
                version: None,
                path: None,
            }),
            ..resolved
        };
        let (token, secrets) = fetch_credential(&state, &local, &npm).await.unwrap();
        assert!(token.is_none() && secrets.is_empty());
    }

    #[tokio::test]
    async fn fetch_credential_lists_a_shared_secret_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretStore::new(dir.path().join("secrets.json"), [7; 32]);
        store.set("shared", "tok-12", None).unwrap();
        let state = state(None);
        *state.secrets.write().await = Some(store);
        let spec = SourceSpec::Github(github("shared"));
        let resolved = Resolved {
            concrete: spec.clone(),
            pin: Pin::Content { sha256: "x".into() },
            catalog_pin: None,
        };
        let (_, secrets) = fetch_credential(&state, &spec, &resolved).await.unwrap();
        assert_eq!(secrets, vec!["tok-12".to_owned()]);
    }

    #[tokio::test]
    async fn check_of_a_declared_origin_with_a_missing_secret_is_422() {
        let state = state(None);
        let record = SourceRecord {
            id: "d".into(),
            origin: SourceSpec::Github(github("absent")),
            provenance: Provenance::Declared,
            items: vec![],
            drafts: vec![],
            last_check: None,
            declined: Default::default(),
        };
        let err = run_check(&state, &record).await.unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
}
