mod support;

use async_trait::async_trait;
use axum::{Json, Router, http::StatusCode, routing::get};
use kotoyose_sources::{
    LocalReader, SourceClient,
    error::{SourceError, Token},
    model::*,
    tree::{FileTree, Skipped},
};
use serde_json::json;
use support::{FakeUpstream, tgz};

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CATALOG: &str = ".claude-plugin/marketplace.json";

#[derive(Default)]
struct Local(FileTree);

#[async_trait]
impl LocalReader for Local {
    async fn read(&self, path: &str) -> Result<(FileTree, Vec<Skipped>), SourceError> {
        let tree = path
            .strip_prefix("/catalog/")
            .map_or_else(|| self.0.clone(), |prefix| self.0.subtree(prefix));
        Ok((tree, vec![]))
    }
}

fn github() -> GithubSpec {
    GithubSpec {
        repo: "o/r".into(),
        path: Some("skill".into()),
        reference: Some(SHA.into()),
        token_secret: None,
    }
}

fn local(path: &str) -> LocalSpec {
    LocalSpec { path: path.into() }
}

fn marketplace() -> SourceSpec {
    SourceSpec::Marketplace(MarketplaceSpec {
        catalog: CatalogLocation::Local(local("/catalog")),
        plugin: "plugin".into(),
    })
}

fn put_catalog(local: &mut Local, path: &str) {
    local.0.insert(
        CATALOG.into(),
        serde_json::to_vec(&json!({
            "name": "catalog", "plugins": [{"name": "plugin", "source": path}]
        }))
        .unwrap(),
    );
}

fn record(origin: SourceSpec, provenance: Provenance) -> SourceRecord {
    SourceRecord {
        id: "test".into(),
        origin,
        provenance,
        items: vec![],
        drafts: vec![],
        last_check: None,
        declined: Default::default(),
    }
}

fn imported(resolved: Resolved) -> Provenance {
    Provenance::Imported {
        resolved,
        installed_at: chrono::Utc::now(),
    }
}

#[tokio::test]
async fn github_resolve_then_fetch_subfolder_skill() {
    let server = FakeUpstream::start(
        Router::new()
            .route("/github/repos/o/r/commits/{sha}", get(|| async { SHA }))
            .route(
                "/github/repos/o/r/tarball/{sha}",
                get(|| async {
                    tgz(&[
                        ("root/skill/SKILL.md", b"body"),
                        ("root/other/SKILL.md", b"other"),
                    ])
                }),
            ),
    )
    .await;
    let client = SourceClient::new(server.endpoints());
    let origin = SourceSpec::Github(github());
    let local = Local::default();
    let resolved = client.resolve(&origin, None, &local).await.unwrap();
    let bundle = client
        .fetch(&origin, &resolved, None, &local)
        .await
        .unwrap();
    assert_eq!(bundle.skills.len(), 1);
    assert_eq!(bundle.skills[0].name, "skill");
}

#[tokio::test]
async fn marketplace_resolve_then_fetch_plugin() {
    let client = SourceClient::new(kotoyose_sources::policy::Endpoints::public());
    let mut local = Local::default();
    put_catalog(&mut local, "./folder");
    local
        .0
        .insert("folder/skills/demo/SKILL.md".into(), b"body".to_vec());
    local.0.insert(
        "folder/.mcp.json".into(),
        br#"{"demo":{"command":"npx","args":["demo"]}}"#.to_vec(),
    );
    let origin = marketplace();
    let resolved = client.resolve(&origin, None, &local).await.unwrap();
    assert_eq!(
        resolved.concrete,
        SourceSpec::Local(self::local("/catalog/folder"))
    );
    let bundle = client
        .fetch(&origin, &resolved, None, &local)
        .await
        .unwrap();
    assert_eq!((bundle.skills.len(), bundle.mcp_drafts.len()), (1, 1));
}

#[tokio::test]
async fn fetch_rejects_mismatched_resolved() {
    let client = SourceClient::new(kotoyose_sources::policy::Endpoints::public());
    let reader = Local::default();
    let origin = SourceSpec::Local(local("/one"));
    let mut resolved = client.resolve(&origin, None, &reader).await.unwrap();
    resolved.concrete = SourceSpec::Local(local("/two"));
    assert!(matches!(
        client.fetch(&origin, &resolved, None, &reader).await,
        Err(SourceError::Mismatch)
    ));
}

#[tokio::test]
async fn local_fetch_detects_change_since_preview() {
    let client = SourceClient::new(kotoyose_sources::policy::Endpoints::public());
    let mut reader = Local::default();
    let origin = SourceSpec::Local(local("/one"));
    let resolved = client.resolve(&origin, None, &reader).await.unwrap();
    reader.0.insert("SKILL.md".into(), b"changed".to_vec());
    assert!(matches!(
        client.fetch(&origin, &resolved, None, &reader).await,
        Err(SourceError::Changed)
    ));
}

