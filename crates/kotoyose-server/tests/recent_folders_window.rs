//! Host の最近のフォルダは、範囲外の新しい記録が多くても、範囲内の記録で上限まで埋める。
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use kotoyose_domain::{ConfigV2, Isolation, Machine, Place};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::{SessionSettingsPatch, StoragePool};
use serde_json::Value;
use tower::ServiceExt;

const USER: &str = "kotoyose-service";
const PASS: &str = "test-token";

fn get_recent() -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri("http://localhost/admin/places/work/folders/recent")
        .header(
            "authorization",
            format!("Basic {}", STANDARD.encode(format!("{USER}:{PASS}"))),
        )
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .body(Body::empty())
        .expect("request")
}

async fn seed(state: &AppState, key: &str, cwd: String) {
    state
        .sessions
        .patch_session_settings(
            key,
            &SessionSettingsPatch {
                cwd: Some(Some(cwd)),
                place: Some(Some("work".into())),
                ..Default::default()
            },
        )
        .await
        .expect("settings");
}

#[tokio::test]
async fn recent_folders_page_past_the_scan_window_until_the_limit_is_filled() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let mut config = ConfigV2::default();
    config.places.insert(
        "work".into(),
        Place {
            on: Machine::Host,
            isolation: Isolation::default(),
            cwd: None,
            roots: vec![root.path().display().to_string()],
            description: None,
        },
    );
    let state = AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new(USER, Some(PASS.into())),
        None,
    );
    let app = build_router(state.clone());

    // 範囲内の古い 10 件の後に、範囲外の新しい 150 件 (走査窓 64 より多い) を記録する。
    for i in 0..10 {
        seed(
            &state,
            &format!("in-{i}"),
            root.path().join(format!("in{i}")).display().to_string(),
        )
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    for i in 0..150 {
        seed(
            &state,
            &format!("out-{i}"),
            other.path().join(format!("out{i}")).display().to_string(),
        )
        .await;
    }

    let response = app.clone().oneshot(get_recent()).await.expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let paths: Vec<&str> = body["folders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|folder| folder["path"].as_str().unwrap())
        .collect();
    let shown = root.path().display().to_string();
    assert_eq!(paths.len(), 8, "{paths:?}");
    assert!(
        paths.iter().all(|path| path.starts_with(&shown)),
        "{paths:?}"
    );
}
