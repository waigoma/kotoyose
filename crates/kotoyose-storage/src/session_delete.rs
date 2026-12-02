use super::{ResumeKey, SessionRepository};
use crate::error::Result;
use std::collections::HashSet;

impl SessionRepository {
    pub async fn delete_session(&self, key: &str) -> Result<Vec<String>> {
        if let Some(pool) = self.pool.postgres() {
            let mut tx = pool.begin().await?;
            let candidates: Vec<String> = sqlx::query_scalar(
                "SELECT conversation_key FROM kotoyose.sessions
                 WHERE conversation_key=$1 OR strpos(conversation_key, ':' || $1 || ':') > 0",
            )
            .bind(key)
            .fetch_all(&mut *tx)
            .await?;
            let keys: Vec<_> = candidates
                .into_iter()
                .filter(|stored| ResumeKey::belongs_to(stored, key))
                .collect();
            sqlx::query("DELETE FROM kotoyose.interactions WHERE conversation_key=$1")
                .bind(key)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM kotoyose.sessions WHERE conversation_key=ANY($1)")
                .bind(&keys)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM kotoyose.session_titles WHERE conversation_key=$1")
                .bind(key)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM kotoyose.session_settings WHERE conversation_key=$1")
                .bind(key)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(keys);
        }
        let mut memory = self.memory.lock().unwrap();
        let mut deleted = HashSet::new();
        memory.interactions.retain(|row| {
            if row.conversation_key.as_deref() == Some(key) {
                deleted.insert(row.id);
                return false;
            }
            true
        });
        memory
            .events
            .retain(|event| !deleted.contains(&event.interaction_id));
        let keys: Vec<_> = memory
            .sessions
            .keys()
            .filter(|stored| ResumeKey::belongs_to(stored, key))
            .cloned()
            .collect();
        for stored in &keys {
            memory.sessions.remove(stored);
        }
        memory.titles.remove(key);
        memory.settings.remove(key);
        Ok(keys)
    }
}