async fn npm_server() -> FakeUpstream {
    use axum::extract::Request;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha512};
    fn archive() -> Vec<u8> {
        tgz(&[
            ("package/folder/SKILL.md", b"body"),
            ("package/other/SKILL.md", b"other"),
        ])
    }
    FakeUpstream::start(Router::new()
        .route("/npm/demo", get(|req: Request| async move {
            let host = req.headers()["host"].to_str().unwrap();
            Json(json!({"dist-tags":{"latest":"2.0.0","beta":"3.0.0"}, "versions":{"2.0.0":{"dist":{
                "integrity": format!("sha512-{}", STANDARD.encode(Sha512::digest(archive()))),
                "tarball": format!("http://{host}/npm/archive")
            }}}}))
        }))
        .route("/npm/archive", get(|| async { archive() }))).await
}

fn npm(version: Option<&str>) -> SourceSpec {
    SourceSpec::Npm(NpmSpec {
        package: "demo".into(),
        version: version.map(str::to_owned),
        path: Some("folder".into()),
    })
}

#[tokio::test]
async fn npm_fetch_selects_path_inside_package() {
    let server = npm_server().await;
    let client = SourceClient::new(server.endpoints());
    let origin = npm(None);
    let reader = Local::default();
    let resolved = client.resolve(&origin, None, &reader).await.unwrap();
    let bundle = client
        .fetch(&origin, &resolved, None, &reader)
        .await
        .unwrap();
    assert_eq!(bundle.skills.len(), 1);
    assert_eq!(bundle.skills[0].name, "folder");
}

#[tokio::test]
async fn check_maps_errors_to_unknown() {
    let server = FakeUpstream::start(
        Router::new()
            .fallback(|| async { (StatusCode::FORBIDDEN, [("x-ratelimit-remaining", "0")]) }),
    )
    .await;
    let client = SourceClient::new(server.endpoints());
    let result = client
        .check(
            &record(SourceSpec::Github(github()), Provenance::Declared),
            None,
            &Local::default(),
        )
        .await;
    assert!(matches!(result, UpdateState::Unknown { reason } if reason.contains("rate limited")));
}

#[tokio::test]
async fn declared_npm_without_version_is_unpinned() {
    let server = npm_server().await;
    let client = SourceClient::new(server.endpoints());
    let result = client
        .check(
            &record(npm(None), Provenance::Declared),
            None,
            &Local::default(),
        )
        .await;
    assert_eq!(
        result,
        UpdateState::Unpinned {
            latest: "2.0.0".into()
        }
    );
}

#[tokio::test]
async fn declared_npm_exact_older_is_available() {
    let server = npm_server().await;
    let client = SourceClient::new(server.endpoints());
    let result = client
        .check(
            &record(npm(Some("1.0.0")), Provenance::Declared),
            None,
            &Local::default(),
        )
        .await;
    assert_eq!(
        result,
        UpdateState::Available {
            latest: "2.0.0".into()
        }
    );
}

#[tokio::test]
async fn marketplace_check_reports_catalog_move() {
    let client = SourceClient::new(kotoyose_sources::policy::Endpoints::public());
    let mut reader = Local::default();
    put_catalog(&mut reader, "./old");
    let origin = marketplace();
    let resolved = client.resolve(&origin, None, &reader).await.unwrap();
    put_catalog(&mut reader, "./new");
    let result = client
        .check(&record(origin, imported(resolved)), None, &reader)
        .await;
    assert_eq!(
        result,
        UpdateState::Available {
            latest: "catalog now points to local:/catalog/new".into()
        }
    );
}

#[tokio::test]
async fn github_unauthorized_errors_exclude_response_body() {
    const SECRET: &str = "test-secret-never-echo";
    let server = FakeUpstream::start(Router::new().fallback(
        |headers: axum::http::HeaderMap| async move {
            assert_eq!(headers["authorization"], format!("Bearer {SECRET}"));
            (StatusCode::UNAUTHORIZED, SECRET)
        },
    ))
    .await;
    let token = Token::new(SECRET.into());
    let client = SourceClient::new(server.endpoints());
    let origin = SourceSpec::Github(github());
    let resolved = Resolved {
        concrete: origin.clone(),
        pin: Pin::Github {
            sha: SHA.into(),
            tracking: GithubTracking::Commit,
        },
        catalog_pin: None,
    };
    let reader = Local::default();
    let resolve = client
        .resolve(&origin, Some(&token), &reader)
        .await
        .unwrap_err()
        .to_string();
    let fetch = client
        .fetch(&origin, &resolved, Some(&token), &reader)
        .await
        .unwrap_err()
        .to_string();
    let UpdateState::Unknown { reason } = client
        .check(&record(origin, imported(resolved)), Some(&token), &reader)
        .await
    else {
        panic!("expected Unknown");
    };
    for error in [resolve, fetch, reason] {
        assert!(error.contains("unauthorized"));
        assert!(!error.contains(SECRET));
    }
}

