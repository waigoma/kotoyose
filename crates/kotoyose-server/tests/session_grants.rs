//! セッション承認グラント、コンテキスト窓、pool の会話キー、保存する設定の整合を確かめる。
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::approval::{ApprovalPolicy, PresetId, ToolClass, TurnApproval};
use kotoyose_domain::{
    Alias, ApprovalMode, AuthConfig, ConfigV2, Connection, DataPolicy, Driver, Engine, Machine,
    Place, Placement, Pool, Surface, Toolset, TurnEvent,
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

/// 起動時に受け取った承認の状態を記録する。`ask` のときは execute の承認を要求する。
struct Asker {
    ask: bool,
    seen: Mutex<Vec<Seen>>,
}

#[derive(Clone, Debug)]
struct Seen {
    approval: TurnApproval,
    granted: BTreeSet<ToolClass>,
}

#[async_trait]
impl AgentDriver for Asker {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        self.seen.lock().unwrap().push(Seen {
            approval: req.approval,
            granted: req
                .approvals
                .as_ref()
                .map(|approvals| approvals.granted_classes())
                .unwrap_or_default(),
        });
        let ask = self.ask;
        Ok(Box::pin(async_stream::stream! {
            if ask
                && let Some(approvals) = req.approvals.as_ref()
                && !approvals.granted(ToolClass::Execute)
            {
                let (event, pending) = approvals.request("tool", "Permission", "execute").unwrap();
                yield event;
                if let Ok(kotoyose_domain::ApprovalDecision::AllowForSession) = pending.wait().await {
                    approvals.grant(ToolClass::Execute);
                }
            }
            yield TurnEvent::Usage {
                prompt_tokens: 3, completion_tokens: 2, cache_read_tokens: 0,
                input_includes_cache: false, cache_read_unknown: false, cache_write_tokens: 0,
                cost_usd: None, context_tokens: Some(10), context_window: None,
            };
            yield TurnEvent::Done { runtime_session_id: None, finish_reason: "stop".into() };
        }))
    }
}

