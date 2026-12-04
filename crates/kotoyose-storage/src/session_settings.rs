use super::SessionRepository;
use crate::error::{Result, StorageError};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Deserialize, Serialize, sqlx::FromRow)]
#[serde(default)]
pub struct SessionSettings {
    pub cwd: Option<String>,
    pub reasoning_effort: Option<String>,
    pub project: Option<String>,
    pub alias: Option<String>,
    pub model: Option<String>,
    pub toolset: Option<String>,
    pub place: Option<String>,
    pub approval: Option<String>,
    pub connection: Option<String>,
    pub approval_grants: Vec<String>,
}

/// 直近に使われた作業フォルダ。同じ path は最新の時刻の 1 件だけになる。
#[derive(Clone, Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct RecentFolder {
    pub path: String,
    pub last_used_at: DateTime<Utc>,
}

/// 項目ごとに「送られていない (保持)」「null (消去)」「値 (設定)」を区別する部分更新。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct SessionSettingsPatch {
    #[serde(default, deserialize_with = "present_or_null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_or_null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_or_null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_or_null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_or_null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_or_null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toolset: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_or_null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_or_null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_or_null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection: Option<Option<String>>,
}

/// キーが存在すれば内側の Option (null を含む) を残す。省略時は外側が None になる。
fn present_or_null<'de, D>(deserializer: D) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

impl SessionSettingsPatch {
    /// 現在の設定へ差分を適用する。承認値が変わったときだけグラントを消す。
    pub fn apply(&self, current: SessionSettings) -> SessionSettings {
        let approval_changed = self
            .approval
            .as_ref()
            .is_some_and(|next| *next != current.approval);
        let mut next = current;
        if let Some(value) = &self.cwd {
            next.cwd.clone_from(value);
        }
        if let Some(value) = &self.reasoning_effort {
            next.reasoning_effort.clone_from(value);
        }
        if let Some(value) = &self.project {
            next.project.clone_from(value);
        }
        if let Some(value) = &self.alias {
            next.alias.clone_from(value);
        }
        if let Some(value) = &self.model {
            next.model.clone_from(value);
        }
        if let Some(value) = &self.toolset {
            next.toolset.clone_from(value);
        }
        if let Some(value) = &self.place {
            next.place.clone_from(value);
        }
        if let Some(value) = &self.approval {
            next.approval.clone_from(value);
        }
        if let Some(value) = &self.connection {
            next.connection.clone_from(value);
        }
        if approval_changed {
            next.approval_grants.clear();
        }
        next
    }
}

impl SessionRepository {
    pub async fn get_session_settings(&self, key: &str) -> Result<SessionSettings> {
        if let Some(pool) = self.pool.postgres() {
            return Ok(sqlx::query_as(
                "SELECT cwd, reasoning_effort, project, alias, model, toolset, place, approval, connection, approval_grants
                 FROM kotoyose.session_settings WHERE conversation_key=$1",
            )
            .bind(key)
            .fetch_optional(pool)
            .await?
            .unwrap_or_default());
        }
        Ok(self
            .memory
            .lock()
            .map_err(|_| StorageError::Lock)?
            .settings
            .get(key)
            .cloned()
            .unwrap_or_default())
    }

    /// 行がなければ作り、差分を適用した結果を返す。PostgreSQL では行を排他ロックして読み直す。
    pub async fn patch_session_settings(
        &self,
        key: &str,
        patch: &SessionSettingsPatch,
    ) -> Result<SessionSettings> {
        if let Some(pool) = self.pool.postgres() {
            let mut tx = pool.begin().await?;
            sqlx::query(
                "INSERT INTO kotoyose.session_settings(conversation_key) VALUES($1)
                 ON CONFLICT(conversation_key) DO NOTHING",
            )
            .bind(key)
            .execute(&mut *tx)
            .await?;
            let current: SessionSettings = sqlx::query_as(
                "SELECT cwd, reasoning_effort, project, alias, model, toolset, place, approval, connection, approval_grants
                 FROM kotoyose.session_settings WHERE conversation_key=$1 FOR UPDATE",
            )
            .bind(key)
            .fetch_one(&mut *tx)
            .await?;
            let next = patch.apply(current);
            sqlx::query(
                "UPDATE kotoyose.session_settings
                 SET cwd=$2, reasoning_effort=$3, project=$4, alias=$5, model=$6, toolset=$7,
                     place=$8, approval=$9, approval_grants=$10, connection=$11, updated_at=NOW(),
                     cwd_used_at = CASE WHEN cwd IS DISTINCT FROM $2 THEN NOW() ELSE cwd_used_at END
                 WHERE conversation_key=$1",
            )
            .bind(key)
            .bind(&next.cwd)
            .bind(&next.reasoning_effort)
            .bind(&next.project)
            .bind(&next.alias)
            .bind(&next.model)
            .bind(&next.toolset)
            .bind(&next.place)
            .bind(&next.approval)
            .bind(&next.approval_grants)
            .bind(&next.connection)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(next);
        }
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let current = memory.settings.get(key).cloned().unwrap_or_default();
        let cwd_changed = current.cwd != patch.apply(current.clone()).cwd;
        let next = patch.apply(current);
        memory.settings.insert(key.to_owned(), next.clone());
        if cwd_changed {
            memory.cwd_changed_at.insert(key.to_owned(), Utc::now());
        }
        Ok(next)
    }