#[tokio::test]
async fn github_marketplace_uses_pinned_catalog_and_checks_relative_folder() {
    use axum::extract::RawQuery;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    const HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let advanced = Arc::new(AtomicBool::new(false));
    let upstream_state = advanced.clone();
    let server = FakeUpstream::start(
        Router::new()
            .route(
                "/github/repos/o/r",
                get(|| async { Json(json!({"default_branch": "main"})) }),
            )
            .route(
                "/github/repos/o/r/git/ref/heads/main",
                get(move || {
                    let state = upstream_state.clone();
                    async move {
                        let sha = if state.load(Ordering::Relaxed) {
                            HEAD
                        } else {
                            SHA
                        };
                        Json(json!({"object": {"sha": sha}}))
                    }
                }),
            )
            .route(
                "/github/repos/o/r/contents/skill/.claude-plugin/marketplace.json",
                get(|RawQuery(query): RawQuery| async move {
                    assert!(matches!(
                        query.as_deref().and_then(|q| q.strip_prefix("ref=")),
                        Some(SHA | HEAD)
                    ));
                    Json(
                        json!({"name":"catalog","plugins":[{"name":"plugin","source":"./folder"}]}),
                    )
                }),
            )
            .route(
                &format!("/github/repos/o/r/commits/{SHA}"),
                get(|| async { SHA }),
            )
            .route(
                &format!("/github/repos/o/r/tarball/{SHA}"),
                get(|| async { tgz(&[("root/skill/folder/skills/demo/SKILL.md", b"body")]) }),
            )
            .route(
                &format!("/github/repos/o/r/compare/{SHA}...{HEAD}"),
                get(|| async {
                    Json(json!({"ahead_by": 1, "files":[{"filename":"outside/SKILL.md"}]}))
                }),
            ),
    )
    .await;
    let client = SourceClient::new(server.endpoints());
    let origin = SourceSpec::Marketplace(MarketplaceSpec {
        catalog: CatalogLocation::Github(GithubSpec {
            reference: None,
            ..github()
        }),
        plugin: "plugin".into(),
    });
    let reader = Local::default();
    let resolved = client.resolve(&origin, None, &reader).await.unwrap();
    advanced.store(true, Ordering::Relaxed);
    let bundle = client
        .fetch(&origin, &resolved, None, &reader)
        .await
        .unwrap();
    assert_eq!(bundle.skills[0].name, "demo");
    assert_eq!(
        client
            .check(&record(origin, imported(resolved)), None, &reader)
            .await,
        UpdateState::UpToDate
    );
}

#[tokio::test]
async fn token_never_appears_in_errors() {
    const SECRET: &str = "test-secret-from-reader";
    struct FailingReader;
    #[async_trait]
    impl LocalReader for FailingReader {
        async fn read(&self, _: &str) -> Result<(FileTree, Vec<Skipped>), SourceError> {
            Err(SourceError::Invalid(format!("reader error: {SECRET}")))
        }
    }

    let token = Token::new(SECRET.into());
    let client = SourceClient::new(kotoyose_sources::policy::Endpoints::public());
    let origin = SourceSpec::Local(local("/source"));
    let resolved = client
        .resolve(&origin, None, &Local::default())
        .await
        .unwrap();
    let resolve = client
        .resolve(&origin, Some(&token), &FailingReader)
        .await
        .unwrap_err()
        .to_string();
    let fetch = client
        .fetch(&origin, &resolved, Some(&token), &FailingReader)
        .await
        .unwrap_err()
        .to_string();
    let UpdateState::Unknown { reason } = client
        .check(
            &record(origin, imported(resolved)),
            Some(&token),
            &FailingReader,
        )
        .await
    else {
        panic!("expected Unknown");
    };
    for error in [resolve, fetch, reason] {
        assert_eq!(error, "reader error: [redacted]");
    }
}

