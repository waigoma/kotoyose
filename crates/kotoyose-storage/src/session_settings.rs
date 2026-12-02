use super::SessionRepository;
use crate::error::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize, sqlx::FromRow)]
pub struct SessionSettings {
    pub cwd: Option<String>,
    pub reasoning_effort: Option<String>,
}

impl SessionRepository {
    pub async fn get_session_settings(&self, key: &str) -> Result<SessionSettings> {
        if let Some(pool) = self.pool.postgres() {
            return Ok(sqlx::query_as(
                "SELECT cwd, reasoning_effort FROM kotoyose.session_settings WHERE conversation_key=$1",
            )
            .bind(key)
            .fetch_optional(pool)
            .await?
            .unwrap_or_default());
        }
        Ok(self
            .memory
            .lock()
            .unwrap()
            .settings
            .get(key)
            .cloned()
            .unwrap_or_default())
    }

    pub async fn set_session_settings(&self, key: &str, settings: &SessionSettings) -> Result<()> {
        if let Some(pool) = self.pool.postgres() {
            sqlx::query(
                "INSERT INTO kotoyose.session_settings(conversation_key,cwd,reasoning_effort)
                 VALUES($1,$2,$3) ON CONFLICT(conversation_key) DO UPDATE
                 SET cwd=EXCLUDED.cwd, reasoning_effort=EXCLUDED.reasoning_effort, updated_at=NOW()",
            )
            .bind(key)
            .bind(&settings.cwd)
            .bind(&settings.reasoning_effort)
            .execute(pool)
            .await?;
        } else {
            self.memory
                .lock()
                .unwrap()
                .settings
                .insert(key.to_owned(), settings.clone());
        }
        Ok(())
    }
}
