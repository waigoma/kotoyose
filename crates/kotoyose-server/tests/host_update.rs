use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode},
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use http_body_util::BodyExt;
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use tower::ServiceExt;

fn state() -> std::sync::Arc<AppState> {
    AppState::new(
        Default::default(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", Some("test-token".into())),
        None,
    )
}

#[tokio::test]
async fn admin_host_update_requires_admin() {
    let app = build_router(state());
    for (method, path) in [
        ("GET", "/admin/host-update"),
        ("POST", "/admin/host-update/check"),
        ("POST", "/admin/host-update/download"),
        ("POST", "/admin/host-update/apply"),
        ("POST", "/admin/host-update/cancel"),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"interrupt":false}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
    }
}

#[tokio::test]
async fn admin_host_update_posts_require_csrf() {
    let app = build_router(state());
    for action in ["check", "download", "apply", "cancel"] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/admin/host-update/{action}"))
                    .header(
                        "authorization",
                        format!("Basic {}", STANDARD.encode("admin:test-token")),
                    )
                    .header("host", "localhost")
                    .header("origin", "http://localhost")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"interrupt":false}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{action}");
    }
}

#[tokio::test]
async fn attached_turn_refused_while_draining() {
    let state = state();
    state.work.drain(true);
    let response = build_router(state).oneshot(Request::builder()
        .method("POST").uri("/admin/chat/completions")
        .header("authorization", format!("Basic {}", STANDARD.encode("admin:test-token")))
        .header("host", "localhost")
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"model":"test","messages":[{"role":"user","content":"hello"}],"stream":true}"#)).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["detail"], "Kotoyose is restarting for an update.");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod release {
    use super::*;
    use kotoyose_server::host_update::HostUpdate;
    use kotoyose_sources::{
        http::SourceHttp,
        policy::{Endpoints, Limits},
    };
    use serde_json::json;
    use sha2::{Digest, Sha256};

    const VERSION: &str = "999.0.0";

    async fn upstream(
        version: &str,
        wrong_size: bool,
    ) -> (tempfile::TempDir, std::sync::Arc<HostUpdate>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let download_base = format!("{base}/releases");
        let folder = format!("/releases/waigoma/kotoyose/releases/download/v{version}");
        let name = format!("kotoyose-{version}-linux-x64.tar.gz");
        // gzip ustar with one regular file, kotoyose-999.0.0/bin/kotoyose-server.
        let archive = hex::decode(ARCHIVE).unwrap();
        let checksum = format!("{:x}  {name}\n", Sha256::digest(&archive));
        let latest = json!({
            "tag_name": format!("v{version}"),
            "html_url": format!("{base}/release"),
            "assets": [
                {"name": name, "browser_download_url": format!("{base}{folder}/{name}"),
                 "size": archive.len() + usize::from(wrong_size)},
                {"name": format!("{name}.sha256"), "browser_download_url": format!("{base}{folder}/{name}.sha256"),
                 "size": checksum.len()}
            ]
        });
        let router = Router::new()
            .route(
                "/github/repos/waigoma/kotoyose/releases/latest",
                get(move || async move { Json(latest) }),
            )
            .route(
                &format!("{folder}/{name}"),
                get(move || async move { archive }),
            )
            .route(
                &format!("{folder}/{name}.sha256"),
                get(move || async move { checksum }),
            );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let temp = tempfile::tempdir().unwrap();
        let update = HostUpdate::new(
            temp.path().join("kotoyose-server"),
            SourceHttp::new(Endpoints::loopback(&base.parse().unwrap()), Limits::DEFAULT),
            "waigoma/kotoyose".into(),
            false,
        )
        .with_download_base(download_base);
        (temp, std::sync::Arc::new(update))
    }

    #[tokio::test]
    async fn check_reports_available_when_newer() {
        let (_temp, update) = upstream(VERSION, false).await;
        update.check().await;
        let view = update.view(0).await;
        assert_eq!(view["phase"], "available");
        assert_eq!(view["latest"]["version"], VERSION);
    }

    #[tokio::test]
    async fn check_reports_up_to_date() {
        let (_temp, update) = upstream(env!("CARGO_PKG_VERSION"), false).await;
        update.check().await;
        assert_eq!(update.view(0).await["phase"], "up_to_date");
    }

    async fn download(update: &std::sync::Arc<HostUpdate>) -> serde_json::Value {
        update.check().await;
        update.start_download().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let view = update.view(0).await;
                if view["phase"] != "downloading" {
                    break view;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn download_stages_verified_binary() {
        let (temp, update) = upstream(VERSION, false).await;
        assert_eq!(download(&update).await["phase"], "ready");
        let file = temp.path().join(".kotoyose-update/kotoyose-server");
        assert_eq!(std::fs::read(file).unwrap(), b"new");
    }

    #[tokio::test]
    async fn download_rejects_mismatched_asset_size() {
        let (temp, update) = upstream(VERSION, true).await;
        assert_eq!(download(&update).await["phase"], "failed");
        assert!(
            !temp
                .path()
                .join(".kotoyose-update/kotoyose-server")
                .exists()
        );
    }

    const ARCHIVE: &str = "1f8b08000000000002ffedcd410a83301484e177945e404d4810729c16de420206126de9edfb2814c46d4110ff6f33c36c2697a5bc4bd32ea5d4bbde0d8f691ef26f6c5a9f5ae54fce8c317ed3ecd3844db7ddc7e0bddc9c1c606dcbbddabd5cd3ac2f01000000000000000000000000009ccf07d7e164d600280000";
}
