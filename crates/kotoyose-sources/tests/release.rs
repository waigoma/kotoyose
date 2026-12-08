mod support;

use axum::{
    Json, Router,
    body::{Body, Bytes},
    response::Redirect,
    routing::{MethodRouter, get},
};
use kotoyose_sources::{
    error::SourceError,
    http::SourceHttp,
    policy::{Endpoints, Limits},
    release::{ReleaseAsset, download_verified, extract_file, latest_release},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use support::{FakeUpstream, tgz};
use tempfile::tempdir;

const REPOSITORY: &str = "waigoma/kotoyose";
const ARCHIVE: &str = "kotoyose-2.4.0-linux-x64.tar.gz";
const INNER: &str = "kotoyose-2.4.0/bin/kotoyose-server";
const BINARY: &[u8] = b"server binary";

async fn metadata(tag: &'static str) -> Result<kotoyose_sources::release::Release, SourceError> {
    let upstream = FakeUpstream::start(Router::new().route(
        "/github/repos/waigoma/kotoyose/releases/latest",
        get(move || async move {
            Json(json!({
                "tag_name": tag,
                "html_url": "https://github.com/waigoma/kotoyose/releases/tag/v2.4.0",
                "published_at": "2026-12-08T00:00:00Z",
                "assets": [{
                    "name": ARCHIVE,
                    "browser_download_url": "https://github.com/waigoma/kotoyose/releases/download/v2.4.0/kotoyose-2.4.0-linux-x64.tar.gz",
                    "size": 42,
                }]
            }))
        }),
    ))
    .await;
    latest_release(
        &SourceHttp::new(upstream.endpoints(), Limits::DEFAULT),
        REPOSITORY,
    )
    .await
}

#[tokio::test]
async fn latest_release_reads_tag_and_assets() {
    let release = metadata("v2.4.0").await.unwrap();
    assert_eq!(release.version, semver::Version::new(2, 4, 0));
    assert!(release.html_url.ends_with("/tag/v2.4.0"));
    assert_eq!(
        release.published_at.as_deref(),
        Some("2026-12-08T00:00:00Z")
    );
    assert_eq!(release.assets.len(), 1);
    assert_eq!(release.assets[0].name, ARCHIVE);
    assert!(release.assets[0].url.ends_with(ARCHIVE));
    assert_eq!(release.assets[0].size, 42);
}

#[tokio::test]
async fn latest_release_rejects_non_semver_tag() {
    assert!(matches!(
        metadata("vnext").await,
        Err(SourceError::Invalid(_))
    ));
    assert!(matches!(
        metadata("2.4.0").await,
        Err(SourceError::Invalid(_))
    ));
}

async fn download(
    archive: Vec<u8>,
    checksum: String,
    destination: &std::path::Path,
    cap: u64,
    progress: impl Fn(u64, Option<u64>) + Send,
) -> Result<(), SourceError> {
    let size = archive.len() as u64;
    download_from(
        get(move || async move { archive }),
        size,
        checksum,
        destination,
        cap,
        progress,
    )
    .await
}

async fn download_from(
    archive_route: MethodRouter,
    size: u64,
    checksum: String,
    destination: &std::path::Path,
    cap: u64,
    progress: impl Fn(u64, Option<u64>) + Send,
) -> Result<(), SourceError> {
    let upstream = FakeUpstream::start(
        Router::new()
            .route(
                "/releases/start",
                get(|| async { Redirect::temporary("/releases/archive") }),
            )
            .route("/releases/archive", archive_route)
            .route("/releases/checksum", get(move || async move { checksum })),
    )
    .await;
    download_verified(
        &SourceHttp::new(upstream.endpoints(), Limits::DEFAULT),
        &ReleaseAsset {
            name: ARCHIVE.into(),
            url: upstream.base.join("releases/start").unwrap().into(),
            size,
        },
        &ReleaseAsset {
            name: format!("{ARCHIVE}.sha256"),
            url: upstream.base.join("releases/checksum").unwrap().into(),
            size: 0,
        },
        destination,
        cap,
        progress,
    )
    .await
}

#[tokio::test]
async fn download_verified_accepts_matching_checksum() {
    let dir = tempdir().unwrap();
    let dest = dir.path().join(ARCHIVE);
    let archive = tgz(&[(INNER, BINARY)]);
    let checksum = format!("{:x}  {ARCHIVE}\n", Sha256::digest(&archive));
    download(
        archive.clone(),
        checksum,
        &dest,
        archive.len() as u64,
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(dest).unwrap(), archive);
}

#[tokio::test]
async fn download_verified_reports_progress() {
    let dir = tempdir().unwrap();
    let archive = tgz(&[(INNER, BINARY)]);
    let size = archive.len() as u64;
    let checksum = format!("{:x}", Sha256::digest(&archive));
    let calls = std::sync::Mutex::new(Vec::new());
    download(
        archive,
        checksum,
        &dir.path().join(ARCHIVE),
        size,
        |bytes, total| {
            calls.lock().unwrap().push((bytes, total));
        },
    )
    .await
    .unwrap();
    let calls = calls.into_inner().unwrap();
    assert_eq!(calls.last(), Some(&(size, Some(size))));
    assert!(calls.windows(2).all(|pair| pair[0].0 < pair[1].0));
}

#[tokio::test]
async fn download_verified_rejects_mismatch_and_removes_file() {
    let dir = tempdir().unwrap();
    let dest = dir.path().join(ARCHIVE);
    let archive = tgz(&[(INNER, BINARY)]);
    for checksum in ["0".repeat(64), format!("{:X}", Sha256::digest(&archive))] {
        assert!(matches!(
            download(
                archive.clone(),
                checksum,
                &dest,
                archive.len() as u64,
                |_, _| {}
            )
            .await,
            Err(SourceError::Integrity)
        ));
        assert!(!dest.exists());
    }
}

#[tokio::test]
async fn download_verified_rejects_oversize() {
    let dir = tempdir().unwrap();
    let dest = dir.path().join(ARCHIVE);
    let archive = tgz(&[(INNER, BINARY)]);
    let checksum = format!("{:x}", Sha256::digest(&archive));
    assert!(matches!(
        download(archive, checksum, &dest, 1, |_, _| {}).await,
        Err(SourceError::TooLarge(_))
    ));
    assert!(!dest.exists());
}

#[tokio::test]
async fn download_verified_rejects_chunked_oversize_and_removes_file() {
    let dir = tempdir().unwrap();
    let dest = dir.path().join(ARCHIVE);
    let archive = get(|| async {
        let chunks = [b"abc", b"def"]
            .map(|chunk| Ok::<_, std::convert::Infallible>(Bytes::from_static(chunk)));
        Body::from_stream(futures_util::stream::iter(chunks))
    });
    let progress = std::sync::Mutex::new(Vec::new());
    let result = download_from(
        archive,
        6,
        format!("{:x}", Sha256::digest(b"abcdef")),
        &dest,
        5,
        |bytes, total| progress.lock().unwrap().push((bytes, total)),
    )
    .await;
    assert!(matches!(result, Err(SourceError::TooLarge(_))));
    assert_eq!(progress.into_inner().unwrap(), [(3, None)]);
    assert!(!dest.exists());
}

#[tokio::test]
async fn download_verified_rejects_redirect_to_disallowed_host() {
    let dir = tempdir().unwrap();
    let dest = dir.path().join(ARCHIVE);
    let result = download_from(
        get(|| async { Redirect::temporary("http://evil.test/x") }),
        0,
        "0".repeat(64),
        &dest,
        32,
        |_, _| {},
    )
    .await;
    assert!(
        matches!(result, Err(SourceError::Unsafe(message)) if message == "host is not allowed: evil.test")
    );
    assert!(!dest.exists());
}

#[test]
fn extract_file_returns_only_the_named_regular_file() {
    let dir = tempdir().unwrap();
    let archive = dir.path().join(ARCHIVE);
    let dest = dir.path().join("server");
    std::fs::write(
        &archive,
        tgz(&[("elsewhere/kotoyose-server", b"other"), (INNER, BINARY)]),
    )
    .unwrap();
    assert!(matches!(
        extract_file(&archive, INNER, &dest, 1),
        Err(SourceError::TooLarge(_))
    ));
    assert!(!dest.exists());
    extract_file(&archive, INNER, &dest, BINARY.len() as u64).unwrap();
    assert_eq!(std::fs::read(dest).unwrap(), BINARY);
}

#[test]
fn extract_file_rejects_symlink_and_missing() {
    let dir = tempdir().unwrap();
    let archive = dir.path().join(ARCHIVE);
    let dest = dir.path().join("server");
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        std::fs::File::create(&archive).unwrap(),
        flate2::Compression::default(),
    ));
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    tar.append_link(&mut header, INNER, "other").unwrap();
    tar.into_inner().unwrap().finish().unwrap();
    assert!(matches!(
        extract_file(&archive, INNER, &dest, 32),
        Err(SourceError::Unsafe(_))
    ));
    assert!(matches!(
        extract_file(&archive, "missing", &dest, 32),
        Err(SourceError::NotFound(_))
    ));
    assert!(!dest.exists());
}

#[test]
fn release_endpoints_refuse_other_hosts() {
    use kotoyose_sources::policy::{AddressRule, AuthScope};
    let endpoints = Endpoints::releases();
    for host in [
        "api.github.com",
        "github.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
    ] {
        let url = format!("https://{host}/").parse().unwrap();
        let rule = endpoints.rule_for(&url).unwrap();
        assert_eq!(rule.auth, AuthScope::Anonymous);
        assert_eq!(rule.addresses, AddressRule::PublicOnly);
    }
    for url in [
        "https://example.test/",
        "http://github.com/",
        "https://github.com:444/",
    ] {
        assert!(endpoints.rule_for(&url.parse().unwrap()).is_none());
    }
}
