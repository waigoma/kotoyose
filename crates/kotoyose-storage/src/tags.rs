//! タグ (種類・項目名・タグ) の保存。規則の検査はドメインが行い、ここは受け取った値を保存する。
//! 返す一覧は各項目内で文字列順に並べ、PostgreSQL と メモリで順序を揃える。
use crate::{
    StoragePool,
    error::{Result, StorageError},
};
use kotoyose_domain::TagKind;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// 種類ごとに、項目名から並べ替え済みのタグ一覧へ写す。
pub type TagMap = BTreeMap<TagKind, BTreeMap<String, Vec<String>>>;

/// メモリ版の保存先。キーは (種類, 項目名)。
type MemoryTags = BTreeMap<(TagKind, String), Vec<String>>;

#[derive(Clone)]
pub struct TagStore {
    pool: StoragePool,
    memory: Arc<Mutex<MemoryTags>>,
}

impl TagStore {
    pub fn new(pool: impl Into<StoragePool>) -> Self {
        Self {
            pool: pool.into(),
            memory: Arc::default(),
        }
    }

    /// タグを持つ項目だけを返す。
    pub async fn all(&self) -> Result<TagMap> {
        let mut map = TagMap::new();
        if let Some(pool) = self.pool.postgres() {
            let rows: Vec<(String, String, String)> =
                sqlx::query_as("SELECT kind, name, tag FROM kotoyose.tags")
                    .fetch_all(pool)
                    .await?;
            for (kind, name, tag) in rows {
                let kind =
                    TagKind::from_name(&kind).ok_or(StorageError::Invalid("unknown tag kind"))?;
                map.entry(kind)
                    .or_default()
                    .entry(name)
                    .or_default()
                    .push(tag);
            }
        } else {
            let memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
            for ((kind, name), tags) in memory.iter() {
                map.entry(*kind)
                    .or_default()
                    .insert(name.clone(), tags.clone());
            }
        }
        for names in map.values_mut() {
            for tags in names.values_mut() {
                tags.sort();
            }
        }
        Ok(map)
    }

    /// 項目のタグを丸ごと置き換える。空の一覧は項目を消すのと同じ。
    pub async fn replace(&self, kind: TagKind, name: &str, tags: &[String]) -> Result<()> {
        if let Some(pool) = self.pool.postgres() {
            let mut tx = pool.begin().await?;
            sqlx::query("DELETE FROM kotoyose.tags WHERE kind = $1 AND name = $2")
                .bind(kind.as_str())
                .bind(name)
                .execute(&mut *tx)
                .await?;
            for tag in tags {
                sqlx::query(
                    "INSERT INTO kotoyose.tags(kind, name, tag) VALUES ($1, $2, $3)
                     ON CONFLICT (kind, name, tag) DO NOTHING",
                )
                .bind(kind.as_str())
                .bind(name)
                .bind(tag)
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await?;
            return Ok(());
        }
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let key = (kind, name.to_owned());
        if tags.is_empty() {
            memory.remove(&key);
        } else {
            let mut list = tags.to_vec();
            list.sort();
            list.dedup();
            memory.insert(key, list);
        }
        Ok(())
    }

    /// 項目とそのタグを消す。存在しなくてもエラーにしない。
    pub async fn delete_entity(&self, kind: TagKind, name: &str) -> Result<()> {
        if let Some(pool) = self.pool.postgres() {
            sqlx::query("DELETE FROM kotoyose.tags WHERE kind = $1 AND name = $2")
                .bind(kind.as_str())
                .bind(name)
                .execute(pool)
                .await?;
            return Ok(());
        }
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        memory.remove(&(kind, name.to_owned()));
        Ok(())
    }

    /// 改名先が既にタグを持つときは和集合にする。同じ名前なら何もしない。
    pub async fn rename_entity(&self, kind: TagKind, from: &str, to: &str) -> Result<()> {
        if from == to {
            return Ok(());
        }
        if let Some(pool) = self.pool.postgres() {
            let mut tx = pool.begin().await?;
            sqlx::query(
                "INSERT INTO kotoyose.tags(kind, name, tag)
                 SELECT kind, $3, tag FROM kotoyose.tags WHERE kind = $1 AND name = $2
                 ON CONFLICT (kind, name, tag) DO NOTHING",
            )
            .bind(kind.as_str())
            .bind(from)
            .bind(to)
            .execute(&mut *tx)
            .await?;
            sqlx::query("DELETE FROM kotoyose.tags WHERE kind = $1 AND name = $2")
                .bind(kind.as_str())
                .bind(from)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(());
        }
        let mut memory = self.memory.lock().map_err(|_| StorageError::Lock)?;
        let Some(moved) = memory.remove(&(kind, from.to_owned())) else {
            return Ok(());
        };
        let target = memory.entry((kind, to.to_owned())).or_default();
        target.extend(moved);
        target.sort();
        target.dedup();
        Ok(())
    }
}
