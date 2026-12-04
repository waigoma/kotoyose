//! API キー接続のモデル一覧: 偽の API サーバーで取得・失敗・安全性・refresh を確かめる。
use axum::{
    Router,
    body::Body,
    extract::Request,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use http_body_util::BodyExt;
use kotoyose_domain::{ConfigV2, Connection};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::{SecretStore, StoragePool};
use serde_json::{Value, json};
use std::{
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tower::ServiceExt;

const KEY: &str = concat!("sk-", "fixture-secret-key-0123456789");

async fn request(app: &Router, method: &str, path: &str, csrf: bool) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost");
    if csrf {
        req = req.header("x-kotoyose-admin", "1");
    }
    let response = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let data = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&data).unwrap_or(Value::Null))
}

fn connection(provider: &str, base_url: &str) -> Connection {
    serde_json::from_value(json!({
        "driver": if provider == "claude" { "claude" } else { "openai" },
        "provider": provider,
        "auth": {"kind": "api_key", "secret": "key", "base_url": base_url},
    }))
    .unwrap()
}

fn app_with(connections: Vec<(&str, Connection)>, password: bool) -> (Arc<AppState>, Router) {
    let dir = tempfile::tempdir().unwrap();
    let secrets = SecretStore::new(dir.path().join("secrets.json"), [7; 32]);
    secrets.set("key", KEY, None).unwrap();
    std::mem::forget(dir);
    let mut config = ConfigV2::default();
    for (name, conn) in connections {
        config.connections.insert(name.into(), conn);
    }
    let state = AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", password.then(|| "pw".into())),
        Some(secrets),
    );
    let app = build_router(state.clone());
    (state, app)
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    base
}

fn model_refs(catalog: &Value) -> Vec<String> {
    catalog["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["model_ref"].as_str().unwrap().to_owned())
        .collect()
}

/// 2 ページの anthropic 形式。2 ページ目は `after_id=m2` で来る。
async fn anthropic_two_pages(requests: Arc<AtomicUsize>, req: Request) -> impl IntoResponse {
    requests.fetch_add(1, Ordering::SeqCst);
    assert_eq!(req.uri().path(), "/v1/models");
    let query = req.uri().query().unwrap_or("");
    assert!(query.contains("limit=1000"), "{query}");
    let headers: &HeaderMap = req.headers();
    assert_eq!(headers["anthropic-version"], "2023-06-01");
    if query.contains("after_id=m2") {
        axum::Json(
            json!({"data":[{"id":"fake-model-3"}],"has_more":false,"last_id":"fake-model-3"}),
        )
    } else {
        axum::Json(
            json!({"data":[{"id":"fake-model-1"},{"id":"m2"}],"has_more":true,"last_id":"m2"}),
        )
    }
}

#[tokio::test]
async fn anthropic_listing_follows_pages_and_refresh_reports_counts() {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let base = serve(Router::new().fallback(move |req: Request| {
        let counter = counter.clone();
        async move { anthropic_two_pages(counter, req).await }
    }))
    .await;
    let (_state, app) = app_with(vec![("api", connection("claude", &base))], false);

    let (status, body) = request(&app, "POST", "/admin/models/refresh", true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["providers"], json!({"claude": 3}));
    assert_eq!(body["errors"], json!({}));
    assert_eq!(hits.load(Ordering::SeqCst), 2);

    let (status, catalog) = request(&app, "GET", "/admin/components/catalog", false).await;
    assert_eq!(status, StatusCode::OK);
    let refs = model_refs(&catalog);
    for id in ["fake-model-1", "m2", "fake-model-3"] {
        assert!(refs.contains(&format!("claude/{id}")), "{id} in {refs:?}");
    }
    // 取得済みなので catalog は再取得しない。
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn catalog_fetches_in_background_without_blocking() {
    let base = serve(Router::new().fallback(|| async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        axum::Json(json!({"data":[{"id":"gpt-fake-1"}]}))
    }))
    .await;
    let (_state, app) = app_with(
        vec![("api", connection("openai", &format!("{base}/v1")))],
        false,
    );
    let started = std::time::Instant::now();
    let (status, catalog) = request(&app, "GET", "/admin/components/catalog", false).await;
    assert_eq!(status, StatusCode::OK);
    assert!(started.elapsed() < Duration::from_millis(250));
    assert!(!model_refs(&catalog).contains(&"openai/gpt-fake-1".into()));
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (_, catalog) = request(&app, "GET", "/admin/components/catalog", false).await;
        if model_refs(&catalog).contains(&"openai/gpt-fake-1".into()) {
            return;
        }
    }
    panic!("background fetch never reached the catalog");
}

