use crate::error::{Result, StorageError};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use chrono::{DateTime, Utc};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
#[derive(Clone, Debug, Serialize, Deserialize)]
/// 値を含まない秘密情報の一覧要素。
pub struct SecretMetadata {
    pub name: String,
    pub purpose: Option<String>,
    pub version: u64,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub key_id: Option<String>,
    #[serde(default)]
    pub last4: Option<String>,
    #[serde(default = "default_true")]
    pub decryptable: bool,
}
fn default_true() -> bool {
    true
}

enum Backend {
    File(PathBuf),
    Postgres(sqlx::PgPool),
}

#[derive(Serialize, Deserialize)]
struct Secret {
    metadata: SecretMetadata,
    value: String,
}
#[derive(Serialize, Deserialize)]
struct Envelope {
    format: u32,
    nonce: String,
    ciphertext: String,
}
/// ファイル全体または v1 PostgreSQL 行を AES-256-GCM で保護する。鍵や平文の Debug 出力は提供しない。
pub struct SecretStore {
    backend: Backend,
    key: [u8; 32],
    lock: Mutex<()>,
}
impl SecretStore {
    pub fn new(path: impl Into<PathBuf>, key: [u8; 32]) -> Self {
        Self {
            backend: Backend::File(path.into()),
            key,
            lock: Mutex::new(()),
        }
    }
    /// 32 bytes の鍵を標準 Base64 または 64 桁の hex から読み取る。
    pub fn from_encoded_key(path: impl Into<PathBuf>, encoded: &str) -> Result<Self> {
        let encoded = encoded.trim();
        let bytes = if encoded.len() == 64 {
            hex::decode(encoded).map_err(|_| StorageError::Invalid("master key encoding"))?
        } else {
            BASE64_STANDARD
                .decode(encoded)
                .map_err(|_| StorageError::Invalid("master key encoding"))?
        };
        Ok(Self::new(
            path,
            bytes
                .try_into()
                .map_err(|_| StorageError::Invalid("master key length"))?,
        ))
    }
    /// 指定環境変数を優先し、未設定なら鍵ファイルを読む。鍵の自動生成は行わない。
    pub fn from_env_or_file(
        path: impl Into<PathBuf>,
        variable: &str,
        key_file: &Path,
    ) -> Result<Self> {
        let encoded = match std::env::var(variable) {
            Ok(v) if !v.is_empty() => v,
            Ok(_) | Err(std::env::VarError::NotPresent) => {
                let raw = std::fs::read(key_file)?;
                if let Ok(key) = <[u8; 32]>::try_from(raw.as_slice()) {
                    return Ok(Self::new(path, key));
                }
                String::from_utf8(raw).map_err(|_| StorageError::Invalid("master key encoding"))?
            }
            Err(_) => return Err(StorageError::Invalid("master key encoding")),
        };
        Self::from_encoded_key(path, &encoded)
    }
    fn path(&self) -> Result<&Path> {
        match &self.backend {
            Backend::File(path) => Ok(path),
            Backend::Postgres(_) => Err(StorageError::Invalid(
                "Postgres requires async secret methods",
            )),
        }
    }
    fn file_lock(&self) -> Result<std::fs::File> {
        let mut path = self.path()?.as_os_str().to_owned();
        path.push(".lock");
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(PathBuf::from(path))?;
        file.lock()?;
        Ok(file)
    }
    fn read(&self) -> Result<BTreeMap<String, Secret>> {
        let bytes = match std::fs::read(self.path()?) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(e.into()),
        };
        let envelope: Envelope = serde_json::from_slice(&bytes)?;
        if envelope.format != 1 {
            return Err(StorageError::Invalid("secret file version"));
        }
        let nonce = BASE64_STANDARD
            .decode(envelope.nonce)
            .map_err(|_| StorageError::Crypto)?;
        if nonce.len() != 12 {
            return Err(StorageError::Crypto);
        }
        let ciphertext = BASE64_STANDARD
            .decode(envelope.ciphertext)
            .map_err(|_| StorageError::Crypto)?;
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| StorageError::Crypto)?;
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: b"kotoyose-secrets-v1",
                },
            )
            .map_err(|_| StorageError::Crypto)?;
        Ok(serde_json::from_slice(&plaintext)?)
    }
    fn write(&self, secrets: &BTreeMap<String, Secret>) -> Result<()> {
        let mut nonce = [0; 12];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| StorageError::Crypto)?;
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| StorageError::Crypto)?;
        let plaintext = serde_json::to_vec(secrets)?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &plaintext,
                    aad: b"kotoyose-secrets-v1",
                },
            )
            .map_err(|_| StorageError::Crypto)?;
        let parent = self
            .path()?
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let temporary = parent.join(format!(".kotoyose-secrets-{}", uuid::Uuid::new_v4()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let result = (|| {
            let mut file = options.open(&temporary)?;
            file.write_all(&serde_json::to_vec(&Envelope {
                format: 1,
                nonce: BASE64_STANDARD.encode(nonce),
                ciphertext: BASE64_STANDARD.encode(ciphertext),
            })?)?;
            file.sync_all()?;
            std::fs::rename(&temporary, self.path()?)?;
            std::fs::File::open(parent)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(temporary);
        }
        result
    }
    /// 更新ごとに version を増加し、同一ディレクトリ内の一時ファイルから原子的に置換する。
    pub fn set(&self, name: &str, value: &str, purpose: Option<&str>) -> Result<SecretMetadata> {
        if name.trim().is_empty() {
            return Err(StorageError::Invalid("empty secret name"));
        }
        let _guard = self.lock.lock().map_err(|_| StorageError::Lock)?;
        let _file_guard = self.file_lock()?;
        let mut secrets = self.read()?;
        let version = secrets.get(name).map_or(Ok(1), |s| {
            s.metadata
                .version
                .checked_add(1)
                .ok_or(StorageError::Invalid("secret version overflow"))
        })?;
        let metadata = SecretMetadata {
            name: name.into(),
            purpose: purpose.map(str::to_owned),
            version,
            updated_at: Utc::now(),
            key_id: Some(self.key_id()),
            last4: Some(last4(value)),
            decryptable: true,
        };
        secrets.insert(
            name.into(),
            Secret {
                metadata: metadata.clone(),
                value: value.into(),
            },
        );
        self.write(&secrets)?;
        Ok(metadata)
    }
    /// 存在しなければ None。鍵の不一致・改ざん・不正な形式はエラーにする。
    pub fn get(&self, name: &str) -> Result<Option<String>> {
        let _guard = self.lock.lock().map_err(|_| StorageError::Lock)?;
        let _file_guard = self.file_lock()?;
        Ok(self.read()?.remove(name).map(|s| s.value))
    }
    pub fn delete(&self, name: &str) -> Result<bool> {
        let _guard = self.lock.lock().map_err(|_| StorageError::Lock)?;
        let _file_guard = self.file_lock()?;
        let mut secrets = self.read()?;
        let found = secrets.remove(name).is_some();
        if found {
            self.write(&secrets)?;
        }
        Ok(found)
    }
    /// 暗号化ファイルを検証し、秘密値を含まないメタデータだけを返す。
    pub fn list_metadata(&self) -> Result<Vec<SecretMetadata>> {
        let _guard = self.lock.lock().map_err(|_| StorageError::Lock)?;
        let _file_guard = self.file_lock()?;
        Ok(self
            .read()?
            .into_values()
            .map(|mut s| {
                s.metadata.last4 = Some(last4(&s.value));
                s.metadata.decryptable = true;
                s.metadata
            })
            .collect())
    }
}

fn last4(value: &str) -> String {
    let chars: Vec<_> = value.chars().collect();
    if chars.len() < 4 {
        String::new()
    } else {
        chars[chars.len() - 4..].iter().collect()
    }
}

impl SecretStore {
    /// v1 の行単位暗号化形式を扱う PostgreSQL ストアを作成する。
    pub fn new_postgres(pool: sqlx::PgPool, key: [u8; 32]) -> Self {
        Self {
            backend: Backend::Postgres(pool),
            key,
            lock: Mutex::new(()),
        }
    }
    /// 同じマスター鍵で PostgreSQL バックエンドへ切り替える。
    pub fn with_postgres(self, pool: sqlx::PgPool) -> Self {
        Self::new_postgres(pool, self.key)
    }
    /// マスター鍵の SHA-256 の先頭 8 桁 (小文字 hex) を返す。
    pub fn key_id(&self) -> String {
        hex::encode(Sha256::digest(self.key))[..8].to_owned()
    }
    /// PostgreSQL の v1 テーブルを作成する。ファイルストアでは何もしない。
    pub async fn ensure_schema(&self) -> Result<()> {
        if let Backend::Postgres(pool) = &self.backend {
            sqlx::raw_sql(
                "CREATE SCHEMA IF NOT EXISTS kotoyose;
                CREATE TABLE IF NOT EXISTS kotoyose.secrets (
                name TEXT PRIMARY KEY, purpose TEXT NOT NULL, ciphertext BYTEA NOT NULL,
                nonce BYTEA NOT NULL, key_id TEXT NOT NULL, last4 TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL, updated_at TIMESTAMPTZ NOT NULL,
                updated_by TEXT NULL, version INTEGER NOT NULL)",
            )
            .execute(pool)
            .await?;
        }
        Ok(())
    }
    /// 秘密値を復号する。鍵の不一致や改ざんはエラーにする。
    pub async fn get_async(&self, name: &str) -> Result<Option<String>> {
        let Backend::Postgres(pool) = &self.backend else {
            return self.get(name);
        };
        let Some(row) = sqlx::query(
            "SELECT ciphertext, nonce, key_id, version FROM kotoyose.secrets WHERE name=$1",
        )
        .bind(name)
        .fetch_optional(pool)
        .await?
        else {
            return Ok(None);
        };
        let key_id: String = row.try_get("key_id")?;
        let nonce: Vec<u8> = row.try_get("nonce")?;
        if key_id != self.key_id() || nonce.len() != 12 {
            return Err(StorageError::Crypto);
        }
        let version: i32 = row.try_get("version")?;
        let ciphertext: Vec<u8> = row.try_get("ciphertext")?;
        let aad = format!("{name}|{version}|{key_id}");
        let plaintext = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|_| StorageError::Crypto)?
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| StorageError::Crypto)?;
        Ok(Some(
            String::from_utf8(plaintext).map_err(|_| StorageError::Crypto)?,
        ))
    }
    /// 更新を直列化し、v1 AAD に含める version と保存する version を一致させる。
    pub async fn set_async(
        &self,
        name: &str,
        value: &str,
        purpose: Option<&str>,
    ) -> Result<SecretMetadata> {
        let Backend::Postgres(pool) = &self.backend else {
            return self.set(name, value, purpose);
        };
        if name.trim().is_empty() {
            return Err(StorageError::Invalid("empty secret name"));
        }
        let mut tx = pool.begin().await?;
        // 存在しない行への同時 INSERT も保護するため、行ロックではなく名前単位のロックを使う。
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(name)
            .execute(&mut *tx)
            .await?;
        let previous: Option<i32> =
            sqlx::query_scalar("SELECT version FROM kotoyose.secrets WHERE name=$1 FOR UPDATE")
                .bind(name)
                .fetch_optional(&mut *tx)
                .await?;
        let version = previous
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(StorageError::Invalid("secret version overflow"))?;
        let key_id = self.key_id();
        let mut nonce = [0; 12];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| StorageError::Crypto)?;
        let aad = format!("{name}|{version}|{key_id}");
        let ciphertext = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|_| StorageError::Crypto)?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: value.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| StorageError::Crypto)?;
        let row = sqlx::query("INSERT INTO kotoyose.secrets (name,purpose,ciphertext,nonce,key_id,last4,created_at,updated_at,version)
            VALUES ($1,$2,$3,$4,$5,$6,now(),now(),$7) ON CONFLICT (name) DO UPDATE SET
            purpose=EXCLUDED.purpose,ciphertext=EXCLUDED.ciphertext,nonce=EXCLUDED.nonce,key_id=EXCLUDED.key_id,
            last4=EXCLUDED.last4,updated_at=EXCLUDED.updated_at,version=EXCLUDED.version
            RETURNING name,purpose,version,updated_at,key_id,last4")
            .bind(name).bind(purpose.unwrap_or("")).bind(ciphertext).bind(nonce.as_slice()).bind(&key_id).bind(last4(value)).bind(version)
            .fetch_one(&mut *tx).await?;
        if row.try_get::<i32, _>("version")? != version {
            tx.rollback().await?;
            return Err(StorageError::Invalid("secret version mismatch"));
        }
        let metadata = self.pg_metadata(&row)?;
        tx.commit().await?;
        Ok(metadata)
    }
    /// 同名の秘密値がない場合だけ作成する。競合時は既存値を変更せず None。
    pub async fn create_async(
        &self,
        name: &str,
        value: &str,
        purpose: Option<&str>,
    ) -> Result<Option<SecretMetadata>> {
        if name.trim().is_empty() {
            return Err(StorageError::Invalid("empty secret name"));
        }
        let Backend::Postgres(pool) = &self.backend else {
            let _guard = self.lock.lock().map_err(|_| StorageError::Lock)?;
            let _file_guard = self.file_lock()?;
            let mut secrets = self.read()?;
            if secrets.contains_key(name) {
                return Ok(None);
            }
            let metadata = SecretMetadata {
                name: name.into(),
                purpose: purpose.map(str::to_owned),
                version: 1,
                updated_at: Utc::now(),
                key_id: Some(self.key_id()),
                last4: Some(last4(value)),
                decryptable: true,
            };
            secrets.insert(
                name.into(),
                Secret {
                    metadata: metadata.clone(),
                    value: value.into(),
                },
            );
            self.write(&secrets)?;
            return Ok(Some(metadata));
        };
        let key_id = self.key_id();
        let mut nonce = [0; 12];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| StorageError::Crypto)?;
        let aad = format!("{name}|1|{key_id}");
        let ciphertext = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|_| StorageError::Crypto)?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: value.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| StorageError::Crypto)?;
        let row = sqlx::query("INSERT INTO kotoyose.secrets (name,purpose,ciphertext,nonce,key_id,last4,created_at,updated_at,version) VALUES ($1,$2,$3,$4,$5,$6,now(),now(),1) ON CONFLICT (name) DO NOTHING RETURNING name,purpose,version,updated_at,key_id,last4")
            .bind(name).bind(purpose.unwrap_or("")).bind(ciphertext).bind(nonce.as_slice()).bind(&key_id).bind(last4(value)).fetch_optional(pool).await?;
        row.as_ref().map(|r| self.pg_metadata(r)).transpose()
    }

    /// 作成時のメタデータが現在も一致する行だけをロールバックする。他の更新は消さない。
    pub async fn delete_created_async(&self, created: &SecretMetadata) -> Result<bool> {
        let Backend::Postgres(pool) = &self.backend else {
            let _guard = self.lock.lock().map_err(|_| StorageError::Lock)?;
            let _file_guard = self.file_lock()?;
            let mut secrets = self.read()?;
            let matches = secrets.get(&created.name).is_some_and(|s| {
                s.metadata.version == created.version
                    && s.metadata.updated_at == created.updated_at
                    && s.metadata.key_id == created.key_id
            });
            if matches {
                secrets.remove(&created.name);
                self.write(&secrets)?;
            }
            return Ok(matches);
        };
        Ok(sqlx::query("DELETE FROM kotoyose.secrets WHERE name=$1 AND version=$2 AND updated_at=$3 AND key_id=$4")
            .bind(&created.name).bind(i32::try_from(created.version).map_err(|_| StorageError::Invalid("secret version"))?).bind(created.updated_at).bind(&created.key_id).execute(pool).await?.rows_affected() > 0)
    }

    /// 秘密値を削除し、存在していたかを返す。
    pub async fn delete_async(&self, name: &str) -> Result<bool> {
        let Backend::Postgres(pool) = &self.backend else {
            return self.delete(name);
        };
        Ok(sqlx::query("DELETE FROM kotoyose.secrets WHERE name=$1")
            .bind(name)
            .execute(pool)
            .await?
            .rows_affected()
            > 0)
    }
    /// 復号せず全行を列挙する。異なる鍵の行は decryptable=false とする。
    pub async fn list_metadata_async(&self) -> Result<Vec<SecretMetadata>> {
        let Backend::Postgres(pool) = &self.backend else {
            return self.list_metadata();
        };
        sqlx::query("SELECT name,purpose,version,updated_at,key_id,last4 FROM kotoyose.secrets ORDER BY name")
            .fetch_all(pool).await?.iter().map(|row| self.pg_metadata(row)).collect()
    }
    fn pg_metadata(&self, row: &sqlx::postgres::PgRow) -> Result<SecretMetadata> {
        let key_id: String = row.try_get("key_id")?;
        Ok(SecretMetadata {
            name: row.try_get("name")?,
            purpose: Some(row.try_get("purpose")?),
            version: u64::try_from(row.try_get::<i32, _>("version")?)
                .map_err(|_| StorageError::Invalid("secret version"))?,
            updated_at: row.try_get("updated_at")?,
            decryptable: key_id == self.key_id(),
            key_id: Some(key_id),
            last4: Some(row.try_get("last4")?),
        })
    }
}