    /// 承認グラントを追加する。同じ class は一度だけ保持する。
    pub async fn add_approval_grant(&self, key: &str, class: &str) -> Result<()> {
        if let Some(pool) = self.pool.postgres() {
            sqlx::query(
                "INSERT INTO kotoyose.session_settings(conversation_key, approval_grants)
                 VALUES($1, ARRAY[$2::text])
                 ON CONFLICT(conversation_key) DO UPDATE SET
                   approval_grants = CASE
                     WHEN $2::text = ANY(kotoyose.session_settings.approval_grants)
                       THEN kotoyose.session_settings.approval_grants
                     ELSE array_append(kotoyose.session_settings.approval_grants, $2::text)
                   END,
                   updated_at = NOW()",
            )
            .bind(key)
            .bind(class)
            .execute(pool)
            .await?;
            return Ok(());
        }
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let settings = memory.settings.entry(key.to_owned()).or_default();
        if !settings.approval_grants.iter().any(|grant| grant == class) {
            settings.approval_grants.push(class.to_owned());
        }
        Ok(())
    }

    /// 指定 place の作業フォルダを、cwd が最後に変わった時刻の新しい順に最大 limit 件返す。
    /// グラントや承認・project の更新では並びを動かさない。`cwd_used_at` を持たない既存の行は updated_at で並べる。
    pub async fn recent_folders(&self, place: &str, limit: usize) -> Result<Vec<RecentFolder>> {
        if let Some(pool) = self.pool.postgres() {
            let limit = i64::try_from(limit).map_err(|_| StorageError::Invalid("recent limit"))?;
            return Ok(sqlx::query_as(
                "SELECT path, last_used_at FROM (
                   SELECT DISTINCT ON (cwd) cwd AS path, COALESCE(cwd_used_at, updated_at) AS last_used_at
                   FROM kotoyose.session_settings
                   WHERE place = $1 AND cwd IS NOT NULL AND cwd <> ''
                   ORDER BY cwd, COALESCE(cwd_used_at, updated_at) DESC
                 ) recent
                 ORDER BY last_used_at DESC, path
                 LIMIT $2",
            )
            .bind(place)
            .bind(limit)
            .fetch_all(pool)
            .await?);
        }
        let memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let mut latest: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
        for (key, settings) in &memory.settings {
            if settings.place.as_deref() != Some(place) {
                continue;
            }
            let (Some(cwd), Some(touched)) = (
                settings.cwd.as_deref().filter(|cwd| !cwd.is_empty()),
                memory.cwd_changed_at.get(key),
            ) else {
                continue;
            };
            let slot = latest.entry(cwd.to_owned()).or_insert(*touched);
            if *touched > *slot {
                *slot = *touched;
            }
        }
        let mut rows: Vec<RecentFolder> = latest
            .into_iter()
            .map(|(path, last_used_at)| RecentFolder { path, last_used_at })
            .collect();
        rows.sort_by(|a, b| {
            b.last_used_at
                .cmp(&a.last_used_at)
                .then_with(|| a.path.cmp(&b.path))
        });
        rows.truncate(limit);
        Ok(rows)
    }

    /// メモリ上の設定から project の紐付けを外す。PostgreSQL は projects.rs の transaction 内で行う。
    pub(crate) fn unlink_project_memory(&self, project: &str) -> Result<()> {
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        for settings in memory.settings.values_mut() {
            if settings.project.as_deref() == Some(project) {
                settings.project = None;
            }
        }
        Ok(())
    }
}
