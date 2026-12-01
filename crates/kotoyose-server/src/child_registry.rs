//! Python v1 と共有する Child 登録・一度限りの HMAC コードの永続化。
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

/// 既存フィールドを失わず、変更を同一ディレクトリへの rename で保存する。
pub struct ChildRegistry {
    home: PathBuf,
    secret: Vec<u8>,
    /// 登録コードに埋める Host 証明書の SHA-256。
    pub host_fingerprint: String,
    data: Mutex<Value>,
}

/// 失効済み Child の永続レコードを削除した結果。
pub enum PurgeOutcome {
    Deleted,
    NotFound,
    NotRevoked,
}

/// v1 の Child 名制約。ASCII 英数字で始まる 1〜64 文字。
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

pub(crate) fn random_bytes(len: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; len];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("random generation failed"))?;
    Ok(bytes)
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.context("persist Child state")
}

impl ChildRegistry {
    pub(crate) fn open(home: PathBuf, host_fingerprint: String) -> Result<Self> {
        std::fs::create_dir_all(&home)?;
        let secret_path = home.join("host.secret");
        let secret = match std::fs::read(&secret_path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let bytes = random_bytes(32)?;
                atomic_write(&secret_path, &bytes)?;
                bytes
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(secret.len() == 32, "host.secret must contain 32 bytes");
        let data = match std::fs::read(home.join("children.json")) {
            Ok(raw) => serde_json::from_slice(&raw)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({"children":[],"codes":[]}),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            data["children"].is_array() && data["codes"].is_array(),
            "invalid children.json"
        );
        Ok(Self {
            home,
            secret,
            host_fingerprint,
            data: Mutex::new(data),
        })
    }

    fn change<T>(&self, update: impl FnOnce(&mut Value) -> Result<T>) -> Result<T> {
        let mut data = self.data.lock().expect("child registry");
        let mut next = data.clone();
        let result = update(&mut next)?;
        atomic_write(
            &self.home.join("children.json"),
            &serde_json::to_vec_pretty(&next)?,
        )?;
        *data = next;
        Ok(result)
    }

    /// 登録済み Child のコピー。証明書等も含むため管理 API では秘匿する。
    pub fn children(&self) -> Vec<Value> {
        self.data.lock().expect("child registry")["children"]
            .as_array()
            .expect("array")
            .clone()
    }

    /// v1 互換コードと RFC3339 有効期限を返す。名前はコードに任意で束縛する。
    pub fn issue(
        &self,
        address: &str,
        name: Option<&str>,
        ttl: std::time::Duration,
    ) -> Result<(String, String)> {
        ensure!(address.contains(':'), "invalid enrollment address");
        ensure!(name.is_none_or(valid_name), "invalid child name");
        let expires = chrono::Utc::now() + chrono::Duration::from_std(ttl)?;
        let nonce = URL_SAFE_NO_PAD.encode(random_bytes(32)?);
        let id = hex::encode(random_bytes(16)?);
        let mut claims = json!({"exp":expires.timestamp_millis(),"fp":self.host_fingerprint,"host":address,"id":id,"nonce":nonce,"v":1});
        if let Some(name) = name {
            claims["name"] = json!(name);
        }
        let body = serde_json::to_vec(&claims)?;
        let sig = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &self.secret), &body);
        self.change(|data| {
            data["codes"].as_array_mut().expect("array").push(json!({"attempts_left":3,"expires_at":expires.timestamp_millis(),"id":id,"secret_hash":hex::encode(Sha256::digest(nonce.as_bytes())),"used":false}));
            Ok(())
        })?;
        Ok((
            format!(
                "kyc1.{}.{}",
                URL_SAFE_NO_PAD.encode(body),
                URL_SAFE_NO_PAD.encode(sig.as_ref())
            ),
            expires.to_rfc3339(),
        ))
    }

    /// 有効な一度限りのコードで登録する。既存の有効な名前・証明書は上書きしない。
    pub fn enroll(&self, payload: &Value) -> Result<Value> {
        let name = payload["name"].as_str().context("child name is invalid")?;
        ensure!(valid_name(name), "child name is invalid");
        let cert_pem = payload["cert_pem"]
            .as_str()
            .context("enrollment is incomplete")?;
        let cert = pem::parse(cert_pem)?;
        ensure!(cert.tag() == "CERTIFICATE", "invalid child certificate");
        let (rest, _) = x509_parser::parse_x509_certificate(cert.contents())
            .map_err(|_| anyhow::anyhow!("invalid child certificate"))?;
        ensure!(rest.is_empty(), "invalid child certificate");
        let fingerprint = hex::encode(Sha256::digest(cert.contents()));
        ensure!(
            payload["fingerprint"] == fingerprint,
            "child certificate fingerprint mismatch"
        );
        let code = payload["code"]
            .as_str()
            .context("enrollment is incomplete")?;
        let pieces: Vec<_> = code.split('.').collect();
        ensure!(
            pieces.len() == 3 && pieces[0] == "kyc1",
            "enrollment code rejected"
        );
        let body = URL_SAFE_NO_PAD.decode(pieces[1])?;
        let signature = URL_SAFE_NO_PAD.decode(pieces[2])?;
        let claims: Value = serde_json::from_slice(&body)?;
        // 不正試行の回数も永続化するため、拒否結果を transaction の値にする。
        self.change(|data| {
            let children = data["children"].as_array().expect("array");
            ensure!(!children.iter().any(|c| c["name"] == name && c["revoked"] != true), "child name already enrolled");
            ensure!(!children.iter().any(|c| c["fingerprint"] == fingerprint && c["name"] != name && c["revoked"] != true), "child certificate already enrolled");
            let record = data["codes"].as_array_mut().expect("array").iter_mut().find(|c| c["id"] == claims["id"]).context("enrollment code rejected")?;
            let attempts = record["attempts_left"].as_u64().unwrap_or(0);
            if record["used"] == true || attempts == 0 { return Ok(Err(anyhow::anyhow!("enrollment code rejected"))); }
            record["attempts_left"] = json!(attempts - 1);
            let now = chrono::Utc::now().timestamp_millis();
            let nonce = claims["nonce"].as_str().unwrap_or("");
            let valid = record["expires_at"].as_i64().is_some_and(|t| t > now)
                && claims["exp"].as_i64().is_some_and(|t| t > now)
                && claims["fp"] == self.host_fingerprint && claims["v"] == 1
                && claims.get("name").is_none_or(|n| n == name)
                && record["secret_hash"] == hex::encode(Sha256::digest(nonce.as_bytes()))
                && hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, &self.secret), &body, &signature).is_ok();
            if !valid { return Ok(Err(anyhow::anyhow!("enrollment code rejected"))); }
            record["used"] = json!(true);
            let children = data["children"].as_array_mut().expect("array");
            let new = json!({"name":name,"fingerprint":fingerprint,"cert_pem":cert_pem,"generation":1,"revoked":false,"enrolled_at":chrono::Utc::now().to_rfc3339(),"last_heartbeat":null,"adapters":[],"mcp":[],"protocol":null,"version":null});
            let saved = if let Some(old) = children.iter_mut().find(|c| c["name"] == name) {
                let generation = old["generation"].as_u64().unwrap_or(1);
                old.as_object_mut().expect("child").extend(new.as_object().expect("child").clone());
                old["generation"] = json!(generation);
                old.as_object_mut().expect("child").remove("workspace_policy");
                old.clone()
            } else { children.push(new.clone()); new };
            Ok(Ok(saved))
        })?
    }

    /// TLS の leaf fingerprint のみを認証に使う。申告された名前は信頼しない。
    pub fn authenticate(&self, fingerprint: &str) -> Result<Value> {
        let record = self
            .children()
            .into_iter()
            .find(|c| c["fingerprint"] == fingerprint)
            .context("unknown child")?;
        if record["revoked"] == true {
            bail!("child revoked");
        }
        Ok(record)
    }

    /// Hello メタデータと最終 heartbeat を保存する。
    pub fn touch(&self, name: &str, hello: Option<&Value>) -> Result<()> {
        self.change(|data| {
            let child = data["children"]
                .as_array_mut()
                .expect("array")
                .iter_mut()
                .find(|c| c["name"] == name)
                .context("unknown child")?;
            ensure!(child["revoked"] != true, "child revoked");
            if let Some(hello) = hello {
                for key in [
                    "protocol",
                    "platform",
                    "workspace_roots",
                    "version",
                    "adapters",
                    "mcp",
                    "features",
                    "build_id",
                    "workspace_policy",
                ] {
                    if let Some(value) = hello.get(key) {
                        child[key] = value.clone();
                    } else {
                        child.as_object_mut().expect("child").remove(key);
                    }
                }
            }
            if let Some(roots) = hello
                .and_then(|h| h.get("workspace_policy"))
                .and_then(|p| p.get("workspace_roots"))
            {
                child["workspace_roots"] = roots.clone();
            }
            child["last_heartbeat"] = json!(chrono::Utc::now().to_rfc3339());
            Ok(())
        })
    }

    /// 失効は履歴を残し、世代を進める。未知の名前は変更しない。
    pub fn revoke(&self, name: &str) -> Result<()> {
        self.change(|data| {
            if let Some(child) = data["children"]
                .as_array_mut()
                .expect("array")
                .iter_mut()
                .find(|c| c["name"] == name)
                && child["revoked"] != true
            {
                child["revoked"] = json!(true);
                child["generation"] = json!(child["generation"].as_u64().unwrap_or(1) + 1);
            }
            Ok(())
        })
    }

    /// 失効済みの登録を削除し、永続化に失敗した場合はエラーを返す。
    pub fn purge_revoked(&self, name: &str) -> Result<PurgeOutcome> {
        self.change(|data| {
            let children = data["children"].as_array_mut().expect("array");
            let Some(index) = children.iter().position(|child| child["name"] == name) else {
                return Ok(PurgeOutcome::NotFound);
            };
            if children[index]["revoked"] != true {
                return Ok(PurgeOutcome::NotRevoked);
            }
            children.remove(index);
            Ok(PurgeOutcome::Deleted)
        })
    }
}
