#[allow(dead_code)]
mod support;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
    response::Response,
};
use kotoyose_sources::{
    error::{SourceError, Token},
    github::*,
    http::SourceHttp,
    model::*,
    policy::Limits,
};
use support::FakeUpstream;

const SHA: &str = "abcdef0123456789abcdef0123456789abcdef01";
const OLD: &str = "0000000000000000000000000000000000000000";
const HEAD: &str = r#"{"object":{"sha":"abcdef0123456789abcdef0123456789abcdef01"}}"#;
const REPO: &str = r#"{"default_branch":"main"}"#;

fn spec(reference: Option<&str>) -> GithubSpec {
    GithubSpec {
        repo: "o/r".into(),
        reference: reference.map(str::to_owned),
        path: None,
        token_secret: None,
    }
}

async fn upstream(routes: &[(&str, &'static str)]) -> (FakeUpstream, SourceHttp) {
    let routes: Vec<_> = routes
        .iter()
        .map(|(path, body)| (format!("/github/repos/o/r{path}"), *body))
        .collect();
    let server = FakeUpstream::start(Router::new().fallback(
        move |request: Request<Body>| async move {
            let path = request.uri().path_and_query().unwrap().as_str();
            if request.uri().path().contains("/commits/") {
                assert_eq!(request.headers()["accept"], "application/vnd.github.sha");
            }
            match routes.iter().find(|(route, _)| route == path) {
                Some((_, body)) => Response::new(Body::from(*body)),
                None => Response::builder().status(404).body(Body::empty()).unwrap(),
            }
        },
    ))
    .await;
    let http = SourceHttp::new(server.endpoints(), Limits::DEFAULT);
    (server, http)
}

#[tokio::test]
async fn resolve_default_branch() {
    let (_server, http) = upstream(&[("", REPO), ("/git/ref/heads/main", HEAD)]).await;
    assert_eq!(
        resolve(&http, &spec(None), None).await.unwrap(),
        Pin::Github {
            sha: SHA.into(),
            tracking: GithubTracking::Branch {
                name: "main".into()
            }
        }
    );
}

#[tokio::test]
async fn resolve_tag_pins_commit_sha() {
    let (_server, http) = upstream(&[
        ("/git/ref/tags/release/1.x", "{}"),
        ("/commits/release%2F1.x", OLD),
        ("/git/ref/heads/release/1.x", HEAD),
        ("/commits/refs%2Ftags%2Frelease%2F1.x", SHA),
    ])
    .await;
    assert_eq!(
        resolve(&http, &spec(Some("release/1.x")), None)
            .await
            .unwrap(),
        Pin::Github {
            sha: SHA.into(),
            tracking: GithubTracking::Tag {
                name: "release/1.x".into()
            }
        }
    );
}

#[tokio::test]
async fn resolve_branch_with_slash() {
    let (_server, http) = upstream(&[("/git/ref/heads/feat/a%23b%25", HEAD)]).await;
    assert_eq!(
        resolve(&http, &spec(Some("feat/a#b%")), None)
            .await
            .unwrap(),
        Pin::Github {
            sha: SHA.into(),
            tracking: GithubTracking::Branch {
                name: "feat/a#b%".into()
            }
        }
    );
}

#[tokio::test]
async fn resolve_full_sha_is_commit() {
    let (_server, http) = upstream(&[(&format!("/commits/{SHA}"), SHA)]).await;
    assert_eq!(
        resolve(&http, &spec(Some(SHA)), None).await.unwrap(),
        Pin::Github {
            sha: SHA.into(),
            tracking: GithubTracking::Commit
        }
    );
}

#[tokio::test]
async fn private_repo_without_token_is_not_found_with_hint() {
    let (_server, http) = upstream(&[]).await;
    for reference in [None, Some("main"), Some(SHA)] {
        assert!(
            matches!(resolve(&http, &spec(reference), None).await, Err(SourceError::NotFound(message)) if message == "repository not found or private: set a token secret")
        );
    }
}

#[tokio::test]
async fn missing_reference_on_visible_repo() {
    let (_server, http) = upstream(&[("", "{}")]).await;
    assert!(
        matches!(resolve(&http, &spec(Some("missing")), None).await, Err(SourceError::NotFound(message)) if message == "reference missing")
    );
}

#[tokio::test]
async fn token_sent_only_to_api_rule() {
    let server = FakeUpstream::start(Router::new().fallback(|request: Request<Body>| async move {
        if request.uri().path().starts_with("/github/") {
            assert_eq!(
                request.uri().path(),
                format!("/github/repos/o/r/tarball/{SHA}")
            );
            assert_eq!(request.headers()["authorization"], "Bearer t0ken");
            return Response::builder()
                .status(302)
                .header("location", "/codeload/archive?token=temporary")
                .body(Body::empty())
                .unwrap();
        }
        assert_eq!(request.uri().path(), "/codeload/archive");
        assert!(!request.headers().contains_key("authorization"));
        Response::new(Body::from("archive"))
    }))
    .await;
    let token = Token::new("t0ken".into());
    let http = SourceHttp::new(server.endpoints(), Limits::DEFAULT);
    assert_eq!(
        tarball(&http, "o/r", SHA, Some(&token)).await.unwrap(),
        "archive"
    );
    let limited = SourceHttp::new(
        server.endpoints(),
        Limits {
            download_bytes: 6,
            ..Limits::DEFAULT
        },
    );
    assert!(matches!(
        tarball(&limited, "o/r", SHA, Some(&token)).await,
        Err(SourceError::TooLarge(_))
    ));
}

#[tokio::test]
async fn rate_limited_403_maps_to_rate_limited() {
    let server = FakeUpstream::start(
        Router::new()
            .fallback(|| async { (StatusCode::FORBIDDEN, [("x-ratelimit-remaining", "0")]) }),
    )
    .await;
    let http = SourceHttp::new(server.endpoints(), Limits::DEFAULT);
    assert!(matches!(
        resolve(&http, &spec(Some("main")), None).await,
        Err(SourceError::RateLimited { .. })
    ));
}

async fn compare(path: Option<&str>, body: &'static str, tracking: GithubTracking) -> UpdateState {
    let (_server, http) = upstream(&[
        ("", REPO),
        ("/git/ref/heads/main", HEAD),
        (&format!("/compare/{OLD}...{SHA}"), body),
    ])
    .await;
    let mut source = spec(None);
    source.path = path.map(str::to_owned);
    check(
        &http,
        &source,
        &Pin::Github {
            sha: OLD.into(),
            tracking,
        },
        None,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn compare_change_inside_path_is_available() {
    assert_eq!(
        compare(
            Some("skills/a/"),
            r#"{"ahead_by":1,"files":[{"filename":"skills/a/SKILL.md"}]}"#,
            GithubTracking::Branch {
                name: "main".into()
            }
        )
        .await,
        UpdateState::Available {
            latest: "abcdef0".into()
        }
    );
}

#[tokio::test]
async fn compare_change_outside_path_is_up_to_date() {
    assert_eq!(
        compare(
            Some("skills/a"),
            r#"{"ahead_by":1,"files":[{"filename":"skills/ab/SKILL.md"}]}"#,
            GithubTracking::Branch {
                name: "main".into()
            }
        )
        .await,
        UpdateState::UpToDate
    );
}

#[tokio::test]
async fn compare_commit_against_default_branch() {
    assert_eq!(
        compare(None, r#"{"ahead_by":1}"#, GithubTracking::Commit).await,
        UpdateState::Available {
            latest: "abcdef0".into()
        }
    );
}

#[tokio::test]
async fn tag_latest_release_semver() {
    let (_server, http) = upstream(&[("/releases/latest", r#"{"tag_name":"v2.0.0"}"#)]).await;
    for (name, expected) in [
        (
            "v1.0.0",
            UpdateState::Available {
                latest: "v2.0.0".into(),
            },
        ),
        ("2.0.0", UpdateState::UpToDate),
        ("v3.0.0", UpdateState::UpToDate),
        (
            "stable",
            UpdateState::Available {
                latest: "v2.0.0".into(),
            },
        ),
    ] {
        let pin = Pin::Github {
            sha: SHA.into(),
            tracking: GithubTracking::Tag { name: name.into() },
        };
        assert_eq!(
            check(&http, &spec(None), &pin, None).await.unwrap(),
            expected
        );
        assert_eq!(
            declared_check(&http, &spec(Some(name)), None)
                .await
                .unwrap(),
            expected
        );
    }
}

#[tokio::test]
async fn tag_fallback_to_tags_list() {
    let (_server, http) = upstream(&[(
        "/tags?per_page=100",
        r#"[{"name":"stable"},{"name":"v2.10.0"},{"name":"v2.9.0"}]"#,
    )])
    .await;
    assert_eq!(
        declared_check(&http, &spec(Some("v2.9.0")), None)
            .await
            .unwrap(),
        UpdateState::Available {
            latest: "v2.10.0".into()
        }
    );
}

#[tokio::test]
async fn declared_without_reference_is_unpinned() {
    let (_server, http) = upstream(&[("/releases/latest", r#"{"tag_name":"stable"}"#)]).await;
    assert_eq!(
        declared_check(&http, &spec(None), None).await.unwrap(),
        UpdateState::Unpinned {
            latest: "stable".into()
        }
    );
}

#[tokio::test]
async fn raw_file_uses_encoded_path_and_query_and_catalog_cap() {
    let server = FakeUpstream::start(Router::new().fallback(|request: Request<Body>| async move {
        assert_eq!(
            request.uri().path_and_query().unwrap().as_str(),
            "/github/repos/o/r/contents/a/b%20%23.md?ref=a%2Fb%26c"
        );
        assert_eq!(
            request.headers()["accept"],
            "application/vnd.github.raw+json"
        );
        "raw"
    }))
    .await;
    let http = SourceHttp::new(server.endpoints(), Limits::DEFAULT);
    assert_eq!(
        raw_file(&http, "o/r", "a/b&c", "a/b #.md", None)
            .await
            .unwrap(),
        "raw"
    );
    let http = SourceHttp::new(
        server.endpoints(),
        Limits {
            catalog_bytes: 2,
            ..Limits::DEFAULT
        },
    );
    assert!(matches!(
        raw_file(&http, "o/r", "a/b&c", "a/b #.md", None).await,
        Err(SourceError::TooLarge(_))
    ));
}

#[tokio::test]
async fn folder_check_reports_update_for_incomplete_compare() {
    for (count, truncated, available) in [(299, false, false), (300, false, true), (1, true, true)]
    {
        let server = FakeUpstream::start(Router::new().fallback(
            move |request: Request<Body>| async move {
                if request.uri().path().contains("/compare/") {
                    let files = (0..count)
                        .map(|i| serde_json::json!({"filename": format!("other/{i}")}))
                        .collect::<Vec<_>>();
                    Response::new(Body::from(
                        serde_json::json!({
                            "ahead_by": 1, "files": files, "truncated": truncated
                        })
                        .to_string(),
                    ))
                } else {
                    Response::new(Body::from(HEAD))
                }
            },
        ))
        .await;
        let http = SourceHttp::new(server.endpoints(), Limits::DEFAULT);
        let mut folder = spec(None);
        folder.path = Some("skill".into());
        let pin = Pin::Github {
            sha: OLD.into(),
            tracking: GithubTracking::Branch {
                name: "main".into(),
            },
        };
        let state = check(&http, &folder, &pin, None).await.unwrap();
        let expected = if available {
            UpdateState::Available {
                latest: "abcdef0".into(),
            }
        } else {
            UpdateState::UpToDate
        };
        assert_eq!(state, expected, "count={count} truncated={truncated}");
    }
}

#[tokio::test]
async fn checks_report_repository_not_found_for_all_tracking_modes() {
    for (tracking, routes) in [
        (
            GithubTracking::Branch {
                name: "main".into(),
            },
            vec![],
        ),
        (GithubTracking::Commit, vec![("/git/ref/heads/main", HEAD)]),
        (
            GithubTracking::Tag {
                name: "v1.0.0".into(),
            },
            vec![],
        ),
    ] {
        let (_server, http) = upstream(&routes).await;
        let pin = Pin::Github {
            sha: OLD.into(),
            tracking,
        };
        let error = check(&http, &spec(None), &pin, None).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "repository not found or private: set a token secret"
        );
    }
}

#[tokio::test]
async fn compare_404_checks_repository_visibility() {
    let (_server, http) = upstream(&[("/git/ref/heads/main", HEAD)]).await;
    let pin = Pin::Github {
        sha: OLD.into(),
        tracking: GithubTracking::Branch {
            name: "main".into(),
        },
    };
    let error = check(&http, &spec(None), &pin, None).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "repository not found or private: set a token secret"
    );
}

#[tokio::test]
async fn catalog_404_distinguishes_missing_file_from_missing_repository() {
    let (_server, http) = upstream(&[]).await;
    let error = raw_file(&http, "o/r", SHA, ".claude-plugin/marketplace.json", None)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "repository not found or private: set a token secret"
    );
    let (_server, http) = upstream(&[("", REPO)]).await;
    let error = raw_file(&http, "o/r", SHA, ".claude-plugin/marketplace.json", None)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "not found on 127.0.0.1");
}