impl Asker {
    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn connection(driver: Driver, data_policy: DataPolicy) -> Connection {
    Connection {
        driver,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
        on: Placement::Local,
        provider: None,
        data_policy,
        show_quota: false,
    }
}

fn alias(model: &str) -> Alias {
    Alias {
        connection: "local".into(),
        model: model.into(),
        ..Alias::default()
    }
}

fn config() -> ConfigV2 {
    let mut config = ConfigV2::default();
    config.connections.insert(
        "local".into(),
        connection(Driver::Claude, DataPolicy::NoTraining),
    );
    config.connections.insert(
        "untrusted".into(),
        connection(Driver::Claude, DataPolicy::Unknown),
    );
    config.engines.insert(
        "opus".into(),
        Engine {
            provider: "claude".into(),
            model: "claude-opus-5-5".into(),
            label: None,
            description: None,
            effort: None,
            efforts: Vec::new(),
            context_window: Some(200_000),
            connections: vec!["local".into()],
            cost: None,
        },
    );
    config.toolsets.insert("coding".into(), Toolset::default());
    config.places.insert(
        "host".into(),
        Place {
            on: Machine::Host,
            isolation: Default::default(),
            cwd: None,
            roots: Vec::new(),
            description: None,
        },
    );
    // 承認プリセットを持つ alias は分類単位の方針で動く。
    config.aliases.insert(
        "ask".into(),
        Alias {
            approval_preset: Some(PresetId::AskAll),
            ..alias("ask-model")
        },
    );
    // 旧 alias。承認を client に任せるが、分類単位のグラントは持たない。
    config.aliases.insert(
        "legacy".into(),
        Alias {
            surface: Surface::Write,
            approval: ApprovalMode::Client,
            ..alias("legacy-model")
        },
    );
    config.aliases.insert(
        "restricted".into(),
        Alias {
            connection: "untrusted".into(),
            surface: Surface::Write,
            ..alias("restricted-model")
        },
    );
    config.aliases.insert(
        "composed".into(),
        Alias {
            compose: Some(kotoyose_domain::Compose {
                engine: "opus".into(),
                toolset: None,
                place: "host".into(),
                approval: None,
            }),
            ..alias("claude-opus-5-5")
        },
    );
    for (name, key) in [("pool-a", "key-a"), ("pool-b", "key-b")] {
        config.aliases.insert(
            name.into(),
            Alias {
                fixed_conversation_key: Some(key.into()),
                ..alias(name)
            },
        );
    }
    config.pools.insert(
        "pool".into(),
        Pool {
            cooldown_seconds: None,
            candidates: vec!["pool-a".into(), "pool-b".into()],
            description: None,
        },
    );
    config.validate().expect("fixture config");
    config
}

fn state(ask: bool) -> (Arc<AppState>, Arc<Asker>, Router) {
    let driver = Arc::new(Asker {
        ask,
        seen: Mutex::default(),
    });
    let drivers: HashMap<String, Arc<dyn AgentDriver>> = HashMap::from(
        ["local", "untrusted"].map(|name| (name.into(), driver.clone() as Arc<dyn AgentDriver>)),
    );
    let state = AppState::with_drivers(
        config(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    );
    let app = build_router(state.clone());
    (state, driver, app)
}

fn request(method: &str, path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request")
}

/// 承認付きのデタッチ実行。会話キーは固定する。
fn detached(model: &str, conversation: &str, extra: Value) -> Request<Body> {
    let mut body = json!({
        "model": model, "stream": true,
        "messages": [{"role": "user", "content": "hi"}],
    });
    body.as_object_mut()
        .unwrap()
        .extend(extra.as_object().cloned().unwrap_or_default());
    let mut request = request("POST", "/admin/chat/completions", body);
    for (name, value) in [
        ("x-conversation-key", conversation),
        ("x-kotoyose-detach", "1"),
        ("x-kotoyose-events", "1"),
        ("x-kotoyose-approvals", "1"),
    ] {
        request.headers_mut().insert(name, value.parse().unwrap());
    }
    request
}

async fn send(app: &Router, request: Request<Body>) -> axum::response::Response {
    app.clone().oneshot(request).await.expect("router")
}

async fn json_body(response: axum::response::Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

async fn text_body(response: axum::response::Response) -> String {
    String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap()
}

/// 一覧に承認待ちが現れるまで待ち、その request_id を返す。
async fn pending_request_id(app: &Router) -> String {
    for _ in 0..200 {
        let listing =
            json_body(send(app, request("GET", "/admin/chat/turns", json!({}))).await).await;
        let pending = listing["turns"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|turn| turn["pending_approvals"][0]["request_id"].as_str());
        if let Some(id) = pending {
            return id.to_owned();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let listing = json_body(send(app, request("GET", "/admin/chat/turns", json!({}))).await).await;
    panic!("no pending approval: {listing}");
}

async fn wait_idle(app: &Router) {
    for _ in 0..200 {
        let listing =
            json_body(send(app, request("GET", "/admin/chat/turns", json!({}))).await).await;
        let running = listing["turns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|turn| turn["status"] == "running" || turn["status"] == "awaiting_approval");
        if !running {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("turn did not finish");
}

#[tokio::test]
async fn allow_for_session_persists_grant_and_seeds_next_turn() {
    let (state, driver, app) = state(true);
    let first = send(&app, detached("ask", "grants", json!({}))).await;
    assert_eq!(first.status(), StatusCode::OK);
    let id = pending_request_id(&app).await;
    let resolved = send(
        &app,
        request(
            "POST",
            &format!("/admin/chat/approvals/{id}"),
            json!({"decision": "allow_for_session"}),
        ),
    )
    .await;
    assert_eq!(resolved.status(), StatusCode::OK);
    // 許可は要求を出した turn の会話に、分類として保存される。
    let settings = state.sessions.get_session_settings("grants").await.unwrap();
    assert_eq!(settings.approval_grants, vec!["execute".to_owned()]);
    wait_idle(&app).await;

    // 次の turn は保存済みの分類を引き継ぎ、同じ操作を再度尋ねない。
    let second = send(&app, detached("ask", "grants", json!({}))).await;
    assert_eq!(second.status(), StatusCode::OK);
    wait_idle(&app).await;
    let seen = driver.seen();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].granted.is_empty());
    assert_eq!(seen[1].granted, BTreeSet::from([ToolClass::Execute]));
    // 別の会話へは波及しない。
    let other = send(&app, detached("ask", "other", json!({}))).await;
    assert_eq!(other.status(), StatusCode::OK);
    let _ = pending_request_id(&app).await;
    assert!(driver.seen()[2].granted.is_empty());
}

#[tokio::test]
async fn grants_apply_only_while_the_turn_keeps_the_saved_approval() {
    let (_state, driver, app) = state(true);
    let ask_all = json!({"selection": {"approval": "ask-all"}});
    let first = send(&app, detached("ask", "tighten", ask_all.clone())).await;
    assert_eq!(first.status(), StatusCode::OK);
    let id = pending_request_id(&app).await;
    let resolved = send(
        &app,
        request(
            "POST",
            &format!("/admin/chat/approvals/{id}"),
            json!({"decision": "allow_for_session"}),
        ),
    )
    .await;
    assert_eq!(resolved.status(), StatusCode::OK);
    wait_idle(&app).await;

    // 同じプリセットのままなら、保存した許可を引き継ぐ。
    let same = send(&app, detached("ask", "tighten", ask_all)).await;
    assert_eq!(same.status(), StatusCode::OK);
    wait_idle(&app).await;
    // プリセットを変える turn では、変更前の許可を使わない。
    let changed = json!({"selection": {"approval": "edit-auto-ask"}});
    let tighter = send(&app, detached("ask", "tighten", changed)).await;
    assert_eq!(tighter.status(), StatusCode::OK);
    let _ = pending_request_id(&app).await;
    let seen = driver.seen();
    assert_eq!(seen[1].granted, BTreeSet::from([ToolClass::Execute]));
    assert!(
        seen[2].granted.is_empty(),
        "a changed preset must not run with the old grants"
    );
}

#[tokio::test]
async fn session_grant_never_applies_to_a_legacy_alias() {
    let (state, driver, app) = state(false);
    // 許可は、そのとき保存されているプリセットの下で与えられたものとして置く。
    let patch: kotoyose_storage::SessionSettingsPatch =
        serde_json::from_value(json!({"approval": "ask-all"})).unwrap();
    state
        .sessions
        .patch_session_settings("legacy-conv", &patch)
        .await
        .unwrap();
    state
        .sessions
        .add_approval_grant("legacy-conv", "execute")
        .await
        .unwrap();
    let response = send(&app, detached("legacy", "legacy-conv", json!({}))).await;
    assert_eq!(response.status(), StatusCode::OK);
    wait_idle(&app).await;
    let seen = driver.seen();
    // 上書きのない旧 alias は従来どおりの判定で、保存済みの許可を受け取らない。
    assert!(matches!(seen[0].approval, TurnApproval::Legacy { .. }));
    assert!(seen[0].granted.is_empty());

    // 承認を上書きして分類方式に入ったターンだけが、同じ会話の許可を使う。
    let response = send(
        &app,
        detached(
            "legacy",
            "legacy-conv",
            json!({"selection": {"approval": "ask-all"}}),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    wait_idle(&app).await;
    let seen = driver.seen();
    assert!(matches!(seen[1].approval, TurnApproval::Policy(_)));
    assert_eq!(seen[1].granted, BTreeSet::from([ToolClass::Execute]));
}

#[tokio::test]
async fn allow_for_session_on_a_legacy_turn_is_rejected_and_stores_nothing() {
    let (state, _driver, app) = state(true);
    let response = send(&app, detached("legacy", "legacy-ask", json!({}))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let id = pending_request_id(&app).await;
    let rejected = send(
        &app,
        request(
            "POST",
            &format!("/admin/chat/approvals/{id}"),
            json!({"decision": "allow_for_session"}),
        ),
    )
    .await;
    assert_eq!(rejected.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let settings = state
        .sessions
        .get_session_settings("legacy-ask")
        .await
        .unwrap();
    assert!(settings.approval_grants.is_empty());
}

#[tokio::test]
async fn context_window_filled_from_engine() {
    let (_state, _driver, app) = state(false);
    let mut turn = request(
        "POST",
        "/admin/chat/completions",
        json!({
            "model": "opus", "stream": true,
            "messages": [{"role": "user", "content": "hi"}],
            "selection": {"engine": "opus", "toolset": "coding", "place": "host"},
        }),
    );
    turn.headers_mut()
        .insert("x-conversation-key", "window".parse().unwrap());
    turn.headers_mut()
        .insert("x-kotoyose-events", "1".parse().unwrap());
    let response = send(&app, turn).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text_body(response).await;
    assert!(
        body.contains("\"context_window\":200000"),
        "usage frame lacks the window: {body}"
    );
}

#[tokio::test]
async fn pool_conversation_key_stable_across_cooldown() {
    let (state, _driver, app) = state(false);
    let pool_turn = || {
        let mut turn = request(
            "POST",
            "/admin/chat/completions",
            json!({"model": "pool", "stream": false, "messages": [{"role": "user", "content": "hi"}]}),
        );
        turn.headers_mut()
            .insert("x-kotoyose-events", "1".parse().unwrap());
        turn
    };
    let first = send(&app, pool_turn()).await;
    assert_eq!(first.status(), StatusCode::OK);
    text_body(first).await;

    // 先頭の候補が cooldown 中でも、会話キーは先頭の設定済み候補のものを使う。
    state
        .pool_state
        .write()
        .await
        .entry("pool/pool-a".into())
        .or_default()
        .cooldown_until = Some(chrono::Utc::now() + chrono::Duration::seconds(60));
    let second = send(&app, pool_turn()).await;
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(second.headers()["x-resolved-model"], "pool-b");
    text_body(second).await;

    let under = |key: &'static str| {
        let sessions = state.sessions.clone();
        async move {
            sessions
                .get_session_detail(key, None, None, Some("admin"))
                .await
                .unwrap()
                .map_or(0, |detail| detail.interactions.len())
        }
    };
    assert_eq!(under("key-a").await, 2);
    assert_eq!(under("key-b").await, 0);
}

#[tokio::test]
async fn restricted_connection_with_approval_override_stays_read_only() {
    let (_state, driver, app) = state(false);
    let response = send(
        &app,
        detached(
            "restricted",
            "restricted-conv",
            json!({"selection": {"approval": "full"}}),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    wait_idle(&app).await;
    // データポリシーで制限された接続は、上書きしても読み取りだけを許す。
    assert_eq!(
        driver.seen()[0].approval,
        TurnApproval::Policy(ApprovalPolicy::preset(PresetId::ReadOnly))
    );
}

#[tokio::test]
async fn engine_less_selection_with_place_422_names_the_engine() {
    let (_state, driver, app) = state(false);
    let response = send(
        &app,
        detached("ask", "no-engine", json!({"selection": {"place": "host"}})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        json_body(response).await["detail"],
        "selection.engine is required"
    );
    assert!(driver.seen().is_empty());
}

#[tokio::test]
async fn alias_mode_turn_records_the_compose_place_or_clears_it() {
    let (state, _driver, app) = state(false);
    state
        .sessions
        .patch_session_settings(
            "place-conv",
            &kotoyose_storage::SessionSettingsPatch {
                place: Some(Some("stale".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let composed = send(&app, detached("composed", "place-conv", json!({}))).await;
    assert_eq!(composed.status(), StatusCode::OK);
    wait_idle(&app).await;
    let settings = state
        .sessions
        .get_session_settings("place-conv")
        .await
        .unwrap();
    assert_eq!(settings.place.as_deref(), Some("host"));

    // 名前付き Place を持たない旧 alias では、前の Place を残さない。
    let flat = send(&app, detached("ask", "place-conv", json!({}))).await;
    assert_eq!(flat.status(), StatusCode::OK);
    wait_idle(&app).await;
    let settings = state
        .sessions
        .get_session_settings("place-conv")
        .await
        .unwrap();
    assert_eq!(settings.place, None);
}

#[tokio::test]
async fn pool_turn_clears_the_saved_alias() {
    let (state, _driver, app) = state(false);
    let named = send(&app, detached("ask", "pool-conv", json!({}))).await;
    assert_eq!(named.status(), StatusCode::OK);
    wait_idle(&app).await;
    assert_eq!(
        state
            .sessions
            .get_session_settings("pool-conv")
            .await
            .unwrap()
            .alias
            .as_deref(),
        Some("ask")
    );
    let pooled = send(&app, detached("pool", "pool-conv", json!({}))).await;
    assert_eq!(pooled.status(), StatusCode::OK);
    wait_idle(&app).await;
    let settings = state
        .sessions
        .get_session_settings("pool-conv")
        .await
        .unwrap();
    assert_eq!(settings.alias, None);
}
