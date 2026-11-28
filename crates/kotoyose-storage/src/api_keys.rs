use crate::{
    StoragePool,
    error::{Result, StorageError},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use subtle::ConstantTimeEq;
#[derive(Clone, Debug, Serialize, Deserialize, sqlx::FromRow)]
/// トークン本体とハッシュを含まない公開メタデータ。
pub struct ApiKeyMetadata {
    pub id: i64,
    pub name: String,
    pub caller: Option<String>,
    pub prefix: String,
    pub last4: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}
#[derive(Clone, sqlx::FromRow)]
struct StoredKey {
    #[sqlx(flatten)]
    metadata: ApiKeyMetadata,
    key_hash: String,
}
#[derive(Clone, Default)]
/// clone 間でメモリデータを共有する認証ストア。永続化する値は SHA-256 ダイジェストのみ。
pub struct ApiKeyStore {
    pool: StoragePool,
    rows: Arc<Mutex<Vec<StoredKey>>>,
}
impl ApiKeyStore {
    pub fn new(pool: impl Into<StoragePool>) -> Self {
        Self {
            pool: pool.into(),
            ..Self::default()
        }
    }
    /// 名前は空文字・重複不可。返却トークンの平文はこの発行時だけ取得できる。
    pub async fn create(
        &self,
        name: &str,
        client: Option<&str>,
    ) -> Result<(ApiKeyMetadata, String)> {
        if name.trim().is_empty() {
            return Err(StorageError::Invalid("empty key name"));
        }
        let mut random = [0; 32];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| StorageError::Crypto)?;
        let token = format!("kys_{}", BASE64_URL_SAFE_NO_PAD.encode(random));
        let digest = hex::encode(Sha256::digest(token.as_bytes()));
        let prefix = &token[..8];
        let last4 = &token[token.len() - 4..];
        let metadata = if let Some(pool) = self.pool.postgres() {
            sqlx::query_as::<_,ApiKeyMetadata>("INSERT INTO kotoyose.api_keys(name,caller,key_hash,prefix,last4) VALUES($1,$2,$3,$4,$5) RETURNING *")
                .bind(name).bind(client).bind(&digest).bind(prefix).bind(last4).fetch_one(pool).await?
        } else {
            let mut rows = self.rows.lock().map_err(|_| StorageError::Lock)?;
            if rows.iter().any(|r| r.metadata.name == name) {
                return Err(StorageError::Invalid("duplicate key name"));
            }
            let metadata = ApiKeyMetadata {
                id: rows.iter().map(|r| r.metadata.id).max().unwrap_or(0) + 1,
                name: name.into(),
                caller: client.map(str::to_owned),
                prefix: prefix.into(),
                last4: last4.into(),
                created_at: Utc::now(),
                last_used_at: None,
                revoked_at: None,
            };
            rows.push(StoredKey {
                metadata: metadata.clone(),
                key_hash: digest,
            });
            metadata
        };
        Ok((metadata, token))
    }
    pub async fn list(&self) -> Result<Vec<ApiKeyMetadata>> {
        if let Some(pool) = self.pool.postgres() {
            Ok(
                sqlx::query_as("SELECT * FROM kotoyose.api_keys ORDER BY id")
                    .fetch_all(pool)
                    .await?,
            )
        } else {
            Ok(self
                .rows
                .lock()
                .map_err(|_| StorageError::Lock)?
                .iter()
                .map(|r| r.metadata.clone())
                .collect())
        }
    }
    /// 未知・失効済みのキーは None。成功時には最終利用時刻を更新する。
    pub async fn authenticate(&self, token: &str) -> Result<Option<ApiKeyMetadata>> {
        if !token.starts_with("kys_") {
            return Ok(None);
        }
        let digest = hex::encode(Sha256::digest(token.as_bytes()));
        if let Some(pool) = self.pool.postgres() {
            let row = sqlx::query_as::<_, StoredKey>(
                "UPDATE kotoyose.api_keys SET last_used_at=now() WHERE key_hash=$1 AND revoked_at IS NULL RETURNING *",
            )
            .bind(&digest)
            .fetch_optional(pool)
            .await?;
            if let Some(row) = row
                && bool::from(row.key_hash.as_bytes().ct_eq(digest.as_bytes()))
            {
                return Ok(Some(row.metadata));
            }
            Ok(None)
        } else {
            let mut rows = self.rows.lock().map_err(|_| StorageError::Lock)?;
            let row = rows.iter_mut().find(|r| {
                bool::from(r.key_hash.as_bytes().ct_eq(digest.as_bytes()))
                    && r.metadata.revoked_at.is_none()
            });
            Ok(row.map(|r| {
                r.metadata.last_used_at = Some(Utc::now());
                r.metadata.clone()
            }))
        }
    }
    pub async fn revoke(&self, name: &str) -> Result<Option<ApiKeyMetadata>> {
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query_as("UPDATE kotoyose.api_keys SET revoked_at=COALESCE(revoked_at,now()) WHERE name=$1 RETURNING *").bind(name).fetch_optional(pool).await?)
        } else {
            Ok(self
                .rows
                .lock()
                .map_err(|_| StorageError::Lock)?
                .iter_mut()
                .find(|r| r.metadata.name == name)
                .map(|r| {
                    r.metadata.revoked_at.get_or_insert_with(Utc::now);
                    r.metadata.clone()
                }))
        }
    }
    /// 失効済みのキーだけを削除する。未失効・存在しない場合は false。
    pub async fn delete(&self, name: &str) -> Result<bool> {
        if let Some(pool) = self.pool.postgres() {
            Ok(sqlx::query(
                "DELETE FROM kotoyose.api_keys WHERE name=$1 AND revoked_at IS NOT NULL",
            )
            .bind(name)
            .execute(pool)
            .await?
            .rows_affected()
                > 0)
        } else {
            let mut rows = self.rows.lock().map_err(|_| StorageError::Lock)?;
            let len = rows.len();
            rows.retain(|r| r.metadata.name != name || r.metadata.revoked_at.is_none());
            Ok(rows.len() != len)
        }
    }
}
