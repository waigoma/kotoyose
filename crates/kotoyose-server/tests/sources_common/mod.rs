//! sources_api / sources_mutations_api で共有するテスト補助。
#![allow(
    dead_code,
    reason = "each test binary uses a different subset of the helpers"
)]

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::{ConfigV2, SkillDef};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_sources::{
    SourceClient,
    model::{ItemKind, ItemRef, LocalSpec, Pin, Provenance, Resolved, SourceRecord, SourceSpec},
    policy::Endpoints,
};
use kotoyose_storage::{LibraryKind, SecretStore, StoragePool};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use tokio::{net::TcpListener, task::JoinHandle};
use tower::ServiceExt;
use url::Url;

pub struct Fake {
    pub base: Url,
    pub task: JoinHandle<()>,
}

impl Fake {
    pub async fn start(router: Router) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { base, task }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `source_client` の差し替えはルーターを作る前 (Arc がまだ 1 つのとき) に行う。
pub fn app_with(
    config: ConfigV2,
    client: Option<SourceClient>,
    secrets: Option<SecretStore>,
) -> (Arc<AppState>, Router) {
    let mut state = AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        secrets,
    );
    if let Some(client) = client {
        Arc::get_mut(&mut state).unwrap().source_client = Arc::new(client);
    }
    (state.clone(), build_router(state))
}

pub fn app() -> (Arc<AppState>, Router) {
    app_with(ConfigV2::default(), None, None)
}

pub fn app_against(fake: &Fake) -> (Arc<AppState>, Router) {
    let client = SourceClient::new(Endpoints::loopback(&fake.base));
    app_with(ConfigV2::default(), Some(client), None)
}

pub async fn call(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    csrf: bool,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost");
    if csrf {
        req = req.header("x-kotoyose-admin", "1");
    }
    let req = match body {
        Some(body) => req
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

pub async fn get_json(app: &Router, path: &str) -> (StatusCode, Value) {
    call(app, "GET", path, None, false).await
}

pub async fn post_json(app: &Router, path: &str, body: Value) -> (StatusCode, Value) {
    call(app, "POST", path, Some(body), true).await
}

pub fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

pub fn skill_md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\nBody of {name}\n")
}

pub fn local(root: &Path) -> Value {
    json!({"kind": "local", "path": root.to_str().unwrap()})
}

pub fn local_spec(root: &Path) -> SourceSpec {
    SourceSpec::Local(LocalSpec {
        path: root.to_str().unwrap().into(),
    })
}

pub fn record(id: &str, origin: SourceSpec, items: Vec<ItemRef>) -> SourceRecord {
    SourceRecord {
        id: id.into(),
        origin: origin.clone(),
        provenance: Provenance::Imported {
            resolved: Resolved {
                concrete: origin,
                pin: Pin::Content {
                    sha256: "0123456789abcdef0123".into(),
                },
                catalog_pin: None,
            },
            installed_at: chrono::Utc::now(),
        },
        items,
        drafts: vec![],
        last_check: None,
    }
}

pub fn skill_item(name: &str, digest: Option<&str>) -> ItemRef {
    ItemRef {
        kind: ItemKind::Skill,
        name: name.into(),
        digest: digest.map(Into::into),
    }
}

pub async fn store(state: &AppState, record: &SourceRecord) {
    state
        .source_store
        .put(&record.id, &serde_json::to_value(record).unwrap())
        .await
        .unwrap();
}

pub async fn put_skill(state: &AppState, name: &str, text: &str) {
    state
        .config
        .write()
        .await
        .skills
        .insert(name.into(), SkillDef::default());
    state
        .library
        .replace_all(
            LibraryKind::Skills,
            name,
            &[("SKILL.md".to_owned(), text.to_owned())],
        )
        .await
        .unwrap();
}

pub fn digest_of(text: &str) -> String {
    let mut tree = kotoyose_sources::tree::FileTree::default();
    tree.insert("SKILL.md".into(), text.as_bytes().to_vec());
    kotoyose_sources::skill_digest(&tree)
}
