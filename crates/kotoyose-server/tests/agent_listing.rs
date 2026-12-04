//! ACP 接続のモデル探索: 偽の driver で取得・キャッシュ・refresh・合流・検証を確かめる。
use async_trait::async_trait;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use http_body_util::BodyExt;
use kotoyose_domain::{ConfigV2, Connection, Isolation, Machine, Place};
use kotoyose_runtime::{
    AgentCatalog, AgentChoice, AgentDriver, RuntimeError, TurnRequest, TurnStream,
};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tower::ServiceExt;

const USER: &str = "kotoyose-service";
const PASS: &str = "test-token";

struct FakeAgent {
    calls: Arc<AtomicUsize>,
    delay: Duration,
    result: Result<AgentCatalog, ()>,
}

#[async_trait]
impl AgentDriver for FakeAgent {
    async fn run_turn(&self, _req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        Err(RuntimeError::ProviderError("not a turn driver".into()))
    }
    async fn discover(&self, _isolated: bool) -> Result<AgentCatalog, RuntimeError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        self.result
            .clone()
            .map_err(|()| RuntimeError::ProviderError("/secret/path --token=hunter2".into()))
    }
}

fn choice(id: &str, label: &str) -> AgentChoice {
    AgentChoice {
        id: id.into(),
        label: label.into(),
    }
}

fn hydrogen() -> AgentCatalog {
    AgentCatalog {
        models: vec![choice("gemini-4-hydrogen", "Gemini 4 Hydrogen")],
        thought_levels: vec![choice("low", "Low"), choice("high", "High")],
        model_thought_levels: Default::default(),
    }
}

struct Fixture {
    app: axum::Router,
    calls: Arc<AtomicUsize>,
    root: tempfile::TempDir,
}

fn connection(on: &str) -> Connection {
    serde_json::from_value(json!({
        "driver": "acp", "provider": "agy", "on": on,
        "auth": {"kind": "subscription"},
    }))
    .unwrap()
}

fn fixture(on: &str, delay: Duration, result: Result<AgentCatalog, ()>) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let mut config = ConfigV2::default();
    config.connections.insert("agy".into(), connection(on));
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
    let calls = Arc::new(AtomicUsize::new(0));
    let driver: Arc<dyn AgentDriver> = Arc::new(FakeAgent {
        calls: calls.clone(),
        delay,
        result,
    });
    let state = AppState::with_drivers(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new(USER, Some(PASS.into())),
        None,
        HashMap::from([("agy".to_owned(), driver)]),
    );
    Fixture {
        app: build_router(state),
        calls,
        root,
    }
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header(
            "authorization",
            format!("Basic {}", STANDARD.encode(format!("{USER}:{PASS}"))),
        )
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1");
    let request = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => builder.body(Body::empty()),
    }
    .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn model<'a>(catalog: &'a Value, model_ref: &str) -> Option<&'a Value> {
    catalog["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["model_ref"] == model_ref)
}

async fn put_project(f: &Fixture, model: &str, effort: &str) -> StatusCode {
    let folder = f.root.path().join("p").display().to_string();
    call(
        &f.app,
        "PUT",
        "/admin/projects/alpha",
        Some(json!({"label": "A", "place": "work", "folder": folder, "model": model, "effort": effort})),
    )
    .await
    .0
}

