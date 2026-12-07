use super::{HandoffRecord, ResumeKey, SessionRepository};
use crate::error::Result;
use sqlx::types::Json;
use std::collections::HashSet;

impl SessionRepository {
    pub async fn delete_session(&self, key: &str) -> Result<Vec<String>> {
        Ok(self.delete_session_with_handoffs(key).await?.0)
    }

    pub async fn delete_session_with_handoffs(
        &self,
        key: &str,
    ) -> Result<(Vec<String>, Vec<HandoffRecord>)> {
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
            let handoffs: Vec<Json<HandoffRecord>> = sqlx::query_scalar(
                "DELETE FROM kotoyose.handoffs WHERE conversation_key=$1 RETURNING record",
            )
            .bind(key)
            .fetch_all(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok((keys, handoffs.into_iter().map(|record| record.0).collect()));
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
        let mut handoffs = Vec::new();
        memory.handoffs.retain(|(conversation, _), record| {
            if conversation == key {
                handoffs.push(record.clone());
                return false;
            }
            true
        });
        memory.cwd_changed_at.remove(key);
        Ok((keys, handoffs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SessionSettingsPatch, StoragePool};

    /// メモリ版の cwd 時刻は設定行と一緒に消え、削除後に残らない。
    #[tokio::test]
    async fn deleting_a_session_prunes_its_cwd_time() {
        let sessions = SessionRepository::new(StoragePool::memory());
        sessions
            .patch_session_settings(
                "gone",
                &SessionSettingsPatch {
                    cwd: Some(Some("/a".into())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(
            sessions
                .memory
                .lock()
                .unwrap()
                .cwd_changed_at
                .contains_key("gone")
        );
        sessions.delete_session("gone").await.unwrap();
        assert!(sessions.memory.lock().unwrap().cwd_changed_at.is_empty());
    }
}