#[tokio::test]
async fn rejected_key_gives_no_list_and_catalog_still_opens() {
    // 相手が受け取った鍵をそのまま返しても、応答に出ない。
    let base = serve(Router::new().fallback(|headers: HeaderMap| async move {
        let echoed = headers["authorization"].to_str().unwrap().to_owned();
        (StatusCode::UNAUTHORIZED, echoed)
    }))
    .await;
    let (_state, app) = app_with(vec![("api", connection("claude", &base))], false);
    let (status, body) = request(&app, "POST", "/admin/models/refresh", true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["providers"], json!({}));
    assert_eq!(body["errors"]["api"], "API key rejected");
    assert!(!body.to_string().contains(KEY));
    let (status, catalog) = request(&app, "GET", "/admin/components/catalog", false).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!catalog.to_string().contains(KEY));
    assert!(!model_refs(&catalog).is_empty());
}

#[tokio::test]
async fn slow_endpoint_times_out_without_a_list() {
    let base = serve(Router::new().fallback(|| async {
        tokio::time::sleep(Duration::from_secs(12)).await;
        axum::Json(json!({"data":[{"id":"too-late"}]}))
    }))
    .await;
    let (_state, app) = app_with(
        vec![("api", connection("openai", &format!("{base}/v1")))],
        false,
    );
    let started = std::time::Instant::now();
    let (status, body) = request(&app, "POST", "/admin/models/refresh", true).await;
    assert_eq!(status, StatusCode::OK);
    assert!(started.elapsed() < Duration::from_secs(11));
    assert_eq!(body["providers"], json!({}));
    assert_eq!(body["errors"]["api"], "API endpoint unreachable");
}

#[tokio::test]
async fn insecure_remote_base_url_is_not_fetched() {
    let (_state, app) = app_with(
        vec![("api", connection("openai", "http://example.com/v1"))],
        false,
    );
    let (status, body) = request(&app, "POST", "/admin/models/refresh", true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["providers"], json!({}));
    assert_eq!(
        body["errors"]["api"],
        "API base URL requires HTTPS unless loopback"
    );
}

#[tokio::test]
async fn subscription_connections_are_skipped() {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let base = serve(Router::new().fallback(move || {
        let counter = counter.clone();
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
            axum::Json(json!({"data":[]}))
        }
    }))
    .await;
    let cli: Connection = serde_json::from_value(
        json!({"driver":"claude","provider":"claude","auth":{"kind":"subscription"}}),
    )
    .unwrap();
    let (_state, app) = app_with(
        vec![
            ("cli", cli),
            ("api", connection("openai", &format!("{base}/v1"))),
        ],
        false,
    );
    let (_, body) = request(&app, "POST", "/admin/models/refresh", true).await;
    assert!(body["errors"].get("cli").is_none());
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn refresh_requires_admin_login_and_csrf() {
    let (_state, app) = app_with(vec![], true);
    let (status, _) = request(&app, "POST", "/admin/models/refresh", true).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (_state, app) = app_with(vec![], false);
    let (status, _) = request(&app, "POST", "/admin/models/refresh", false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test]
async fn key_never_reaches_logs() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(capture.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let base = serve(Router::new().fallback(|headers: HeaderMap| async move {
        (
            StatusCode::UNAUTHORIZED,
            headers["authorization"].to_str().unwrap().to_owned(),
        )
    }))
    .await;
    let (_state, app) = app_with(vec![("api", connection("claude", &base))], false);
    let _ = request(&app, "POST", "/admin/models/refresh", true).await;
    let _ = request(&app, "GET", "/admin/components/catalog", false).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let logs = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(!logs.contains(KEY), "{logs}");
}
