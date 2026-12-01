//! app-update/1 の公開 snapshot 検証とパッケージ転送。
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::Stream;
use kotoyose_protocol::Frame;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    pin::Pin,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

const MAX_SIZE: u64 = 64 * 1024 * 1024;
const CHUNK_SIZE: usize = 64 * 1024;
pub(crate) type Transfer = Pin<Box<dyn Stream<Item = Result<Frame>> + Send>>;

pub(crate) fn directory() -> PathBuf {
    std::env::var_os("KOTOYOSE_CHILD_UPDATES_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local/share/kotoyose/child-updates")
        })
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Offer {
    pub version: String,
    pub build_id: String,
    pub sha256: String,
    pub size: u64,
}

fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Offer {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version.len() <= 48 && semver::Version::parse(&self.version).is_ok(),
            "invalid version"
        );
        let (build, dirty) = self
            .build_id
            .split_once("-dirty-")
            .map_or((self.build_id.as_str(), None), |(b, d)| (b, Some(d)));
        ensure!(
            lower_hex(build, 40) && dirty.is_none_or(|d| lower_hex(d, 12)),
            "invalid build_id"
        );
        ensure!(lower_hex(&self.sha256, 64), "invalid sha256");
        ensure!(
            self.size > 0 && self.size <= MAX_SIZE,
            "invalid package size"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Publication {
    pub offer: Offer,
    path: PathBuf,
}

async fn regular(path: &Path) -> Result<tokio::fs::File> {
    ensure!(
        tokio::fs::symlink_metadata(path).await?.is_file(),
        "expected regular update file"
    );
    let file = tokio::fs::File::open(path).await?;
    ensure!(
        file.metadata().await?.is_file(),
        "expected regular update file"
    );
    Ok(file)
}

impl Publication {
    async fn load(root: &Path, platform: &str) -> Result<Self> {
        ensure!(
            ["windows-x64", "linux-x64", "linux-arm64"].contains(&platform),
            "unsupported platform"
        );
        let mut platform_root = root.join(platform);
        if platform == "windows-x64"
            && tokio::fs::symlink_metadata(platform_root.join("current"))
                .await
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            platform_root = root.to_path_buf();
        }
        let snapshot = tokio::fs::canonicalize(platform_root.join("current")).await?;
        ensure!(
            snapshot.parent() == Some(tokio::fs::canonicalize(&platform_root).await?.as_path())
                && snapshot
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(".release-")),
            "invalid snapshot"
        );
        let mut raw = Vec::new();
        regular(&snapshot.join("offer.json"))
            .await?
            .take(1025)
            .read_to_end(&mut raw)
            .await?;
        ensure!(raw.len() <= 1024, "oversized offer");
        let offer: Offer = serde_json::from_slice(&raw)?;
        offer.validate()?;
        let filename = if platform == "windows-x64" {
            format!("KotoyoseChild-Setup-{}.exe", offer.version)
        } else {
            format!("kotoyose-child-{}-{platform}.tar.gz", offer.version)
        };
        let path = snapshot.join(filename);
        ensure!(
            regular(&path).await?.metadata().await?.len() == offer.size,
            "package size mismatch"
        );
        Ok(Self { offer, path })
    }

    pub async fn current(root: &Path, platform: &str) -> Option<Self> {
        Self::load(root, platform).await.ok()
    }

    async fn open_verified(&self) -> Result<tokio::fs::File> {
        let mut file = regular(&self.path).await?;
        ensure!(
            file.metadata().await?.len() == self.offer.size,
            "package size changed"
        );
        let mut buffer = vec![0; CHUNK_SIZE];
        let mut hash = Sha256::new();
        let mut remaining = self.offer.size;
        while remaining > 0 {
            let len = remaining.min(CHUNK_SIZE as u64) as usize;
            file.read_exact(&mut buffer[..len])
                .await
                .context("verify update")?;
            hash.update(&buffer[..len]);
            remaining -= len as u64;
        }
        ensure!(
            hex::encode(hash.finalize()) == self.offer.sha256,
            "package digest mismatch"
        );
        ensure!(
            file.metadata().await?.len() == self.offer.size,
            "package size changed"
        );
        file.rewind().await?;
        Ok(file)
    }

    pub fn stream(self) -> Transfer {
        Box::pin(async_stream::try_stream! {
            let mut file = self.open_verified().await?;
            let mut buffer = vec![0; CHUNK_SIZE];
            let mut offset = 0;
            while offset < self.offer.size {
                let len = (self.offer.size - offset).min(CHUNK_SIZE as u64) as usize;
                file.read_exact(&mut buffer[..len]).await.context("stream update")?;
                yield Frame { stream: 0, kind: "app_update_chunk".into(), payload: json!({"offset":offset,"data":STANDARD.encode(&buffer[..len])}) };
                offset += len as u64;
            }
            yield Frame { stream: 0, kind: "app_update_end".into(), payload: json!({}) };
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    fn offer() -> Offer {
        Offer {
            version: "2.0.0".into(),
            build_id: "b".repeat(40),
            sha256: hex::encode(Sha256::digest(b"package")),
            size: 7,
        }
    }

    #[test]
    fn metadata_rejects_invalid_fields_and_size_boundaries() {
        let valid = serde_json::to_value(offer()).unwrap();
        for (field, value) in [
            ("version", json!("../2.0.0")),
            ("version", json!("02.0.0")),
            ("build_id", json!("unknown")),
            ("build_id", json!("b".repeat(39))),
            ("sha256", json!("g".repeat(64))),
            ("sha256", json!("a".repeat(63))),
            ("size", json!(0)),
            ("size", json!(MAX_SIZE + 1)),
            ("size", json!(-1)),
            ("size", json!(true)),
            ("size", json!(1.5)),
            ("extra", json!("unexpected")),
        ] {
            let mut row = valid.clone();
            row[field] = value;
            assert!(
                serde_json::from_value::<Offer>(row)
                    .and_then(|o| o.validate().map_err(serde::de::Error::custom))
                    .is_err(),
                "{field}"
            );
        }
        for size in [1, MAX_SIZE] {
            let mut o = offer();
            o.size = size;
            o.validate().unwrap();
        }
        let mut o = offer();
        o.build_id.push_str("-dirty-012345abcdef");
        o.validate().unwrap();
        o.build_id.push('0');
        assert!(o.validate().is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn layouts_fallback_and_invalid_publications() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        for platform in ["windows-x64", "linux-x64", "linux-arm64"] {
            let base = root.join(platform);
            let snapshot = base.join(".release-test");
            std::fs::create_dir_all(&snapshot).unwrap();
            let filename = if platform == "windows-x64" {
                "KotoyoseChild-Setup-2.0.0.exe".into()
            } else {
                format!("kotoyose-child-2.0.0-{platform}.tar.gz")
            };
            std::fs::write(
                snapshot.join("offer.json"),
                serde_json::to_vec(&offer()).unwrap(),
            )
            .unwrap();
            std::fs::write(snapshot.join(&filename), b"package").unwrap();
            std::os::unix::fs::symlink(".release-test", base.join("current")).unwrap();
            let publication = Publication::current(root, platform).await.unwrap();
            let mut transfer = publication.stream();
            assert_eq!(
                transfer.next().await.unwrap().unwrap().kind,
                "app_update_chunk"
            );
            assert_eq!(
                transfer.next().await.unwrap().unwrap().kind,
                "app_update_end"
            );
            assert!(transfer.next().await.is_none());
            std::fs::write(snapshot.join(&filename), b"corrupt").unwrap();
            let mut transfer = Publication::current(root, platform).await.unwrap().stream();
            assert!(transfer.next().await.unwrap().is_err());
            std::fs::write(snapshot.join(&filename), b"short").unwrap();
            assert!(Publication::current(root, platform).await.is_none());
            std::fs::remove_file(snapshot.join(&filename)).unwrap();
            std::os::unix::fs::symlink("offer.json", snapshot.join(&filename)).unwrap();
            assert!(Publication::current(root, platform).await.is_none());
        }
        let base = root.join("windows-x64");
        std::fs::remove_file(base.join(".release-test/KotoyoseChild-Setup-2.0.0.exe")).unwrap();
        std::fs::write(
            base.join(".release-test/KotoyoseChild-Setup-2.0.0.exe"),
            b"package",
        )
        .unwrap();
        std::fs::rename(base.join(".release-test"), root.join(".release-legacy")).unwrap();
        std::fs::remove_file(base.join("current")).unwrap();
        std::os::unix::fs::symlink(".release-legacy", root.join("current")).unwrap();
        assert!(Publication::current(root, "windows-x64").await.is_some());
        assert!(
            Publication::current(root, "../../windows-x64")
                .await
                .is_none()
        );
        std::os::unix::fs::symlink("../.release-legacy", base.join("current")).unwrap();
        assert!(Publication::current(root, "windows-x64").await.is_none());
    }
}