#[tokio::test]
async fn github_fetch_reports_repository_made_private_after_preview() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let private = Arc::new(AtomicBool::new(false));
    let visibility = private.clone();
    let server = FakeUpstream::start(
        Router::new()
            .route(
                "/github/repos/o/r",
                get(move || {
                    let visibility = visibility.clone();
                    async move {
                        if visibility.load(Ordering::Relaxed) {
                            Err(StatusCode::NOT_FOUND)
                        } else {
                            Ok(Json(json!({"default_branch": "main"})))
                        }
                    }
                }),
            )
            .route(
                "/github/repos/o/r/git/ref/heads/main",
                get(|| async { Json(json!({"object": {"sha": SHA}})) }),
            ),
    )
    .await;
    let client = SourceClient::new(server.endpoints());
    let origin = SourceSpec::Github(GithubSpec {
        reference: None,
        ..github()
    });
    let reader = Local::default();
    let resolved = client.resolve(&origin, None, &reader).await.unwrap();
    private.store(true, Ordering::Relaxed);
    let err = client
        .fetch(&origin, &resolved, None, &reader)
        .await
        .unwrap_err();
    assert!(matches!(err, SourceError::NotFound(text)
        if text == "repository not found or private: set a token secret"));
}

#[tokio::test]
async fn marketplace_fetch_rejects_changed_catalog_entry() {
    let server = FakeUpstream::start(Router::new().route(
        "/github/repos/o/r/contents/skill/.claude-plugin/marketplace.json",
        get(
            |axum::extract::RawQuery(query): axum::extract::RawQuery| async move {
                assert_eq!(query.unwrap(), format!("ref={SHA}"));
                Json(json!({"name":"catalog","plugins":[{"name":"plugin","source":"./new"}]}))
            },
        ),
    ))
    .await;
    let client = SourceClient::new(server.endpoints());
    let origin = SourceSpec::Marketplace(MarketplaceSpec {
        catalog: CatalogLocation::Github(github()),
        plugin: "plugin".into(),
    });
    let resolved = Resolved {
        concrete: SourceSpec::Github(GithubSpec {
            path: Some("skill/old".into()),
            ..github()
        }),
        pin: Pin::Github {
            sha: SHA.into(),
            tracking: GithubTracking::Commit,
        },
        catalog_pin: Some(Pin::Github {
            sha: SHA.into(),
            tracking: GithubTracking::Commit,
        }),
    };
    assert!(matches!(
        client
            .fetch(&origin, &resolved, None, &Local::default())
            .await,
        Err(SourceError::Mismatch)
    ));
}

#[tokio::test]
async fn npm_fetch_rejects_integrity_different_from_preview() {
    let server = npm_server().await;
    let client = SourceClient::new(server.endpoints());
    let origin = npm(None);
    let reader = Local::default();
    let mut resolved = client.resolve(&origin, None, &reader).await.unwrap();
    let Pin::Npm { integrity, .. } = &mut resolved.pin else {
        panic!("expected npm pin");
    };
    use base64::{Engine, engine::general_purpose::STANDARD};
    *integrity = format!("sha512-{}", STANDARD.encode([0; 64]));
    assert!(matches!(
        client.fetch(&origin, &resolved, None, &reader).await,
        Err(SourceError::Integrity)
    ));
}

#[tokio::test]
async fn imported_npm_checks_latest_or_tracked_dist_tag() {
    let server = npm_server().await;
    let client = SourceClient::new(server.endpoints());
    let reader = Local::default();
    for (selector, version, tracking, latest) in [
        ("1.0.0", "1.0.0", NpmTracking::Exact, "2.0.0"),
        (
            "beta",
            "2.0.0",
            NpmTracking::DistTag {
                name: "beta".into(),
            },
            "3.0.0",
        ),
    ] {
        let origin = npm(Some(selector));
        let resolved = Resolved {
            concrete: origin.clone(),
            pin: Pin::Npm {
                version: version.into(),
                integrity: String::new(),
                tracking,
            },
            catalog_pin: None,
        };
        assert_eq!(
            client
                .check(&record(origin, imported(resolved)), None, &reader)
                .await,
            UpdateState::Available {
                latest: latest.into()
            }
        );
    }
}

#[tokio::test]
async fn imported_local_checks_current_digest() {
    let client = SourceClient::new(kotoyose_sources::policy::Endpoints::public());
    let mut reader = Local::default();
    let origin = SourceSpec::Local(local("/source"));
    let resolved = client.resolve(&origin, None, &reader).await.unwrap();
    let record = record(origin.clone(), imported(resolved));
    assert_eq!(
        client.check(&record, None, &reader).await,
        UpdateState::UpToDate
    );
    reader.0.insert("SKILL.md".into(), b"changed".to_vec());
    let current = client.resolve(&origin, None, &reader).await.unwrap();
    assert_eq!(
        client.check(&record, None, &reader).await,
        UpdateState::Available {
            latest: current.pin.display()
        }
    );
}
