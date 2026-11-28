use crate::error::{Result, StorageError};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use chrono::{DateTime, Utc};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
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
/// JSON 全体を AES-256-GCM で暗号化するファイルストア。鍵や平文の Debug 出力は提供しない。
pub struct SecretStore {
    path: PathBuf,
    key: [u8; 32],
    lock: Mutex<()>,
}
impl SecretStore {
    pub fn new(path: impl Into<PathBuf>, key: [u8; 32]) -> Self {
        Self {
            path: path.into(),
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
            Ok(v) => v,
            Err(std::env::VarError::NotPresent) => std::fs::read_to_string(key_file)?,
            Err(_) => return Err(StorageError::Invalid("master key encoding")),
        };
        Self::from_encoded_key(path, &encoded)
    }
    fn file_lock(&self) -> Result<std::fs::File> {
        let mut path = self.path.as_os_str().to_owned();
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
        let bytes = match std::fs::read(&self.path) {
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
            .path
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
            std::fs::rename(&temporary, &self.path)?;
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
        Ok(self.read()?.into_values().map(|s| s.metadata).collect())
    }
}
