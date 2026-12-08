//! GitHub リリースの取得と配布アーカイブの検証。

use std::{
    fs::{self, File},
    io,
    path::Path,
};

use flate2::read::GzDecoder;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use url::Url;

use crate::{error::SourceError, http::SourceHttp, model::validate_repo};

/// 公開リリースのバージョンと配布情報。
#[derive(Debug)]
pub struct Release {
    pub version: Version,
    pub html_url: String,
    pub published_at: Option<String>,
    pub assets: Vec<ReleaseAsset>,
}

/// リリースの配布ファイル。サイズは API が返した値。
#[derive(Debug, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Deserialize)]
struct ReleaseResponse {
    tag_name: String,
    html_url: String,
    published_at: Option<String>,
    assets: Vec<ReleaseAsset>,
}

/// `owner/name` の最新リリースを匿名で取得し、`v<semver>` タグを解釈する。
pub async fn latest_release(http: &SourceHttp, repository: &str) -> Result<Release, SourceError> {
    validate_repo(repository)?;

    let url = http
        .endpoints()
        .github_api
        .join(&format!("repos/{repository}/releases/latest"))
        .map_err(|_| invalid_repository())?;
    let bytes = http
        .get(
            url,
            "application/vnd.github+json",
            None,
            http.limits().json_bytes,
            "release metadata",
        )
        .await?;
    let response: ReleaseResponse = serde_json::from_slice(&bytes)
        .map_err(|_| SourceError::Invalid("invalid release metadata".into()))?;
    let version = response
        .tag_name
        .strip_prefix('v')
        .and_then(|tag| Version::parse(tag).ok())
        .ok_or_else(|| SourceError::Invalid("invalid release version tag".into()))?;
    Ok(Release {
        version,
        html_url: response.html_url,
        published_at: response.published_at,
        assets: response.assets,
    })
}

/// アーカイブを新規ファイルへ配信し、書き込み済みバイト数と HTTP 本文長を通知する。
/// 上限、取得、書き込み、SHA-256 検証の失敗時は作成したファイルを削除する。
pub async fn download_verified(
    http: &SourceHttp,
    archive: &ReleaseAsset,
    checksum: &ReleaseAsset,
    destination: &Path,
    max_bytes: u64,
    progress: impl Fn(u64, Option<u64>) + Send,
) -> Result<(), SourceError> {
    let checksum_size = checksum.size;
    let checksum = http
        .get(
            asset_url(checksum)?,
            "application/octet-stream",
            None,
            http.limits().catalog_bytes,
            "release checksum",
        )
        .await?;
    if checksum_size != 0 && checksum.len() as u64 != checksum_size {
        return Err(SourceError::Integrity);
    }
    let expected = checksum
        .split(|byte| byte.is_ascii_whitespace())
        .find(|token| !token.is_empty())
        .filter(|token| {
            token.len() == 64
                && token
                    .iter()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
        .ok_or(SourceError::Integrity)?;

    let mut response = http.get_stream(asset_url(archive)?).await?;
    let total = response.content_length();
    let too_large = || SourceError::TooLarge("release archive".into());
    if total.is_some_and(|length| length > max_bytes) {
        return Err(too_large());
    }

    let (output, file) = Destination::create(destination)?;
    let mut file = tokio::fs::File::from_std(file);
    let transfer = async {
        let mut hash = Sha256::new();
        let mut bytes = 0;
        while let Some(chunk) = http.stream_chunk(&mut response).await? {
            let length = chunk.len() as u64;
            if length > max_bytes - bytes {
                return Err(too_large());
            }
            file.write_all(&chunk).await.map_err(destination_error)?;
            hash.update(&chunk);
            bytes += length;
            progress(bytes, total);
        }
        if hex::encode(hash.finalize()).as_bytes() != expected {
            return Err(SourceError::Integrity);
        }
        Ok(())
    }
    .await;
    // 保留中の書き込みを待ち、Windows でも削除前にハンドルを閉じる。
    let flush = file.flush().await.map_err(destination_error);
    drop(file);
    transfer?;
    flush?;
    output.keep();
    Ok(())
}

/// 指定した相対パスに完全一致する通常ファイルを、新規ファイルに展開して同期する。
/// パスの正規化は行わず、先頭の `./` も許可しない。
/// Unix では実行用に 0755 を設定する。失敗時は作成したファイルを削除する。
pub fn extract_file(
    tar_gz: &Path,
    inner: &str,
    destination: &Path,
    max_bytes: u64,
) -> Result<(), SourceError> {
    if inner
        .split('/')
        .any(|segment| matches!(segment, "" | "." | ".."))
        || inner.contains(['\\', '\0', ':'])
    {
        return Err(SourceError::Unsafe(
            "invalid release archive member path".into(),
        ));
    }

    let file = File::open(tar_gz).map_err(invalid_archive)?;
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    for entry in archive.entries().map_err(invalid_archive)? {
        let mut entry = entry.map_err(invalid_archive)?;
        if entry.path_bytes().as_ref() != inner.as_bytes() {
            continue;
        }
        if entry.header().entry_type() != tar::EntryType::Regular {
            return Err(SourceError::Unsafe(
                "release archive member is not a regular file".into(),
            ));
        }
        let size = entry.size();
        if size > max_bytes {
            return Err(SourceError::TooLarge("release archive member".into()));
        }
        let (output, mut file) = Destination::create(destination)?;
        if io::copy(&mut entry, &mut file).map_err(invalid_archive)? != size {
            return Err(SourceError::Invalid(
                "truncated release archive member".into(),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o755))
                .map_err(destination_error)?;
        }
        file.sync_all().map_err(destination_error)?;
        drop(file);
        output.keep();
        return Ok(());
    }
    Err(SourceError::NotFound(
        "release archive member not found".into(),
    ))
}

fn invalid_repository() -> SourceError {
    SourceError::Invalid("invalid release repository".into())
}

fn asset_url(asset: &ReleaseAsset) -> Result<Url, SourceError> {
    Url::parse(&asset.url).map_err(|_| SourceError::Invalid("invalid release asset URL".into()))
}

fn invalid_archive(_: io::Error) -> SourceError {
    SourceError::Invalid("cannot read release archive".into())
}

fn destination_error(_: io::Error) -> SourceError {
    SourceError::Invalid("cannot write release destination".into())
}

// 作成したファイルだけを所有し、失敗やキャンセル時に回収する。
struct Destination<'a>(Option<&'a Path>);

impl<'a> Destination<'a> {
    fn create(path: &'a Path) -> Result<(Self, File), SourceError> {
        let file = File::create_new(path).map_err(destination_error)?;
        Ok((Self(Some(path)), file))
    }

    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Destination<'_> {
    fn drop(&mut self) {
        if let Some(path) = self.0 {
            let _ = fs::remove_file(path);
        }
    }
}
