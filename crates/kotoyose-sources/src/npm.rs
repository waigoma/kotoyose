//! npm レジストリからの取得。

use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha512};
use url::Url;

use crate::{
    error::SourceError,
    http::SourceHttp,
    model::{NpmSpec, NpmTracking},
};

const PACKUMENT_ACCEPT: &str = "application/vnd.npm.install-v1+json";

/// レジストリのメタデータから解決したリリース。
#[derive(Debug)]
pub struct NpmRelease {
    /// 固定されたリリースのバージョン。
    pub version: String,
    /// ダウンロード時に宛先ルールを検証する絶対 URL。
    pub tarball: Url,
    /// tarball の SHA-512 SRI 値。
    pub integrity: String,
}

/// バージョン指定または dist-tag をリリースに解決し、更新時の追跡方法を返す。
pub async fn resolve(
    http: &SourceHttp,
    spec: &NpmSpec,
) -> Result<(NpmRelease, NpmTracking), SourceError> {
    let metadata = packument(http, &spec.package).await?;
    let selector = spec.version.as_deref().unwrap_or("latest");
    let (version, tracking) = if Version::parse(selector).is_ok() {
        (selector.to_owned(), NpmTracking::Exact)
    } else {
        (
            tag_version(&metadata, selector)?,
            NpmTracking::DistTag {
                name: selector.into(),
            },
        )
    };

    let dist = metadata["versions"]
        .get(&version)
        .ok_or_else(|| SourceError::NotFound("npm release not found".into()))?
        .get("dist")
        .and_then(Value::as_object)
        .ok_or_else(invalid_metadata)?;
    let integrity = dist
        .get("integrity")
        .and_then(Value::as_str)
        .ok_or(SourceError::Integrity)?;
    integrity_digest(integrity)?;
    let tarball = dist
        .get("tarball")
        .and_then(Value::as_str)
        .and_then(|url| Url::parse(url).ok())
        .ok_or_else(|| SourceError::Invalid("invalid npm tarball URL".into()))?;
    Ok((
        NpmRelease {
            version,
            tarball,
            integrity: integrity.into(),
        },
        tracking,
    ))
}

/// 指定された dist-tag が指すバージョンを返す。
pub async fn latest_version(
    http: &SourceHttp,
    package: &str,
    tag: &str,
) -> Result<String, SourceError> {
    tag_version(&packument(http, package).await?, tag)
}

/// 宛先とサイズ上限を検証して tarball を取得し、SHA-512 が一致する場合だけ返す。
pub async fn download(http: &SourceHttp, release: &NpmRelease) -> Result<Bytes, SourceError> {
    let expected = integrity_digest(&release.integrity)?;
    let bytes = http
        .get(
            release.tarball.clone(),
            "application/octet-stream",
            None,
            http.limits().download_bytes,
            "archive",
        )
        .await?;
    if Sha512::digest(&bytes)[..] != expected {
        return Err(SourceError::Integrity);
    }
    Ok(bytes)
}

async fn packument(http: &SourceHttp, package: &str) -> Result<Value, SourceError> {
    let mut url = http.endpoints().npm_registry.clone();
    if matches!(package, "" | "." | "..") {
        return Err(SourceError::Invalid("invalid npm package name".into()));
    }
    url.path_segments_mut()
        .map_err(|_| SourceError::Invalid("invalid npm registry URL".into()))?
        .pop_if_empty()
        .push(package);
    if package.starts_with('@') && package.contains('/') {
        // npm レジストリ向けにスコープ区切りを小文字の %2f で送る。
        let path = url.path().to_owned();
        let (prefix, name) = path.rsplit_once('/').expect("package is a path segment");
        url.set_path(&format!("{prefix}/{}", name.replace("%2F", "%2f")));
    }

    let bytes = http
        .get(
            url,
            PACKUMENT_ACCEPT,
            None,
            http.limits().json_bytes,
            "npm metadata",
        )
        .await?;
    serde_json::from_slice(&bytes).map_err(|_| invalid_metadata())
}

fn invalid_metadata() -> SourceError {
    SourceError::Invalid("invalid npm registry metadata".into())
}

fn tag_version(metadata: &Value, tag: &str) -> Result<String, SourceError> {
    let version = metadata["dist-tags"][tag]
        .as_str()
        .ok_or_else(|| SourceError::NotFound("npm dist-tag not found".into()))?;
    Version::parse(version).map_err(|_| SourceError::Invalid("invalid npm version".into()))?;
    Ok(version.into())
}

fn integrity_digest(integrity: &str) -> Result<[u8; 64], SourceError> {
    integrity
        .strip_prefix("sha512-")
        .and_then(|base64| STANDARD.decode(base64).ok())
        .and_then(|digest| digest.try_into().ok())
        .ok_or(SourceError::Integrity)
}