#[tokio::test]
async fn refresh_discovers_merges_and_caches_agent_models() {
    let f = fixture("local", Duration::ZERO, Ok(hydrogen()));
    let (status, body) = call(&f.app, "POST", "/admin/models/refresh", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["providers"], json!({"antigravity": 1}));
    assert_eq!(body["errors"], json!({}));
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);

    let (_, catalog) = call(&f.app, "GET", "/admin/components/catalog", None).await;
    let found = model(&catalog, "antigravity/gemini-4-hydrogen").expect("discovered model");
    assert_eq!(found["efforts"], json!(["low", "high"]));
    assert_eq!(found["sources"], json!(["agent"]));
    assert_eq!(found["label"], "Gemini 4 Hydrogen");
    // 畳まれた同梱の `<モデル>-<段階>` は一覧から隠れる (報告が無いときは残る: 失敗のテスト)。
    assert!(model(&catalog, "antigravity/gemini-4-hydrogen-high").is_none());
    // 1 時間キャッシュなので、catalog を何度開いても取り直さない。
    call(&f.app, "GET", "/admin/components/catalog", None).await;
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn catalog_discovers_in_the_background_with_one_run_per_connection() {
    let f = fixture("local", Duration::from_millis(300), Ok(hydrogen()));
    let started = std::time::Instant::now();
    let (_, first) = call(&f.app, "GET", "/admin/components/catalog", None).await;
    call(&f.app, "GET", "/admin/components/catalog", None).await;
    assert!(
        started.elapsed() < Duration::from_millis(250),
        "catalog must not wait"
    );
    assert!(model(&first, "antigravity/gemini-4-hydrogen").is_none());
    for _ in 0..40 {
        let (_, catalog) = call(&f.app, "GET", "/admin/components/catalog", None).await;
        if model(&catalog, "antigravity/gemini-4-hydrogen").is_some() {
            assert_eq!(f.calls.load(Ordering::SeqCst), 1);
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("background discovery never landed");
}

#[tokio::test]
async fn failures_are_reported_without_secrets_and_remembered() {
    let f = fixture("local", Duration::ZERO, Err(()));
    let (status, body) = call(&f.app, "POST", "/admin/models/refresh", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["errors"], json!({"agy": "agent could not be started"}));
    assert!(!body.to_string().contains("hunter2"));
    let (status, catalog) = call(&f.app, "GET", "/admin/components/catalog", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(model(&catalog, "antigravity/gemini-4-hydrogen-high").is_some());
    assert_eq!(f.calls.load(Ordering::SeqCst), 1, "failure is cached");
}

#[tokio::test]
async fn child_connections_are_not_discovered() {
    let f = fixture("child:win", Duration::ZERO, Ok(hydrogen()));
    let (_, body) = call(&f.app, "POST", "/admin/models/refresh", None).await;
    assert_eq!(body["providers"], json!({}));
    assert_eq!(body["errors"], json!({}));
    call(&f.app, "GET", "/admin/components/catalog", None).await;
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_discovered_effort_is_accepted_and_an_unknown_one_is_422() {
    let f = fixture("local", Duration::ZERO, Ok(hydrogen()));
    // 探索の前は、ACP に共通の段階が無いので受け付けない。
    assert_eq!(
        put_project(&f, "antigravity/gemini-4-hydrogen", "high").await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    call(&f.app, "POST", "/admin/models/refresh", None).await;
    assert_eq!(
        put_project(&f, "antigravity/gemini-4-hydrogen", "high").await,
        StatusCode::OK
    );
    assert_eq!(
        put_project(&f, "agy/gemini-4-hydrogen", "low").await,
        StatusCode::OK
    );
    assert_eq!(
        put_project(&f, "antigravity/gemini-4-hydrogen", "ultra").await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

/// 呼ぶたびに結果を差し替えられる driver。
struct Flaky {
    ok: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl AgentDriver for Flaky {
    async fn run_turn(&self, _req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        Err(RuntimeError::ProviderError("not a turn driver".into()))
    }
    async fn discover(&self, _isolated: bool) -> Result<AgentCatalog, RuntimeError> {
        if self.ok.load(Ordering::SeqCst) {
            Ok(hydrogen())
        } else {
            Err(RuntimeError::ProviderError("down".into()))
        }
    }
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_previous_models_and_reports_the_failure() {
    let flaky = Arc::new(Flaky { ok: true.into() });
    let mut config = ConfigV2::default();
    config.connections.insert("agy".into(), connection("local"));
    let driver: Arc<dyn AgentDriver> = flaky.clone();
    let state = AppState::with_drivers(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new(USER, Some(PASS.into())),
        None,
        HashMap::from([("agy".to_owned(), driver)]),
    );
    let app = build_router(state);
    let (_, body) = call(&app, "POST", "/admin/models/refresh", None).await;
    assert_eq!(body["providers"], json!({"antigravity": 1}));
    flaky.ok.store(false, Ordering::SeqCst);
    let (_, body) = call(&app, "POST", "/admin/models/refresh", None).await;
    assert_eq!(body["errors"], json!({"agy": "agent could not be started"}));
    assert_eq!(body["providers"], json!({"antigravity": 1}));
    let (_, catalog) = call(&app, "GET", "/admin/components/catalog", None).await;
    let found = model(&catalog, "antigravity/gemini-4-hydrogen").expect("kept");
    assert_eq!(found["efforts"], json!(["low", "high"]));
}
