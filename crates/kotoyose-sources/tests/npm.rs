mod support;

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, StatusCode},
    response::{Redirect, Response},
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use kotoyose_sources::{
    error::SourceError,
    http::SourceHttp,
    model::{NpmSpec, NpmTracking},
    npm::{self, NpmRelease},
    policy::{AddressRule, Limits},
};
use serde_json::json;
use sha2::{Digest, Sha512};
use support::{FakeUpstream, tgz};
use url::Url;

fn spec(version: Option<&str>) -> NpmSpec {
    NpmSpec {
        package: "x".into(),
        version: version.map(str::to_owned),
        path: None,
    }
}

fn integrity(body: &[u8]) -> String {
    format!("sha512-{}", STANDARD.encode(Sha512::digest(body)))
}

#[tokio::test]
async fn npm_resolves_dist_tag_and_exact() {
    let body = tgz(&[("package/SKILL.md", b"skill")]);
    let expected = body.clone();
    let checksum = integrity(&body);
    let upstream = FakeUpstream::start(
        Router::new()
            .route(
                "/npm/x",
                get(move |headers: HeaderMap, uri: axum::http::Uri| async move {
                    assert_eq!(headers["accept"], "application/vnd.npm.install-v1+json");
                    assert_eq!(headers["user-agent"], "kotoyose-sources");
                    assert!(!headers.contains_key("authorization"));
                    assert!(!headers.contains_key("x-github-api-version"));
                    let host = headers["host"].to_str().unwrap();
                    assert_eq!(uri.path(), "/npm/x");
                    let dist =
                        json!({"tarball": format!("http://{host}/npm/tar"), "integrity": checksum});
                    axum::Json(json!({"dist-tags":{"latest":"2.0.0","next":"1.0.0"},
                "versions":{"1.0.0":{"dist":dist},"2.0.0":{"dist":dist}}}))
                }),
            )
            .route("/npm/tar", get(move || async move { body })),
    )
    .await;
    let http = SourceHttp::new(upstream.endpoints(), Limits::DEFAULT);
    for (selector, version, tracking) in [
        (
            None,
            "2.0.0",
            NpmTracking::DistTag {
                name: "latest".into(),
            },
        ),
        (
            Some("next"),
            "1.0.0",
            NpmTracking::DistTag {
                name: "next".into(),
            },
        ),
        (Some("1.0.0"), "1.0.0", NpmTracking::Exact),
    ] {
        let (release, actual) = npm::resolve(&http, &spec(selector)).await.unwrap();
        assert_eq!(release.version, version);
        assert_eq!(actual, tracking);
        assert_eq!(
            npm::download(&http, &release).await.unwrap().as_ref(),
            expected
        );
    }
    assert_eq!(
        npm::latest_version(&http, "x", "next").await.unwrap(),
        "1.0.0"
    );
}

#[tokio::test]
async fn scoped_name_is_escaped() {
    let upstream = FakeUpstream::start(Router::new().route(
        "/npm/@scope%2fn",
        get(|| async { axum::Json(json!({"dist-tags":{"latest":"1.0.0"}})) }),
    ))
    .await;
    let http = SourceHttp::new(upstream.endpoints(), Limits::DEFAULT);
    assert_eq!(
        npm::latest_version(&http, "@scope/n", "latest")
            .await
            .unwrap(),
        "1.0.0"
    );
}

#[tokio::test]
async fn integrity_mismatch_rejected() {
    let upstream =
        FakeUpstream::start(Router::new().route("/npm/tar", get(|| async { "wrong" }))).await;
    let http = SourceHttp::new(upstream.endpoints(), Limits::DEFAULT);
    let release = NpmRelease {
        version: "1.0.0".into(),
        tarball: upstream.base.join("npm/tar").unwrap(),
        integrity: integrity(b"right"),
    };
    assert!(matches!(
        npm::download(&http, &release).await,
        Err(SourceError::Integrity)
    ));
}

#[tokio::test]
async fn missing_integrity_rejected() {
    let upstream = FakeUpstream::start(Router::new().route("/npm/x", get(|| async {
        axum::Json(json!({"dist-tags":{"latest":"1.0.0"},"versions":{"1.0.0":{"dist":{"tarball":"https://registry.npmjs.org/x.tgz"}}}}))
    }))).await;
    let http = SourceHttp::new(upstream.endpoints(), Limits::DEFAULT);
    assert!(matches!(
        npm::resolve(&http, &spec(None)).await,
        Err(SourceError::Integrity)
    ));
}

#[tokio::test]
async fn tarball_on_unlisted_host_rejected() {
    let http = SourceHttp::new(
        kotoyose_sources::policy::Endpoints::public(),
        Limits::DEFAULT,
    );
    let release = NpmRelease {
        version: "1.0.0".into(),
        tarball: Url::parse("https://unlisted.invalid/tar").unwrap(),
        integrity: integrity(b""),
    };
    assert!(matches!(
        npm::download(&http, &release).await,
        Err(SourceError::Unsafe(_))
    ));
}

#[tokio::test]
async fn redirect_outside_rules_rejected() {
    let upstream = FakeUpstream::start(Router::new().route(
        "/npm/x",
        get(|| async { Redirect::temporary("/outside/x") }),
    ))
    .await;
    let http = SourceHttp::new(upstream.endpoints(), Limits::DEFAULT);
    assert!(matches!(
        npm::resolve(&http, &spec(None)).await,
        Err(SourceError::Unsafe(_))
    ));
}

#[tokio::test]
async fn body_over_cap_is_too_large() {
    let upstream = FakeUpstream::start(Router::new().route(
        "/npm/x",
        get(|| async {
            let chunks = ["1234", "5678"].map(Ok::<_, std::io::Error>);
            Response::new(Body::from_stream(futures_util::stream::iter(chunks)))
        }),
    ))
    .await;
    let http = SourceHttp::new(
        upstream.endpoints(),
        Limits {
            json_bytes: 7,
            ..Limits::DEFAULT
        },
    );
    assert!(matches!(
        npm::resolve(&http, &spec(None)).await,
        Err(SourceError::TooLarge(_))
    ));
}

#[tokio::test]
async fn public_only_rule_rejects_loopback() {
    let upstream =
        FakeUpstream::start(Router::new().route("/npm/x", get(|| async { StatusCode::OK }))).await;
    let mut endpoints = upstream.endpoints();
    for rule in &mut endpoints.rules {
        rule.addresses = AddressRule::PublicOnly;
    }
    let http = SourceHttp::new(endpoints, Limits::DEFAULT);
    assert!(matches!(
        npm::resolve(&http, &spec(None)).await,
        Err(SourceError::Unsafe(_))
    ));
}

#[tokio::test]
async fn errors_never_contain_query_or_token() {
    let upstream = FakeUpstream::start(Router::new().route(
        "/npm/x",
        get(|uri: axum::http::Uri| async move {
            if uri.query().is_some() {
                Response::builder()
                    .status(500)
                    .body(Body::from("sekret"))
                    .unwrap()
            } else {
                use axum::response::IntoResponse;
                Redirect::temporary("/npm/x?token=sekret").into_response()
            }
        }),
    ))
    .await;
    let http = SourceHttp::new(upstream.endpoints(), Limits::DEFAULT);
    let error = npm::resolve(&http, &spec(None)).await.unwrap_err();
    assert!(matches!(error, SourceError::Upstream { status: 500, .. }));
    assert!(!error.to_string().contains("sekret"));
    assert!(!error.to_string().contains("/npm/"));
}
