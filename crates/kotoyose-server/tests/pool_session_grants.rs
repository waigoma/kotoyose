//! pool の turn でも、セッション許可の読み込みと保存は同じ会話キー (設定上の先頭候補のもの) を使う。
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::approval::{PresetId, ToolClass};
use kotoyose_domain::{
    Alias, ApprovalDecision, AuthConfig, ConfigV2, Connection, DataPolicy, Driver, Placement, Pool,
    TurnEvent,
};
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::Duration,
};
use tower::ServiceExt;

/// 起動時に引き継いだ許可を記録し、execute の承認を要求する。
struct Asker {
    seen: Mutex<Vec<BTreeSet<ToolClass>>>,
}

#[async_trait]
impl AgentDriver for Asker {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        self.seen.lock().unwrap().push(
            req.approvals
                .as_ref()
                .map(|approvals| approvals.granted_classes())
                .unwrap_or_default(),
        );
        Ok(Box::pin(async_stream::stream! {
            if let Some(approvals) = req.approvals.as_ref()
                && !approvals.granted(ToolClass::Execute)
            {
                let (event, pending) = approvals.request("tool", "Permission", "execute").unwrap();
                yield event;
                if let Ok(ApprovalDecision::AllowForSession) = pending.wait().await {
                    approvals.grant(ToolClass::Execute);
                }
            }
            yield TurnEvent::Done { runtime_session_id: None, finish_reason: "stop".into() };
        }))
    }
}

fn config() -> ConfigV2 {
    let mut config = ConfigV2::default();
    config.connections.insert(
        "local".into(),
        Connection {
            driver: Driver::Claude,
            auth: AuthConfig::Subscription {
                config_dir: None,
                home: None,
            },
            on: Placement::Local,
            provider: None,
            data_policy: DataPolicy::NoTraining,
            show_quota: false,
        },
    );
    // 候補ごとに別の固定会話キーを持つ pool。
    for (name, key) in [("ask-a", "key-a"), ("ask-b", "key-b")] {
        config.aliases.insert(
            name.into(),
            Alias {
                connection: "local".into(),
                model: name.into(),
                fixed_conversation_key: Some(key.into()),
                approval_preset: Some(PresetId::AskAll),
                ..Alias::default()
            },
        );
    }
    config.pools.insert(
        "askpool".into(),
        Pool {
            cooldown_seconds: None,
            candidates: vec!["ask-a".into(), "ask-b".into()],
            description: None,
        },
    );
    config.validate().expect("fixture config");
    config
}

fn request(method: &str, path: &str, body: Value) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json");
    if path.ends_with("completions") {
        for (name, value) in [
            ("x-kotoyose-detach", "1"),
            ("x-kotoyose-events", "1"),
            ("x-kotoyose-approvals", "1"),
        ] {
            builder = builder.header(name, value);
        }
    }
    builder.body(Body::from(body.to_string())).expect("request")
}

async fn json_of(app: &Router, request: Request<Body>) -> Value {
    let response = app.clone().oneshot(request).await.expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
        .unwrap_or(Value::Null)
}

/// 実行中の turn の本文は承認待ちの間は終わらないため、状態だけ確かめて読まない。
async fn start(app: &Router, request: Request<Body>) {
    let response = app.clone().oneshot(request).await.expect("router");
    assert_eq!(response.status(), StatusCode::OK);
}

async fn turns(app: &Router) -> Vec<Value> {
    json_of(app, request("GET", "/admin/chat/turns", json!({}))).await["turns"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

async fn pending_request_id(app: &Router) -> String {
    for _ in 0..200 {
        if let Some(id) = turns(app).await.iter().find_map(|turn| {
            turn["pending_approvals"][0]["request_id"]
                .as_str()
                .map(str::to_owned)
        }) {
            return id;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no pending approval");
}

async fn wait_idle(app: &Router) {
    for _ in 0..200 {
        let busy = turns(app)
            .await
            .iter()
            .any(|turn| turn["status"] == "running" || turn["status"] == "awaiting_approval");
        if !busy {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("turn did not finish");
}

#[tokio::test]
async fn pool_grants_load_and_save_under_the_first_configured_key_even_when_it_is_cooled_down() {
    let driver = Arc::new(Asker {
        seen: Mutex::default(),
    });
    let drivers: HashMap<String, Arc<dyn AgentDriver>> =
        HashMap::from([("local".to_owned(), driver.clone() as Arc<dyn AgentDriver>)]);
    let state = AppState::with_drivers(
        config(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    );
    let app = build_router(state.clone());
    // 先頭の候補は cooldown 中。実際に走るのは 2 番目の候補だが、会話キーは先頭のもの。
    state
        .pool_state
        .write()
        .await
        .entry("askpool/ask-a".into())
        .or_default()
        .cooldown_until = Some(chrono::Utc::now() + chrono::Duration::seconds(60));
    let turn = || {
        request(
            "POST",
            "/admin/chat/completions",
            json!({"model":"askpool","stream":true,"messages":[{"role":"user","content":"hi"}]}),
        )
    };

    start(&app, turn()).await;
    let id = pending_request_id(&app).await;
    json_of(
        &app,
        request(
            "POST",
            &format!("/admin/chat/approvals/{id}"),
            json!({"decision":"allow_for_session"}),
        ),
    )
    .await;
    wait_idle(&app).await;

    // 許可は先頭の設定済み候補の会話キーに保存され、実行した候補のキーには残らない。
    let saved = |key: &'static str| {
        let sessions = state.sessions.clone();
        async move {
            sessions
                .get_session_settings(key)
                .await
                .unwrap()
                .approval_grants
        }
    };
    assert_eq!(saved("key-a").await, vec!["execute".to_owned()]);
    assert!(saved("key-b").await.is_empty());

    // 次の turn は同じキーから読み、同じ操作を再度尋ねない。
    start(&app, turn()).await;
    wait_idle(&app).await;
    let seen = driver.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].is_empty());
    assert_eq!(seen[1], BTreeSet::from([ToolClass::Execute]));
}
