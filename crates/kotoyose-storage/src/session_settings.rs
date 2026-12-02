use super::SessionRepository;
use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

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
                .filter(|stored| belongs_to(stored, key))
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
            .filter(|stored| belongs_to(stored, key))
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

fn belongs_to(stored: &str, key: &str) -> bool {
    if stored == key {
        return true;
    }
    // 再開用の既存キーは所有者と alias のバイト長を含む。
    let Some((owner_len, rest)) = stored.split_once(':') else {
        return false;
    };
    let Some(suffix) = owner_len
        .parse::<usize>()
        .ok()
        .and_then(|len| rest.get(len..))
        .and_then(|rest| rest.strip_prefix(':'))
        .and_then(|rest| rest.strip_prefix(key))
        .and_then(|rest| rest.strip_prefix(':'))
    else {
        return false;
    };
    suffix
        .split_once(':')
        .is_some_and(|(len, alias)| len == alias.len().to_string())
}

#[cfg(test)]
mod tests {
    use super::belongs_to;

    #[test]
    fn matches_exact_conversation_in_resume_keys() {
        assert!(belongs_to("3:猫:a:b:4:x:yz", "a:b"));
        assert!(belongs_to("a:b", "a:b"));
        assert!(!belongs_to("3:猫:a:b:4:x:yz", "a"));
        assert!(!belongs_to("3:猫:other:4:x:yz", "other:4"));
    }
}
