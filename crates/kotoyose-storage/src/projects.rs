//! プロジェクト (名前付きの作業場所) の保存。PostgreSQL 未設定時はメモリに保持する。
//! 削除は紐付いたセッションの project を外す。PostgreSQL では同じ transaction で行う。
use crate::{
    error::{Result, StorageError},
    sessions::SessionRepository,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Project {
    pub name: String,
    pub label: String,
    pub place: String,
    pub folder: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub toolset: Option<String>,
    pub approval: Option<String>,
    pub pinned: bool,
    pub position: i32,
}

#[derive(Clone)]
pub struct ProjectStore {
    sessions: SessionRepository,
    memory: Arc<Mutex<BTreeMap<String, Project>>>,
}

impl ProjectStore {
    /// セッション設定と同じ接続先を使う。削除時の紐付け解除もこの接続先に従う。
    pub fn new(sessions: SessionRepository) -> Self {
        Self {
            sessions,
            memory: Arc::default(),
        }
    }

    /// 固定を先頭にし、その中とそれ以外をそれぞれ position、名前の順で返す。
    pub async fn list(&self) -> Result<Vec<Project>> {
        if let Some(pool) = self.sessions.storage().postgres() {
            return Ok(sqlx::query_as(
                "SELECT name, label, place, folder, model, effort, toolset, approval, pinned, position
                 FROM kotoyose.projects
                 ORDER BY pinned DESC, position, name",
            )
            .fetch_all(pool)
            .await?);
        }
        let memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let mut rows: Vec<Project> = memory.values().cloned().collect();
        rows.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(a.position.cmp(&b.position))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(rows)
    }

    /// 同じ名前があれば置き換える。
    pub async fn upsert(&self, project: &Project) -> Result<()> {
        if let Some(pool) = self.sessions.storage().postgres() {
            sqlx::query(
                "INSERT INTO kotoyose.projects
                   (name, label, place, folder, model, effort, toolset, approval, pinned, position)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                 ON CONFLICT (name) DO UPDATE SET
                   label = EXCLUDED.label, place = EXCLUDED.place, folder = EXCLUDED.folder,
                   model = EXCLUDED.model, effort = EXCLUDED.effort, toolset = EXCLUDED.toolset,
                   approval = EXCLUDED.approval, pinned = EXCLUDED.pinned,
                   position = EXCLUDED.position, updated_at = NOW()",
            )
            .bind(&project.name)
            .bind(&project.label)
            .bind(&project.place)
            .bind(&project.folder)
            .bind(&project.model)
            .bind(&project.effort)
            .bind(&project.toolset)
            .bind(&project.approval)
            .bind(project.pinned)
            .bind(project.position)
            .execute(pool)
            .await?;
            return Ok(());
        }
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        memory.insert(project.name.clone(), project.clone());
        Ok(())
    }

    /// 項目を消し、紐付いたセッションの project を外す。存在していたら true。
    pub async fn delete(&self, name: &str) -> Result<bool> {
        if let Some(pool) = self.sessions.storage().postgres() {
            let mut tx = pool.begin().await?;
            sqlx::query(
                "UPDATE kotoyose.session_settings
                 SET project = NULL, updated_at = NOW()
                 WHERE project = $1",
            )
            .bind(name)
            .execute(&mut *tx)
            .await?;
            let removed = sqlx::query("DELETE FROM kotoyose.projects WHERE name = $1")
                .bind(name)
                .execute(&mut *tx)
                .await?
                .rows_affected();
            tx.commit().await?;
            return Ok(removed > 0);
        }
        let removed = {
            let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
            memory.remove(name).is_some()
        };
        self.sessions.unlink_project_memory(name)?;
        Ok(removed)
    }
}