#[cfg(test)]
mod create_tests {
    use super::*;
    #[tokio::test]
    async fn create_only_and_rollback_preserve_foreign_updates() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretStore::new(dir.path().join("secrets"), [7; 32]);
        let created = store
            .create_async("name", "ours", None)
            .await
            .unwrap()
            .unwrap();
        assert!(
            store
                .create_async("name", "other", None)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(store.get("name").unwrap().as_deref(), Some("ours"));
        store.set("name", "foreign", None).unwrap();
        assert!(!store.delete_created_async(&created).await.unwrap());
        assert_eq!(store.get("name").unwrap().as_deref(), Some("foreign"));
        let created = store
            .create_async("new", "ours", None)
            .await
            .unwrap()
            .unwrap();
        assert!(store.delete_created_async(&created).await.unwrap());
        assert!(store.get("new").unwrap().is_none());
    }

    #[tokio::test]
    async fn concurrent_file_stores_have_one_creator() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let store = SecretStore::new(&path, [7; 32]);
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    tokio::runtime::Builder::new_current_thread()
                        .build()
                        .unwrap()
                        .block_on(store.create_async("shared", "value", None))
                        .unwrap()
                        .is_some()
                })
            })
            .collect();
        assert_eq!(
            tasks
                .into_iter()
                .map(|t| usize::from(t.join().unwrap()))
                .sum::<usize>(),
            1
        );
    }
}
