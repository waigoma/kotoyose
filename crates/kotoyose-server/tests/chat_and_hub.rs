use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::{
    Alias, ApprovalMode, AuthConfig, ClientPolicy, ComboCandidate, Compose, ConfigV2, Connection,
    DataPolicy, Driver, Machine, McpServer, ModelOverride, Place, Placement, Pool, PromptFile,
    SkillDef, SkillsMode, Surface, TurnEvent,
};
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tower::ServiceExt;

struct Mock {
    approval: bool,
    dropped: Arc<AtomicBool>,
}
struct Dropped(Arc<AtomicBool>);
impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}
#[async_trait]
impl AgentDriver for Mock {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        if req.model == "secret-output" {
            return Ok(Box::pin(futures_util::stream::iter([
                TurnEvent::TextDelta {
                    text: "sk-ant-".into(),
                    block: None,
                },
                TurnEvent::TextDelta {
                    text: "private-token".into(),
                    block: None,
                },
                TurnEvent::Done {
                    runtime_session_id: None,
                    finish_reason: "stop".into(),
                },
            ])));
        }
        match req.model.as_str() {
            "setup-error" => return Err(RuntimeError::ProcessFailed("missing executable".into())),
            "typed-timeout" => return Err(RuntimeError::Timeout),
            "capacity" => return Err(RuntimeError::CapacityExhausted),
            "auth-error" => return Err(RuntimeError::AuthenticationFailed),
            "first-timeout" => return Ok(Box::pin(futures_util::stream::pending())),
            _ => {}
        }
        if req.model == "typed-limit" {
            return Err(RuntimeError::RateLimited {
                message: "busy".into(),
                retry_after_secs: Some(90),
            });
        }
        if req.model == "limited" {
            return Ok(Box::pin(futures_util::stream::iter([TurnEvent::Error {
                code: "rate_limited".into(),
                message: "busy".into(),
                retryable: true,
            }])));
        }
        let approval = self.approval;
        let dropped = self.dropped.clone();
        Ok(Box::pin(async_stream::stream! {
            let _guard=Dropped(dropped);
            if approval {
                let (event,pending)=req.approvals.as_ref().expect("approvals enabled").request("tool","Permission","read").unwrap();
                yield event;
                assert_eq!(pending.wait().await.unwrap(),kotoyose_domain::ApprovalDecision::AllowOnce);
            }
            yield TurnEvent::ToolCall {id:"internal".into(),name:"Read".into(),kind:"read".into(),title:"read".into(),status:"completed".into(),input:None};
            if req.model=="batch-hang" {
                for _ in 0..29 {
                    yield TurnEvent::Usage {prompt_tokens:3,completion_tokens:2,cache_read_tokens:0,input_includes_cache: false,cache_read_unknown: false,cache_write_tokens:0,cost_usd:None,context_tokens:None,context_window:None};
                }
                std::future::pending::<()>().await;
            }
            yield TurnEvent::TextDelta {text:"hello".into(), block: None };
            if req.model=="hang" { std::future::pending::<()>().await; }
            yield TurnEvent::Usage {prompt_tokens:3,completion_tokens:2,cache_read_tokens:0,input_includes_cache: false,cache_read_unknown: false,cache_write_tokens:0,cost_usd:None,context_tokens:None,context_window:None};
            yield TurnEvent::Done {runtime_session_id:Some("native-id".into()),finish_reason:"stop".into()};
        }))
    }
}
fn combo_candidates(models: &[&str]) -> Vec<ComboCandidate> {
    models
        .iter()
        .map(|model| ComboCandidate {
            model: (*model).into(),
            effort: None,
        })
        .collect()
}
fn combo_alias(combo: &str, place: &str) -> Alias {
    Alias {
        compose: Some(Compose {
            model: combo.into(),
            effort: None,
            toolset: None,
            place: place.into(),
            // client は Read までなので、既定の編集系 preset では許可されない。
            approval: Some(kotoyose_domain::approval::PresetId::ReadOnly),
        }),
        ..Default::default()
    }
}
fn config() -> ConfigV2 {
    let mut c = ConfigV2::default();
    c.connections.insert(
        "local".into(),
        Connection {
            driver: Driver::Openai,
            auth: AuthConfig::LocalLlm {
                base_url: "http://localhost:9".into(),
            },
            on: Placement::Local,
            provider: None,
            data_policy: DataPolicy::NoTraining,
            show_quota: false,
        },
    );
    for (name, model) in [("fast", "ok"), ("primary", "limited"), ("hang", "hang")] {
        c.aliases.insert(
            name.into(),
            Alias {
                connection: "local".into(),
                model: model.into(),
                ..Default::default()
            },
        );
    }
    // combo は alias 経由でだけ呼べる。候補は先頭が使用上限に当たる (`limited`)。
    for model in ["limited", "ok"] {
        c.models
            .insert(format!("openai/{model}"), ModelOverride::default());
    }
    c.places.insert(
        "host".into(),
        Place {
            on: Machine::Host,
            isolation: Default::default(),
            cwd: None,
            roots: Vec::new(),
            description: None,
        },
    );
    c.pools.insert(
        "pool-combo".into(),
        Pool {
            candidates: combo_candidates(&["openai/limited", "openai/ok"]),
            ..Default::default()
        },
    );
    c.aliases
        .insert("pool".into(), combo_alias("pool-combo", "host"));
    c.clients.insert(
        "caller".into(),
        ClientPolicy {
            aliases: vec!["*".into()],
            places: vec![Placement::Local, Placement::Child("child".into())],
            max_surface: Surface::Read,
            ..Default::default()
        },
    );
    c
}
fn state(config: ConfigV2, approval: bool) -> (Arc<AppState>, Arc<AtomicBool>) {
    let dropped = Arc::new(AtomicBool::new(false));
    let drivers: HashMap<String, Arc<dyn AgentDriver>> = HashMap::from([(
        "local".into(),
        Arc::new(Mock {
            approval,
            dropped: dropped.clone(),
        }) as Arc<dyn AgentDriver>,
    )]);
    (
        AppState::with_drivers(
            config,
            None,
            StoragePool::memory(),
            AdminAuthConfig::new("admin", None),
            None,
            drivers,
        ),
        dropped,
    )
}
fn request(method: &str, path: &str, body: Value, token: Option<&str>) -> Request<Body> {
    let mut r = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json");
    if let Some(token) = token {
        r = r.header("authorization", format!("Bearer {token}"));
    }
    r.body(Body::from(body.to_string())).unwrap()
}
fn chat(path: &str, model: &str, stream: bool, token: Option<&str>) -> Request<Body> {
    let mut r = request(
        "POST",
        path,
        json!({"model":model,"stream":stream,"messages":[{"role":"user","content":"hi"}]}),
        token,
    );
    r.headers_mut()
        .insert("x-conversation-key", "conversation".parse().unwrap());
    r
}
async fn json_body(response: axum::response::Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}
async fn send(app: &Router, r: Request<Body>) -> axum::response::Response {
    app.clone().oneshot(r).await.unwrap()
}

#[tokio::test]
async fn completions_and_sse_persist_for_admin_and_client() {
    for admin in [false, true] {
        let (state, _) = state(config(), false);
        let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
        let app = build_router(state.clone());
        let (path, token, owner) = if admin {
            ("/admin/chat/completions", None, "admin")
        } else {
            ("/v1/chat/completions", Some(token.as_str()), "key")
        };
        let response = send(&app, chat(path, "fast", false, token)).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-session-event"], "created");
        assert_eq!(response.headers()["x-resolved-model"], "fast");
        let body = json_body(response).await;
        assert_eq!(body["choices"][0]["message"]["content"], "hello");
        assert_eq!(body["usage"]["completion_tokens"], 2);
        assert!(body["choices"][0]["message"].get("tool_calls").is_none());
        for events in [false, true] {
            let mut r = request(
                "POST",
                path,
                json!({"model":"fast","stream":true,"stream_options":{"include_usage":true},"messages":[{"role":"user","content":"hi"}]}),
                token,
            );
            r.headers_mut()
                .insert("x-conversation-key", "conversation".parse().unwrap());
            if events {
                r.headers_mut()
                    .insert("x-kotoyose-events", "true".parse().unwrap());
            }
            let response = send(&app, r).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()["x-session-event"], "resumed");
            let text = String::from_utf8(
                response
                    .into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes()
                    .to_vec(),
            )
            .unwrap();
            let frames: Vec<_> = text.split("\n\n").filter(|s| !s.is_empty()).collect();
            let first: Value =
                serde_json::from_str(frames[0].strip_prefix("data: ").unwrap()).unwrap();
            assert_eq!(first["choices"][0]["delta"]["role"], "assistant");
            assert_eq!(*frames.last().unwrap(), "data: [DONE]");
            let usage: Value =
                serde_json::from_str(frames[frames.len() - 2].strip_prefix("data: ").unwrap())
                    .unwrap();
            assert_eq!(usage["choices"], json!([]));
            assert_eq!(
                usage["usage"],
                json!({"prompt_tokens":3,"completion_tokens":2,"total_tokens":5})
            );
            for frame in frames
                .iter()
                .filter(|f| f.contains("chat.completion.chunk"))
            {
                assert!(frame.starts_with("data: "));
            }
            assert!(text.contains("[DONE]"));
            assert!(text.contains("hello"));
            assert_eq!(text.contains("event: kotoyose"), events);
        }
        let detail = state
            .sessions
            .get_session_detail("conversation", None, None, Some(owner))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.interactions.len(), 3);
        for r in detail.interactions {
            assert_eq!(r.status, "completed");
            assert_eq!(r.runtime_session_id.as_deref(), Some("native-id"));
            // 管理 API の turn は、実行先を示す run_target を先頭に記録する。
            let expected = if admin { 5 } else { 4 };
            assert_eq!(
                state.sessions.list_events(r.id).await.unwrap().len(),
                expected
            );
        }
    }
}
#[tokio::test]
async fn pool_failover_commits_secondary_headers_and_cooldown() {
    let mut config = config();
    config.pools.get_mut("pool-combo").unwrap().cooldown_seconds = Some(75);
    let (state, _) = state(config, false);
    let app = build_router(state.clone());
    let response = send(&app, chat("/admin/chat/completions", "pool", true, None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["x-resolved-model"],
        "adhoc:openai/ok/-/host"
    );
    assert!(
        state.pool_state.read().await["local|openai/limited"]
            .cooldown_until
            .is_some()
    );
    let remaining = state.pool_state.read().await["local|openai/limited"]
        .cooldown_until
        .unwrap()
        - chrono::Utc::now();
    assert!((70..=75).contains(&remaining.num_seconds()));
    let text = response.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&text).contains("[DONE]"));
}
#[tokio::test]
async fn typed_rate_limit_uses_retry_after_and_next_candidate() {
    let mut config = config();
    config
        .models
        .insert("openai/typed-limit".into(), ModelOverride::default());
    config.pools.get_mut("pool-combo").unwrap().candidates =
        combo_candidates(&["openai/typed-limit", "openai/ok"]);
    let (state, _) = state(config, false);
    let app = build_router(state.clone());
    // combo を指す alias は承認方針を持つので、対話的な承認のためにストリームで呼ぶ。
    let response = send(&app, chat("/admin/chat/completions", "pool", true, None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["x-resolved-model"],
        "adhoc:openai/ok/-/host"
    );
    let remaining = state.pool_state.read().await["local|openai/typed-limit"]
        .cooldown_until
        .unwrap()
        - chrono::Utc::now();
    assert!((85..=90).contains(&remaining.num_seconds()));
}
#[tokio::test]
async fn approval_roundtrip_and_cross_client_isolation() {
    for admin in [false, true] {
        let (state, _) = state(config(), true);
        let (_, a) = state.api_keys.create("a", Some("caller")).await.unwrap();
        let (_, b) = state.api_keys.create("b", Some("caller")).await.unwrap();
        let app = build_router(state);
        let path = if admin {
            "/admin/chat/completions"
        } else {
            "/v1/chat/completions"
        };
        let mut req = chat(path, "fast", true, (!admin).then_some(a.as_str()));
        req.headers_mut()
            .insert("x-kotoyose-events", "1".parse().unwrap());
        req.headers_mut()
            .insert("x-kotoyose-approvals", "1".parse().unwrap());
        let response = send(&app, req).await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut body = response.into_body();
        let role = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert!(String::from_utf8_lossy(&role).contains("assistant"));
        // 管理 API の turn は先頭に run_target があるので、承認要求の frame が来るまで読む。
        let event: Value = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let data = body.frame().await.unwrap().unwrap().into_data().unwrap();
                let text = String::from_utf8_lossy(&data).into_owned();
                let found = text
                    .lines()
                    .filter_map(|s| s.strip_prefix("data: "))
                    .filter_map(|data| serde_json::from_str::<Value>(data).ok())
                    .find(|event| event.get("request_id").is_some());
                if let Some(event) = found {
                    break event;
                }
            }
        })
        .await
        .expect("approval frame");
        let id = event["request_id"].as_str().unwrap();
        let cross = send(
            &app,
            request(
                "POST",
                &format!("/v1/chat/approvals/{id}"),
                json!({"decision":"allow_once"}),
                Some(&b),
            ),
        )
        .await;
        assert_eq!(cross.status(), StatusCode::NOT_FOUND);
        let prefix = if admin { "/admin" } else { "/v1" };
        let response = send(
            &app,
            request(
                "POST",
                &format!("{prefix}/chat/approvals/{id}"),
                json!({"decision":"allow_once"}),
                (!admin).then_some(a.as_str()),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let remaining = tokio::time::timeout(Duration::from_secs(2), body.collect())
            .await
            .unwrap()
            .unwrap()
            .to_bytes();
        assert!(String::from_utf8_lossy(&remaining).contains("[DONE]"));
    }
}
#[tokio::test]
async fn disconnect_drops_runtime_stream() {
    let (state, dropped) = state(config(), false);
    let app = build_router(state);
    let response = send(&app, chat("/admin/chat/completions", "hang", true, None)).await;
    let mut body = response.into_body();
    let _ = body.frame().await;
    drop(body);
    tokio::task::yield_now().await;
    assert!(dropped.load(Ordering::SeqCst));
}
#[tokio::test]
async fn child_dispatch_roundtrip() {
    let mut c = config();
    let mut child = c.connections["local"].clone();
    child.on = Placement::Child("child".into());
    c.connections.insert("child".into(), child);
    c.aliases.insert(
        "remote".into(),
        Alias {
            connection: "child".into(),
            model: "remote".into(),
            place: Placement::Child("child".into()),
            ..Default::default()
        },
    );
    let (state, _) = state(c, false);
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    state
        .child_hub
        .register_child_with_info("child", tx, Some(Default::default()));
    let hub = state.child_hub.clone();
    let task = tokio::spawn(async move {
        for expected in [None, Some(json!("child-session"))] {
            let frame = loop {
                let frame = rx.recv().await.unwrap();
                if frame.kind != "cancel" {
                    break frame;
                }
            };
            assert_eq!(frame.kind, "turn");
            assert_eq!(frame.payload["alias"], "remote");
            assert_eq!(frame.payload.get("resume_session_id"), expected.as_ref());
            hub.handle_incoming_frame(
                "child",
                kotoyose_protocol::Frame {
                    stream: frame.stream,
                    kind: "delta".into(),
                    payload: json!({"text":"remote hello"}),
                },
            )
            .await
            .unwrap();
            hub.handle_incoming_frame(
                "child",
                kotoyose_protocol::Frame {
                    stream: frame.stream,
                    kind: "result".into(),
                    payload: json!({
                        "text": "remote hello",
                        "finish_reason": "stop",
                        "runtime_session_id": "child-session",
                    }),
                },
            )
            .await
            .unwrap();
        }
    });
    let app = build_router(state);
    for _ in 0..2 {
        let response = tokio::time::timeout(
            Duration::from_secs(5),
            send(
                &app,
                chat("/v1/chat/completions", "remote", false, Some(&token)),
            ),
        )
        .await
        .expect("Child turn completes");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            json_body(response).await["choices"][0]["message"]["content"],
            "remote hello"
        );
    }
    task.await.unwrap();
}
#[tokio::test]
async fn continue_preview_transfer_policy_and_scope() {
    let (state, _) = state(config(), false);
    let (_, a) = state.api_keys.create("a", Some("caller")).await.unwrap();
    let (_, b) = state.api_keys.create("b", Some("caller")).await.unwrap();
    let app = build_router(state.clone());
    assert_eq!(
        send(&app, chat("/v1/chat/completions", "fast", false, Some(&a)))
            .await
            .status(),
        StatusCode::OK
    );
    let body = json!({"source_conversation_key":"conversation","model":"fast","message":"next"});
    let preview = send(
        &app,
        request(
            "POST",
            "/admin/sessions/handoff-preview",
            body.clone(),
            None,
        ),
    )
    .await;
    assert_eq!(preview.status(), StatusCode::OK);
    assert!(
        json_body(preview).await["summary"]
            .as_str()
            .unwrap()
            .contains("hello")
    );
    let cross = send(
        &app,
        request("POST", "/v1/sessions/continue", body.clone(), Some(&b)),
    )
    .await;
    assert_eq!(cross.status(), StatusCode::NOT_FOUND);
    let continued = send(
        &app,
        request("POST", "/v1/sessions/continue", body.clone(), Some(&a)),
    )
    .await;
    assert_eq!(continued.status(), StatusCode::OK);
    assert_ne!(
        json_body(continued).await["conversation_key"],
        "conversation"
    );
    state
        .config
        .write()
        .await
        .connections
        .get_mut("local")
        .unwrap()
        .data_policy = DataPolicy::TrainingAllowed;
    let blocked = send(
        &app,
        request("POST", "/admin/sessions/continue", body, None),
    )
    .await;
    assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
    let preview = send(
        &app,
        request(
            "POST",
            "/admin/sessions/handoff-preview",
            json!({"source_conversation_key":"conversation","model":"fast"}),
            None,
        ),
    )
    .await;
    assert_eq!(preview.status(), StatusCode::OK);
    assert_eq!(
        json_body(preview).await["transfer_policy"]["allowed"],
        false
    );
}
#[tokio::test]
async fn crud_validates_references_csrf_and_persists_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    let state = AppState::new(
        ConfigV2::default(),
        Some(path.clone()),
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    let app = build_router(state.clone());
    for (kind, name, body) in [
        (
            "connections",
            "local",
            json!({"driver":"openai","auth":{"kind":"local_llm","base_url":"http://localhost:9"}}),
        ),
        ("aliases", "fast", json!({"connection":"local","model":"m"})),
        ("mcps", "mcp", json!({"type":"stdio","command":"true"})),
    ] {
        let path = format!("/admin/{kind}/{name}");
        let mut req = request("PUT", &path, body.clone(), None);
        req.headers_mut().remove("x-kotoyose-admin");
        assert_eq!(send(&app, req).await.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            send(&app, request("PUT", &path, body, None)).await.status(),
            StatusCode::OK
        );
        let response = send(
            &app,
            request("GET", &format!("/admin/{kind}"), json!({}), None),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let payload = json_body(response).await;
        if kind == "connections" {
            assert!(
                payload[kind]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["id"] == name)
            );
        } else {
            assert!(payload[kind][name].is_object());
        }
    }
    // combo は既知のモデルの並びで、モデル参照は `/` を含むので URL エンコードして送る。
    let model = request("PUT", "/admin/models/openai%2Fm", json!({}), None);
    assert_eq!(send(&app, model).await.status(), StatusCode::OK);
    let combo = json!({"candidates":[{"model":"openai/m"}]});
    let mut req = request("PUT", "/admin/pools/pool", combo.clone(), None);
    req.headers_mut().remove("x-kotoyose-admin");
    assert_eq!(send(&app, req).await.status(), StatusCode::FORBIDDEN);
    let put = request("PUT", "/admin/pools/pool", combo, None);
    assert_eq!(send(&app, put).await.status(), StatusCode::OK);
    let listed = json_body(send(&app, request("GET", "/admin/pools", json!({}), None)).await).await;
    assert!(listed["pools"]["pool"].is_object());
    assert!(ConfigV2::from_yaml_str(&tokio::fs::read_to_string(&path).await.unwrap()).is_ok());
    assert_eq!(
        send(
            &app,
            request("DELETE", "/admin/connections/local", json!({}), None)
        )
        .await
        .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for path in [
        "/admin/pools/state".to_owned(),
        format!("/admin/browse?path={}", std::env::var("HOME").unwrap()),
    ] {
        assert_eq!(
            send(&app, request("GET", &path, json!({}), None))
                .await
                .status(),
            StatusCode::OK
        );
    }
    for path in [
        "/admin/pools/pool",
        "/admin/models/openai%2Fm",
        "/admin/aliases/fast",
        "/admin/connections/local",
        "/admin/mcps/mcp",
    ] {
        assert_eq!(
            send(&app, request("DELETE", path, json!({}), None))
                .await
                .status(),
            StatusCode::OK
        );
    }
    // 設定ファイルと、v2.1 から初めて部品を書いたときの退避ファイル。
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}
#[tokio::test]
async fn enrollment_is_single_use_and_expires() {
    let hub = kotoyose_server::child_hub::ChildHub::default();
    let code = hub.issue_enrollment("child".into(), Duration::from_secs(1));
    assert_eq!(hub.verify_enrollment(&code).as_deref(), Some("child"));
    assert!(hub.verify_enrollment(&code).is_none());
    let code = hub.issue_enrollment("child".into(), Duration::ZERO);
    assert!(hub.verify_enrollment(&code).is_none());
}

#[tokio::test]
async fn child_approval_is_remapped_and_forwarded() {
    let (state, _) = state(config(), false);
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    state.child_hub.register_child("child", tx);
    let request: kotoyose_protocol::TurnStartRequest =
        serde_json::from_value(json!({"alias":"remote","prompt":"hi"})).unwrap();
    let approvals = Arc::new(kotoyose_runtime::TurnApprovals::new(
        state.approvals.clone(),
        "owner",
    ));
    let mut stream = state
        .child_hub
        .dispatch_turn_with_approvals(
            "child",
            request,
            Some(approvals),
            kotoyose_domain::approval::TurnApproval::Legacy {
                surface: Surface::Read,
                approval: ApprovalMode::Client,
            },
        )
        .await
        .unwrap();
    let start = rx.recv().await.unwrap();
    state.child_hub.handle_incoming_frame("child",kotoyose_protocol::Frame {stream:start.stream,kind:"permission_request".into(),payload:json!({"type":"permission_request","request_id":"child-id","tool_call_id":"tool","title":"Read","tool_kind":"read"})}).await.unwrap();
    use futures_util::StreamExt;
    let event = stream.next().await.unwrap();
    let TurnEvent::PermissionRequest { request_id, .. } = event else {
        panic!("expected permission")
    };
    assert_ne!(request_id, "child-id");
    assert!(!state.approvals.decide(
        "other",
        &request_id,
        kotoyose_domain::ApprovalDecision::AllowOnce
    ));
    assert!(state.approvals.decide(
        "owner",
        &request_id,
        kotoyose_domain::ApprovalDecision::AllowOnce
    ));
    let task = tokio::spawn(async move { stream.next().await });
    let reply = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply.kind, "permission_response");
    assert_eq!(reply.payload["request_id"], "child-id");
    assert_eq!(reply.payload["decision"], "allow_once");
    state
        .child_hub
        .handle_incoming_frame(
            "child",
            kotoyose_protocol::Frame {
                stream: start.stream,
                kind: "result".into(),
                payload: json!({"text":"","finish_reason":"stop"}),
            },
        )
        .await
        .unwrap();
    assert!(matches!(task.await.unwrap(), Some(TurnEvent::Done { .. })));
}

#[tokio::test]
async fn websocket_uses_framed_protocol_and_rejects_reused_codes() {
    use futures_util::{SinkExt, StreamExt};
    let (state, _) = state(config(), false);
    let code = state
        .child_hub
        .issue_enrollment("ws-child".into(), Duration::from_secs(60));
    let app = build_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let url = format!("ws://{addr}/child/ws?code={code}");
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let hello = kotoyose_protocol::encode_frame(
        0,
        "hello",
        &json!({"protocol":1,"version":"test","platform":"linux","features":[]}),
    )
    .unwrap();
    socket
        .send(tokio_tungstenite::tungstenite::Message::Binary(hello))
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let frame = kotoyose_protocol::decode_frame(&reply.into_data()).unwrap();
    assert_eq!(frame.kind, "hello_ok");
    assert!(state.child_hub.names().contains(&"ws-child".into()));
    assert!(tokio_tungstenite::connect_async(&url).await.is_err());
    socket.close(None).await.unwrap();
    server.abort();
}

#[tokio::test]
async fn crud_prompts_skills_reload_import_and_bump_validation() {
    if std::env::var_os("KOTOYOSE_IMPORT_TEST_CHILD").is_none() {
        let root = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "crud_prompts_skills_reload_import_and_bump_validation",
            ])
            .env("KOTOYOSE_IMPORT_TEST_CHILD", "1")
            .env("KOTOYOSE_IMPORT_ROOTS", root.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir_in(std::env::var_os("KOTOYOSE_IMPORT_ROOTS").unwrap()).unwrap();
    let config_path = dir.path().join("config.yml");
    let mut state = AppState::new(
        ConfigV2::default(),
        Some(config_path.clone()),
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    Arc::get_mut(&mut state).unwrap().declarations_dir = dir.path().join("provider-declarations");
    let app = build_router(state.clone());
    for plural in ["prompts", "skills"] {
        let response = send(
            &app,
            request(
                "PUT",
                &format!("/admin/{plural}/example"),
                json!({"path":"/tmp/example.md"}),
                None,
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            send(
                &app,
                request(
                    "DELETE",
                    &format!("/admin/{plural}/example"),
                    json!({}),
                    None
                )
            )
            .await
            .status(),
            StatusCode::OK
        );
    }
    let yaml = "version: 2\nprompts:\n  loaded:\n    path: /tmp/prompt.md\n";
    tokio::fs::write(&config_path, yaml).await.unwrap();
    assert_eq!(
        send(&app, request("POST", "/admin/reload", json!({}), None))
            .await
            .status(),
        StatusCode::OK
    );
    assert!(state.config.read().await.prompts.contains_key("loaded"));
    tokio::fs::write(&config_path, "version: 9").await.unwrap();
    assert_eq!(
        send(&app, request("POST", "/admin/reload", json!({}), None))
            .await
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert!(state.config.read().await.prompts.contains_key("loaded"));
    let transcript = dir.path().join("session.jsonl");
    tokio::fs::write(&transcript,format!("{}\n{}\n",json!({"type":"user","sessionId":"imported","message":{"content":"hi sk-secret123"}}),json!({"type":"assistant","message":{"model":"test","content":[{"type":"text","text":"reply"}]}}))).await.unwrap();
    let response = send(
        &app,
        request(
            "POST",
            "/admin/imports/run",
            json!({"source_kind":"claude","path":transcript}),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["imported"], 1);
    let detail = state
        .sessions
        .get_session_detail("imported", None, None, None)
        .await
        .unwrap()
        .unwrap();
    assert!(!detail.interactions[0].prompt.contains("sk-secret123"));
    assert_eq!(detail.interactions[0].response.as_deref(), Some("reply"));
    let response = send(
        &app,
        request(
            "POST",
            "/admin/provider-declarations/grok-build/bump-version",
            json!({"version":"invalid"}),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let response = send(
        &app,
        request(
            "POST",
            "/admin/provider-declarations/grok-build/bump-version",
            json!({"version":"1.2.3","url_overrides":{"unknown":["http://localhost/"]}}),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn policy_csrf_and_admin_visibility() {
    let mut c = config();
    c.clients.get_mut("caller").unwrap().aliases = vec!["fast".into()];
    let (state, _) = state(c, false);
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    let app = build_router(state.clone());
    assert_eq!(
        send(
            &app,
            chat("/v1/chat/completions", "pool", false, Some(&token))
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(
            &app,
            chat("/v1/chat/completions", "primary", false, Some(&token))
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    let mut cwd = chat("/v1/chat/completions", "fast", false, Some(&token));
    *cwd.body_mut() = Body::from(
        json!({"model":"fast","messages":[{"role":"user","content":"hi"}],"cwd":"/etc"})
            .to_string(),
    );
    assert_eq!(send(&app, cwd).await.status(), StatusCode::FORBIDDEN);
    let limited = request(
        "POST",
        "/v1/chat/completions",
        json!({"model":"fast","messages":[{"role":"user","content":"hi"}],"max_tokens":10}),
        Some(&token),
    );
    assert_eq!(
        send(&app, limited).await.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let mut missing_csrf = chat("/admin/chat/completions", "fast", false, None);
    missing_csrf.headers_mut().remove("x-kotoyose-admin");
    assert_eq!(
        send(&app, missing_csrf).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(&app, chat("/admin/chat/completions", "fast", false, None))
            .await
            .status(),
        StatusCode::OK
    );
    let response = send(
        &app,
        request("GET", "/admin/sessions/conversation", json!({}), None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await["turns"].as_array().unwrap().len(),
        1
    );
    let (_, reserved) = state
        .api_keys
        .create("admin", Some("caller"))
        .await
        .unwrap();
    assert_eq!(
        send(
            &app,
            chat("/v1/chat/completions", "fast", false, Some(&reserved))
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn child_controls_and_declaration_push_use_correct_streams() {
    let (state, _) = state(config(), false);
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let old = state.child_hub.register_child("child", tx.clone());
    let current = state.child_hub.register_child("child", tx);
    state.child_hub.disconnect("child", &old);
    assert!(state.child_hub.is_current("child", &current));
    let hub = state.child_hub.clone();
    let peer = tokio::spawn(async move {
        let frame = rx.recv().await.unwrap();
        assert_eq!(frame.kind, "status");
        assert!(frame.stream >= 2);
        hub.handle_incoming_frame(
            "child",
            kotoyose_protocol::Frame {
                stream: frame.stream,
                kind: "status_result".into(),
                payload: json!({"state":"logged_in"}),
            },
        )
        .await
        .unwrap();
        let frame = rx.recv().await.unwrap();
        assert_eq!(frame.kind, "session_collect");
        hub.handle_incoming_frame(
            "child",
            kotoyose_protocol::Frame {
                stream: frame.stream,
                kind: "session_collect_batch".into(),
                payload: json!({"turns":[]}),
            },
        )
        .await
        .unwrap();
        hub.handle_incoming_frame(
            "child",
            kotoyose_protocol::Frame {
                stream: frame.stream,
                kind: "session_collect_done".into(),
                payload: json!({"files_scanned":1}),
            },
        )
        .await
        .unwrap();
        let frame = rx.recv().await.unwrap();
        assert_eq!(frame.kind, "provider_catalog");
        assert_eq!(frame.stream, 0);
        assert!(frame.payload["offers"].is_array());
    });
    let app = build_router(state);
    let response = send(
        &app,
        request(
            "POST",
            "/admin/children/child/status",
            json!({"provider":"claude"}),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["state"], "logged_in");
    let response = send(
        &app,
        request(
            "POST",
            "/admin/children/child/collect",
            json!({"source_kind":"claude","max_files":1,"max_turns":1}),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["result"]["files_scanned"], 1);
    assert_eq!(
        send(
            &app,
            request(
                "POST",
                "/admin/children/child/push-declarations",
                json!({}),
                None
            )
        )
        .await
        .status(),
        StatusCode::OK
    );
    peer.await.unwrap();
}

#[tokio::test]
async fn child_turn_uses_legacy_route_declaration_and_windows_cwd() {
    use kotoyose_server::child_hub::ChildHelloInfo;
    for (driver, expected, requested, image, provider, surface, effort) in [
        (
            Driver::Codex,
            "codex.app-server",
            Some("C:\\work\\project"),
            false,
            None,
            Surface::Read,
            None,
        ),
        (
            Driver::Codex,
            "codex.app-server",
            None,
            false,
            None,
            Surface::Full,
            Some("high"),
        ),
        (
            Driver::Claude,
            "claude.agent-sdk",
            None,
            false,
            None,
            Surface::Write,
            None,
        ),
        (
            Driver::Acp,
            "cli.acp",
            None,
            false,
            Some("grok-build"),
            Surface::Write,
            Some("high"),
        ),
        (
            Driver::Acp,
            "cli.acp",
            Some("C:\\work\\project"),
            true,
            Some("cursor-cli"),
            Surface::Full,
            None,
        ),
        (
            Driver::Acp,
            "cli.acp",
            None,
            false,
            Some("agy-cli"),
            Surface::Write,
            None,
        ),
        (
            Driver::Openai,
            "openai.chat",
            None,
            false,
            None,
            Surface::Read,
            None,
        ),
        (
            Driver::Acp,
            "cli.acp",
            None,
            false,
            Some("grok-build"),
            Surface::Read,
            None,
        ),
    ] {
        let mut c = config();
        let mut connection = c.connections["local"].clone();
        connection.driver = driver;
        connection.auth = AuthConfig::Subscription {
            config_dir: None,
            home: None,
        };
        connection.provider = provider.map(str::to_owned);
        c.connections.insert("child".into(), connection);
        c.aliases.insert(
            "remote".into(),
            Alias {
                connection: "child".into(),
                model: "remote-model".into(),
                place: Placement::Child("child".into()),
                surface,
                timeout_seconds: effort.map(|_| 120),
                bare: true,
                cwd: Some("/srv/kotoyose-workspace".into()),
                allow_cwd_override: true,
                cwd_allowed_roots: vec!["C:\\work".into()],
                ..Default::default()
            },
        );
        let (state, _) = state(c, false);
        if effort.is_some() {
            state
                .config
                .write()
                .await
                .settings
                .insert("approval_timeout_seconds".into(), 321.into());
        }
        let decl = kotoyose_protocol::bundled_declarations()
            .into_iter()
            .find(|d| d.id == provider.unwrap_or("grok-build"))
            .unwrap();
        let sha = decl.sha256.clone();
        *state.declarations.write().await = vec![decl];
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        state.child_hub.register_child_with_info(
            "child",
            tx,
            Some(ChildHelloInfo {
                platform: Some("windows-x64".into()),
                providers: vec![
                    json!({"provider":provider.unwrap_or("grok-build"),"sha256":sha,"capability":"unrestricted"}),
                ],
                ..Default::default()
            }),
        );
        let hub = state.child_hub.clone();
        let peer = tokio::spawn(async move {
            let frame = rx.recv().await.unwrap();
            let p = &frame.payload;
            assert_eq!(p["route"]["driver"], expected);
            assert_eq!(p["route"]["connection"], "child");
            assert_eq!(p["route"]["model"], "remote-model");
            let mut expected_preset = json!({
                "route":"child", "on":"child:child", "bare":true,
                "approval_timeout_seconds":if effort.is_some() { 321 } else { 1800 },
                "allow_cwd_override":true,"cwd_allowed_roots":["C:\\work"],"mcp_refs":[],
            });
            if driver != Driver::Claude {
                expected_preset["agent"] = json!({"place":"host","surface":if surface == Surface::Read { "read" } else { "write" }});
            }
            if let Some(effort) = effort {
                expected_preset["effort"] = json!(effort);
                expected_preset["timeout_seconds"] = json!(120);
            }
            if surface == Surface::Full {
                expected_preset["allow"] = json!({"full":true});
            }
            assert_eq!(p["preset"], expected_preset);
            let mut expected_route =
                json!({"driver":expected,"connection":"child","model":"remote-model"});
            let mut expected_connection = json!({
                "provider":provider.unwrap_or(match driver { Driver::Codex => "codex", Driver::Claude => "claude", _ => "openai" }),
                "kind":"subscription","on":"child:child","data_policy":"no_training",
            });
            if let Some(profile) = provider {
                expected_route["profile"] = json!(profile);
                expected_connection["profile"] = json!(profile);
            }
            assert_eq!(p["route"], expected_route);
            assert_eq!(p["connection"], expected_connection);

            assert_eq!(p["preset"]["cwd_allowed_roots"], json!(["C:\\work"]));
            if driver != Driver::Claude {
                assert_eq!(p["preset"]["agent"]["place"], "host");
            } else {
                assert!(p["preset"].get("agent").is_none());
            }
            assert_eq!(p["preset"]["on"], "child:child");
            assert_eq!(p["connection"]["kind"], "subscription");
            assert_eq!(p["prompts"], json!([]));
            assert_eq!(p["skills"], json!([]));
            if image {
                assert_eq!(p["prompt"]["parts"][0], json!({"type":"text","text":"hi"}));
                assert_eq!(p["prompt"]["parts"][1]["type"], "image");
            } else {
                assert_eq!(p["prompt"]["text"], "hi");
            }
            if driver == Driver::Acp {
                assert_eq!(p["declaration_sha256"], sha);
                assert_eq!(
                    p["capability"],
                    match surface {
                        Surface::Read => "read",
                        Surface::Write => "write",
                        Surface::Full => "unrestricted",
                    }
                );
                assert_eq!(
                    p["preset"]["allow"]["full"],
                    if surface == Surface::Full {
                        json!(true)
                    } else {
                        Value::Null
                    }
                );
                if surface != Surface::Read {
                    assert_eq!(p["cwd"], requested.unwrap_or("C:\\work"));
                }
            } else if let Some(requested) = requested {
                assert_eq!(p["cwd"], requested);
            } else {
                assert!(p.get("cwd").is_none());
            }
            hub.handle_incoming_frame(
                "child",
                kotoyose_protocol::Frame {
                    stream: frame.stream,
                    kind: "result".into(),
                    payload: json!({"text":"ok"}),
                },
            )
            .await
            .unwrap();
        });
        let content = if image {
            json!([{"type":"text","text":"hi"},{"type":"image_url","image_url":{"url":"https://example.com/image.png"}}])
        } else {
            json!("hi")
        };
        let response = send(&build_router(state),request("POST","/admin/chat/completions",json!({"model":"remote","messages":[{"role":"user","content":content}],"cwd":requested,"reasoning_effort":effort}),None)).await;
        assert_eq!(response.status(), StatusCode::OK);
        peer.await.unwrap();
    }
}

#[tokio::test]
async fn child_full_requires_approval_or_feature_and_platform_pin() {
    use kotoyose_server::child_hub::ChildHelloInfo;
    for (feature, platform_matches, explicit, allowed) in [
        (false, true, false, false),
        (true, true, false, true),
        (true, false, false, false),
        (false, false, true, true),
    ] {
        let mut c = config();
        c.connections.get_mut("local").unwrap().driver = Driver::Acp;
        c.connections.get_mut("local").unwrap().provider = Some("grok-build".into());
        let alias = c.aliases.get_mut("fast").unwrap();
        alias.place = Placement::Child("child".into());
        alias.surface = Surface::Full;
        let (state, _) = state(c, false);
        let mut decl = kotoyose_protocol::bundled_declarations()
            .into_iter()
            .find(|d| d.id == "grok-build")
            .unwrap();
        let pin = decl
            .platforms
            .iter_mut()
            .find(|p| p.os == "windows")
            .unwrap();
        pin.max_capability = kotoyose_protocol::Capability::Unrestricted;
        let platform = if platform_matches {
            format!("{}-{}", pin.os, pin.arch)
        } else {
            "unknown-unknown".into()
        };
        let providers = if explicit {
            vec![json!({"provider":decl.id,"sha256":decl.sha256,"capability":"unrestricted"})]
        } else {
            vec![]
        };
        *state.declarations.write().await = vec![decl];
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        state.child_hub.register_child_with_info(
            "child",
            tx,
            Some(ChildHelloInfo {
                platform: Some(platform),
                features: if feature {
                    vec!["provider-data-unrestricted/1".into()]
                } else {
                    vec![]
                },
                providers,
                ..Default::default()
            }),
        );
        let hub = state.child_hub.clone();
        let peer = tokio::spawn(async move {
            if allowed {
                let frame = rx.recv().await.unwrap();
                assert_eq!(frame.payload["capability"], "unrestricted");
                assert_eq!(frame.payload["preset"]["allow"]["full"], true);
                hub.handle_incoming_frame(
                    "child",
                    kotoyose_protocol::Frame {
                        stream: frame.stream,
                        kind: "result".into(),
                        payload: json!({"text":"ok"}),
                    },
                )
                .await
                .unwrap();
            }
        });
        let response = send(
            &build_router(state),
            chat("/admin/chat/completions", "fast", false, None),
        )
        .await;
        assert_eq!(
            response.status(),
            if allowed {
                StatusCode::OK
            } else {
                StatusCode::FORBIDDEN
            }
        );
        peer.await.unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn admin_paths_reject_outside_roots_and_symlink_escape() {
    let allowed = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), allowed.path().join("escape")).unwrap();
    let mut c = config();
    c.aliases.get_mut("fast").unwrap().cwd_allowed_roots =
        vec![allowed.path().to_string_lossy().into_owned()];
    let (state, _) = state(c, false);
    let app = build_router(state);
    let response = send(
        &app,
        request(
            "GET",
            &format!("/admin/browse?path={}", allowed.path().display()),
            json!({}),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(json_body(response).await["parent"].is_null());
    for path in [
        outside.path().to_path_buf(),
        allowed.path().join("escape"),
        "/etc/passwd".into(),
    ] {
        assert_eq!(
            send(
                &app,
                request(
                    "GET",
                    &format!("/admin/browse?path={}", path.display()),
                    json!({}),
                    None
                )
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send(
                &app,
                request(
                    "POST",
                    "/admin/imports/run",
                    json!({"source_kind":"claude","path":path}),
                    None
                )
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );
    }
}

#[tokio::test]
async fn declaration_mutations_notify_every_connected_child() {
    use kotoyose_server::child_hub::ChildHelloInfo;

    let dir = tempfile::tempdir().unwrap();
    let (mut state, _) = state(config(), false);
    let declarations_dir = dir.path().join("provider-declarations");
    Arc::get_mut(&mut state).unwrap().declarations_dir = declarations_dir.clone();
    let mut peers = Vec::new();
    for (name, official) in [("legacy", false), ("updated", true)] {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        let mut features = vec!["provider-data/1".into()];
        if official {
            features.push("provider-data-official/1".into());
        }
        state.child_hub.register_child_with_info(
            name,
            tx,
            Some(ChildHelloInfo {
                features,
                ..Default::default()
            }),
        );
        peers.push((rx, official));
    }
    let app = build_router(state);
    for (method, path, present) in [
        (
            "POST",
            "/admin/provider-declarations/bundled/grok-build",
            true,
        ),
        ("DELETE", "/admin/provider-declarations/grok-build", false),
    ] {
        let response = send(&app, request(method, path, json!({}), None)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let saved = declarations_dir.join("grok-build.json");
        if present {
            let declaration =
                kotoyose_protocol::parse_declaration(&std::fs::read(&saved).unwrap()).unwrap();
            let bundled = kotoyose_protocol::bundled_declarations()
                .into_iter()
                .find(|d| d.id == "grok-build")
                .unwrap();
            assert_eq!(declaration.sha256, bundled.sha256);
        } else {
            assert!(!saved.exists());
        }
        for (peer, official) in &mut peers {
            let frame = tokio::time::timeout(Duration::from_secs(2), peer.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(frame.kind, "provider_declarations");
            assert_eq!(frame.stream, 0);
            assert_eq!(
                frame.payload["offers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["id"] == "grok-build"),
                present && *official
            );
        }
    }
}

#[tokio::test]
async fn assistant_secret_is_redacted_in_response_and_database() {
    let mut config = config();
    config.aliases.get_mut("fast").unwrap().model = "secret-output".into();
    let (state, _) = state(config, false);
    let app = build_router(state.clone());
    let response = send(&app, chat("/admin/chat/completions", "fast", false, None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    assert_eq!(body["choices"][0]["message"]["content"], "[REDACTED]");
    let detail = state
        .sessions
        .get_session_detail("conversation", None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        detail.interactions[0].response.as_deref(),
        Some("[REDACTED]")
    );
    let events = state
        .sessions
        .list_events(detail.interactions[0].id)
        .await
        .unwrap();
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("private-token")
    );
}

#[tokio::test]
async fn auth_disabled_still_requires_csrf_and_loopback_host() {
    let (state, _) = state(config(), false);
    let app = build_router(state);
    let mut req = request("PUT", "/admin/settings", json!({}), None);
    req.headers_mut().remove("x-kotoyose-admin");
    assert_eq!(send(&app, req).await.status(), StatusCode::FORBIDDEN);
    for host in [
        "evil.example",
        "localhost.evil",
        "127.0.0.1.evil",
        "[::1]:bad",
    ] {
        let mut req = request("GET", "/admin/config", json!({}), None);
        req.headers_mut().insert("host", host.parse().unwrap());
        assert_eq!(
            send(&app, req).await.status(),
            StatusCode::FORBIDDEN,
            "{host}"
        );
    }
    for host in ["localhost", "localhost:8000", "127.0.0.1:80", "[::1]:8000"] {
        let mut req = request("GET", "/admin/config", json!({}), None);
        req.headers_mut().insert("host", host.parse().unwrap());
        assert_eq!(send(&app, req).await.status(), StatusCode::OK, "{host}");
    }
}

#[tokio::test]
async fn running_interaction_with_no_events_exists() {
    let (state, _) = state(config(), false);
    let id = state
        .sessions
        .record_received(Default::default())
        .await
        .unwrap();
    let app = build_router(state);
    let response = send(
        &app,
        request(
            "GET",
            &format!("/admin/interactions/{id}/events"),
            json!({}),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["events"], json!([]));
    let response = send(
        &app,
        request("GET", "/admin/interactions/99999/events", json!({}), None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn browse_home_defaults_and_files_contract() {
    let (state, _) = state(config(), false);
    let app = build_router(state);
    for query in ["", "?path=", "?path=~"] {
        let response = send(
            &app,
            request("GET", &format!("/admin/browse{query}"), json!({}), None),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let value = json_body(response).await;
        assert_eq!(value["current"], value["path"]);
        assert_eq!(
            value["path"],
            std::fs::canonicalize(std::env::var("HOME").unwrap())
                .unwrap()
                .to_string_lossy()
                .as_ref()
        );
        assert!(value["directories"].is_array());
        assert!(value["files"].is_array());
    }
}

#[tokio::test]
async fn pool_retries_setup_and_timeouts_without_rate_limit_cooldown() {
    for model in [
        "setup-error",
        "typed-timeout",
        "first-timeout",
        "capacity",
        "auth-error",
    ] {
        let mut config = config();
        config
            .models
            .insert(format!("openai/{model}"), ModelOverride::default());
        config.pools.get_mut("pool-combo").unwrap().candidates =
            combo_candidates(&[&format!("openai/{model}"), "openai/ok"]);
        config.aliases.get_mut("pool").unwrap().timeout_seconds = Some(1);
        let (state, _) = state(config, false);
        let response = send(
            &build_router(state.clone()),
            chat("/admin/chat/completions", "pool", true, None),
        )
        .await;
        assert_eq!(
            response.status(),
            if matches!(model, "capacity" | "auth-error") {
                StatusCode::BAD_GATEWAY
            } else {
                StatusCode::OK
            },
            "{model}"
        );
        assert!(
            state
                .pool_state
                .read()
                .await
                .get(&format!("local|openai/{model}"))
                .is_none_or(|s| s.cooldown_until.is_none())
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_cwd_symlink_escape_is_rejected_before_execution() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("master.key"), "private").unwrap();
    let link = root.path().join("escape");
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    let mut config = config();
    let alias = config.aliases.get_mut("fast").unwrap();
    alias.allow_cwd_override = true;
    alias.cwd_allowed_roots = vec![root.path().to_string_lossy().into_owned()];
    let (state, _) = state(config, false);
    let response = send(
        &build_router(state),
        request(
            "POST",
            "/admin/chat/completions",
            json!({"model":"fast","cwd":link,"messages":[{"role":"user","content":"hi"}]}),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

/// driver に渡る解決済みの入力を記録する。2 番目は skill の展開先で、破棄時に消す。
#[derive(Default)]
struct Capture(
    std::sync::Mutex<Vec<TurnRequest>>,
    std::sync::Mutex<Option<std::path::PathBuf>>,
);
impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(dir) = self.1.lock().unwrap().take() {
            let _ = kotoyose_runtime::skills::remove_cache(&dir);
        }
    }
}
#[async_trait]
impl AgentDriver for Capture {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        self.0.lock().unwrap().push(req);
        Ok(Box::pin(futures_util::stream::iter([TurnEvent::Done {
            runtime_session_id: None,
            finish_reason: "stop".into(),
        }])))
    }
}
impl Capture {
    fn take(&self) -> TurnRequest {
        let mut requests = self.0.lock().unwrap();
        assert_eq!(requests.len(), 1);
        requests.pop().unwrap()
    }
}
fn capture_state(config: ConfigV2) -> (Arc<AppState>, Arc<Capture>) {
    let capture = Arc::new(Capture::default());
    let drivers: HashMap<String, Arc<dyn AgentDriver>> =
        HashMap::from([("local".into(), capture.clone() as Arc<dyn AgentDriver>)]);
    let mut state = AppState::with_drivers(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    );
    // skill の展開を実データ領域に書かない。
    let cache = std::env::temp_dir().join(format!("kotoyose-skill-cache-{}", uuid::Uuid::new_v4()));
    *capture.1.lock().unwrap() = Some(cache.clone());
    Arc::get_mut(&mut state).unwrap().skill_cache_dir = cache;
    (state, capture)
}
/// 本文を書いた一時ファイルを prompt `base` と skill `review` として alias `fast` (claude driver) に配線する。
fn wire_prompt_and_skill(config: &mut ConfigV2, dir: &std::path::Path) {
    let prompt = dir.join("prompt.md");
    let skill = dir.join("skill");
    std::fs::create_dir(&skill).unwrap();
    std::fs::write(&prompt, "base prompt").unwrap();
    std::fs::write(skill.join("SKILL.md"), "skill instructions").unwrap();
    config.prompts.insert(
        "base".into(),
        PromptFile {
            path: Some(prompt.to_string_lossy().into_owned()),
            ..Default::default()
        },
    );
    config.skills.insert(
        "review".into(),
        SkillDef {
            path: Some(skill.to_string_lossy().into_owned()),
            ..Default::default()
        },
    );
    let alias = config.aliases.get_mut("fast").unwrap();
    alias.prompts = vec!["base".into()];
    alias.skills = vec!["review".into()];
    // openai はファイルを読めず skill を常に inline にするため、ファイルを読める driver にする。
    config.connections.get_mut("local").unwrap().driver = Driver::Claude;
}
fn chat_with_cwd(path: &str, cwd: &str, token: Option<&str>) -> Request<Body> {
    request(
        "POST",
        path,
        json!({"model":"fast","cwd":cwd,"messages":[{"role":"user","content":"hi"}]}),
        token,
    )
}

#[cfg(unix)]
#[tokio::test]
async fn host_cwd_expands_tilde_before_containment() {
    // HOME は process 全体で共有するため書き換えず、実際の HOME の下に作業場所を作る。
    let home = std::env::var("HOME").unwrap();
    let root = tempfile::Builder::new()
        .prefix("kotoyose-test-")
        .tempdir_in(&home)
        .unwrap();
    std::fs::create_dir_all(root.path().join("ws/sub")).unwrap();
    std::fs::create_dir(root.path().join("outside")).unwrap();
    let name = root.path().file_name().unwrap().to_str().unwrap();
    let canonical = root.path().canonicalize().unwrap();
    let tilde_root = format!("~/{name}/ws");

    let mut config = config();
    let alias = config.aliases.get_mut("fast").unwrap();
    alias.cwd = Some(tilde_root.clone());
    alias.allow_cwd_override = true;
    alias.cwd_allowed_roots = vec![tilde_root.clone()];
    config.clients.get_mut("caller").unwrap().workspace_roots = vec![tilde_root.clone()];
    // alias は `~`、client は絶対パスという書き方の混在も同じ場所として扱う。
    let mut absolute = config.clients["caller"].clone();
    absolute.workspace_roots = vec![canonical.join("ws").to_string_lossy().into_owned()];
    config.clients.insert("absolute".into(), absolute);
    let (state, capture) = capture_state(config);
    let (_, tilde_key) = state
        .api_keys
        .create("tilde", Some("caller"))
        .await
        .unwrap();
    let (_, absolute_key) = state
        .api_keys
        .create("absolute", Some("absolute"))
        .await
        .unwrap();
    let app = build_router(state);

    for token in [&tilde_key, &absolute_key] {
        let response = send(
            &app,
            chat("/v1/chat/completions", "fast", false, Some(token)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(capture.take().cwd.as_deref(), canonical.join("ws").to_str());
        let models =
            json_body(send(&app, request("GET", "/v1/models", json!({}), Some(token))).await).await;
        assert!(
            models["data"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == "fast")
        );
    }
    for cwd in [
        format!("{tilde_root}/sub"),
        canonical.join("ws/sub").to_string_lossy().into_owned(),
    ] {
        let response = send(
            &app,
            chat_with_cwd("/v1/chat/completions", &cwd, Some(&tilde_key)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "{cwd}");
        assert_eq!(
            capture.take().cwd.as_deref(),
            canonical.join("ws/sub").to_str()
        );
    }
    for cwd in [
        format!("~/{name}/outside"),
        format!("{tilde_root}/../outside"),
        "~".into(),
    ] {
        let response = send(
            &app,
            chat_with_cwd("/v1/chat/completions", &cwd, Some(&tilde_key)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{cwd}");
    }
    assert!(capture.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn client_roots_limit_only_request_cwd_not_alias_cwd() {
    // v1 と同じく、client の workspace_roots は alias 設定の cwd を制限しない。
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("ws/sub")).unwrap();
    let workspace = root.path().canonicalize().unwrap().join("ws");
    let mut config = config();
    let alias = config.aliases.get_mut("fast").unwrap();
    alias.cwd = Some(workspace.to_string_lossy().into_owned());
    alias.allow_cwd_override = true;
    config
        .clients
        .get_mut("caller")
        .unwrap()
        .workspace_roots
        .clear();
    let (state, capture) = capture_state(config);
    let (_, key) = state
        .api_keys
        .create("empty-roots", Some("caller"))
        .await
        .unwrap();
    let app = build_router(state);

    let models =
        json_body(send(&app, request("GET", "/v1/models", json!({}), Some(&key))).await).await;
    assert!(
        models["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "fast"),
        "{models}"
    );
    let response = send(
        &app,
        chat("/v1/chat/completions", "fast", false, Some(&key)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(capture.take().cwd.as_deref(), workspace.to_str());

    // リクエストで cwd を指定した場合は、従来どおり client の workspace_roots で拒否する。
    let requested = workspace.join("sub").to_string_lossy().into_owned();
    let response = send(
        &app,
        chat_with_cwd("/v1/chat/completions", &requested, Some(&key)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(capture.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn fixed_conversation_key_applies_only_without_request_key() {
    let mut config = config();
    for name in ["fast", "pool"] {
        config.aliases.get_mut(name).unwrap().fixed_conversation_key = Some(format!("{name}-key"));
    }
    let (state, capture) = capture_state(config);
    let app = build_router(state.clone());
    for (model, header, expected, event) in [
        ("fast", None, "fast-key", "created"),
        ("fast", None, "fast-key", "resumed"),
        ("fast", Some(""), "fast-key", "resumed"),
        ("fast", Some("explicit"), "explicit", "created"),
        // combo の候補は、combo を指す alias の固定キーを共有する。
        ("pool", None, "pool-key", "created"),
    ] {
        // combo を指す alias は承認方針を持つので、ストリームで呼ぶ。
        let mut r = chat("/admin/chat/completions", model, model == "pool", None);
        match header {
            Some(value) => {
                r.headers_mut()
                    .insert("x-conversation-key", value.parse().unwrap());
            }
            None => {
                r.headers_mut().remove("x-conversation-key");
            }
        }
        let response = send(&app, r).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-session-event"], event, "{expected}");
        response.into_body().collect().await.unwrap();
        assert!(
            capture
                .take()
                .conversation_key
                .contains(&format!(":{expected}:"))
        );
    }
    for (key, turns) in [("fast-key", 3), ("explicit", 1), ("pool-key", 1)] {
        let detail = state
            .sessions
            .get_session_detail(key, None, None, Some("admin"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.interactions.len(), turns, "{key}");
    }
}

const EXECUTION_ENVIRONMENT_HEADER: &str = "\n\n# Execution environment\n";
const EXECUTION_ENVIRONMENT_INTRO: &str = "You are running inside an isolated sandbox. Apart from system and tool directories, only the paths listed here are visible from the host.";
const EXECUTION_ENVIRONMENT_FOOTER: &str = "- Scratch space: /tmp is writable and is discarded when the turn ends.\n- Everything else on the host filesystem is not visible, and files written outside the paths above are discarded when the turn ends.\n- Network: outbound access is not restricted.";

#[tokio::test]
async fn restricted_data_policy_strips_capabilities_on_host_turns() {
    let files = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let workspace_path = workspace.path().to_string_lossy().into_owned();
    for policy in [
        DataPolicy::NoTraining,
        DataPolicy::TrainingAllowed,
        DataPolicy::Unknown,
    ] {
        for driver in [Driver::Openai, Driver::Claude, Driver::Codex, Driver::Acp] {
            for place in [Placement::Local, Placement::Isolated] {
                let dir = tempfile::tempdir_in(files.path()).unwrap();
                let mut config = config();
                wire_prompt_and_skill(&mut config, dir.path());
                let connection = config.connections.get_mut("local").unwrap();
                connection.data_policy = policy;
                connection.driver = driver;
                config.mcps.insert(
                    "tool".into(),
                    McpServer::Stdio {
                        command: "example-mcp".into(),
                        args: Vec::new(),
                        env: Default::default(),
                    },
                );
                let alias = config.aliases.get_mut("fast").unwrap();
                alias.place = place.clone();
                alias.surface = Surface::Full;
                alias.approval = ApprovalMode::Client;
                alias.mcps = vec!["tool".into()];
                alias.cwd = Some(workspace_path.clone());
                let (state, capture) = capture_state(config);
                let app = build_router(state);
                let allowed = policy == DataPolicy::NoTraining;
                let mut r = chat("/admin/chat/completions", "fast", true, None);
                r.headers_mut()
                    .insert("x-kotoyose-approvals", "1".parse().unwrap());
                let response = send(&app, r).await;
                assert_eq!(response.status(), StatusCode::OK);
                response.into_body().collect().await.unwrap();
                let req = capture.take();
                assert_eq!(req.mcps.contains_key("tool"), allowed);
                assert_eq!(req.cwd.is_some(), allowed);
                assert_eq!(req.approvals.is_some(), allowed);
                assert_eq!(
                    req.approval,
                    kotoyose_domain::approval::TurnApproval::Legacy {
                        surface: if allowed {
                            Surface::Full
                        } else {
                            Surface::Read
                        },
                        approval: if allowed {
                            ApprovalMode::Client
                        } else {
                            ApprovalMode::Auto
                        },
                    }
                );
                assert_eq!(
                    req.isolated,
                    place == Placement::Isolated || (!allowed && driver != Driver::Openai)
                );
                let system = req.system_prompt.as_deref().unwrap();
                let (system, environment) = system
                    .split_once(EXECUTION_ENVIRONMENT_HEADER)
                    .map_or((system, None), |(base, environment)| {
                        (base, Some(environment))
                    });
                let expected_environment = (cfg!(target_os = "linux")
                    && req.isolated
                    && driver != Driver::Openai)
                    .then(|| {
                        let mounts = if allowed {
                            format!("- Working directory (writable): {}\n- Skills (read-only): /run/kotoyose/skills. You may read any file under this directory.", req.cwd.as_deref().unwrap())
                        } else {
                            "- Working directory: none is mounted.".to_owned()
                        };
                        format!("{EXECUTION_ENVIRONMENT_INTRO}\n{mounts}\n{EXECUTION_ENVIRONMENT_FOOTER}")
                    });
                assert_eq!(environment, expected_environment.as_deref());
                if !allowed {
                    assert_eq!(system, "base prompt");
                } else if driver == Driver::Openai {
                    // ファイルを読めない driver は index 指定でも本文を注入する。
                    assert_eq!(
                        system,
                        "base prompt\n\n# Skill: review\n\nskill instructions"
                    );
                } else {
                    assert!(
                        system.starts_with("base prompt\n\n# Skills\n")
                            && system.contains("\n- review: skill instructions — ")
                            && system.ends_with("/review/SKILL.md"),
                        "{system}"
                    );
                }
                let sandboxed = allowed && place == Placement::Isolated && driver != Driver::Openai;
                assert_eq!(
                    system.contains("/run/kotoyose/skills/review/SKILL.md"),
                    sandboxed
                );
                assert_eq!(req.read_only_mounts.len(), usize::from(sandboxed));
                // 明示した cwd は黙って捨てずに拒否する。
                let response = send(
                    &app,
                    chat_with_cwd("/admin/chat/completions", &workspace_path, None),
                )
                .await;
                if !allowed {
                    assert_eq!(response.status(), StatusCode::FORBIDDEN);
                    assert!(capture.0.lock().unwrap().is_empty());
                }
            }
        }
    }
}

#[tokio::test]
async fn host_skills_extend_the_system_prompt() {
    for place in [Placement::Local, Placement::Isolated] {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config();
        wire_prompt_and_skill(&mut config, dir.path());
        config.aliases.get_mut("fast").unwrap().place = place.clone();
        config.aliases.get_mut("fast").unwrap().skills_mode = SkillsMode::Inline;
        let (state, capture) = capture_state(config);
        let app = build_router(state);
        let response = send(&app, chat("/admin/chat/completions", "fast", false, None)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let req = capture.take();
        let mut expected = "base prompt\n\n# Skill: review\n\nskill instructions".to_owned();
        if cfg!(target_os = "linux") && place == Placement::Isolated {
            expected.push_str(&format!(
                "{EXECUTION_ENVIRONMENT_HEADER}{EXECUTION_ENVIRONMENT_INTRO}\n- Working directory: none is mounted.\n- Skills (read-only): /run/kotoyose/skills. You may read any file under this directory.\n{EXECUTION_ENVIRONMENT_FOOTER}"
            ));
        }
        assert_eq!(req.system_prompt.as_deref(), Some(expected.as_str()));
        assert_eq!(
            req.read_only_mounts.len(),
            usize::from(place == Placement::Isolated)
        );
        std::fs::remove_file(dir.path().join("skill/SKILL.md")).unwrap();
        let response = send(&app, chat("/admin/chat/completions", "fast", false, None)).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(capture.0.lock().unwrap().is_empty());
    }
}

/// 既定の index 方式は名前・説明・展開先の SKILL.md だけを渡し、本文は渡さない。
#[tokio::test]
async fn host_index_mode_lists_materialized_skills() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = config();
    wire_prompt_and_skill(&mut config, dir.path());
    std::fs::write(
        dir.path().join("skill/SKILL.md"),
        "---\nname: review\ndescription: Review a change\n---\nlong instructions",
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("skill/references")).unwrap();
    std::fs::write(dir.path().join("skill/references/a.md"), "ref").unwrap();
    for place in [Placement::Local, Placement::Isolated] {
        let mut config = config.clone();
        config.aliases.get_mut("fast").unwrap().place = place.clone();
        let (state, capture) = capture_state(config);
        let cache = state.skill_cache_dir.clone();
        let app = build_router(state);
        for _ in 0..2 {
            let response = send(&app, chat("/admin/chat/completions", "fast", false, None)).await;
            assert_eq!(response.status(), StatusCode::OK);
        }
        let requests: Vec<_> = std::mem::take(&mut *capture.0.lock().unwrap());
        // 同じ内容の turn は同じ展開を再利用する。
        // GC 用の `.gc` 等の管理エントリは数えない。
        let buckets: Vec<_> = std::fs::read_dir(&cache)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.is_dir()
                    && !p
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with('.'))
            })
            .collect();
        assert_eq!(buckets.len(), 1);
        let source = buckets[0].join("review");
        assert_eq!(
            std::fs::read_to_string(source.join("references/a.md")).unwrap(),
            "ref"
        );
        let shown = if place == Placement::Isolated {
            std::path::PathBuf::from("/run/kotoyose/skills/review")
        } else {
            source.clone()
        };
        for req in requests {
            let system = req.system_prompt.as_deref().unwrap();
            let (system, environment) = system
                .split_once(EXECUTION_ENVIRONMENT_HEADER)
                .map_or((system, None), |(base, environment)| {
                    (base, Some(environment))
                });
            assert_eq!(
                environment.is_some(),
                cfg!(target_os = "linux") && place == Placement::Isolated
            );
            assert_eq!(
                Some(system),
                Some(
                    format!(
                        "base prompt\n\n# Skills\nThe following skills are available. Read a skill's SKILL.md before using it; read files under its directory only when needed.\n- review: Review a change — {}",
                        shown.join("SKILL.md").display()
                    )
                    .as_str()
                )
            );
            if place == Placement::Isolated {
                assert_eq!(req.read_only_mounts.len(), 1);
                assert_eq!(req.read_only_mounts[0].source, source);
                assert_eq!(req.read_only_mounts[0].target, shown);
            } else {
                assert!(req.read_only_mounts.is_empty());
            }
        }
    }
}

/// 管理型 (path なし) の prompt / skill はストアから、リンク型はファイルから解決する。
#[tokio::test]
async fn managed_library_content_resolves_for_host_turns() {
    use kotoyose_storage::LibraryKind;
    let dir = tempfile::tempdir().unwrap();
    let mut config = config();
    wire_prompt_and_skill(&mut config, dir.path());
    config
        .prompts
        .insert("managed".into(), PromptFile::default());
    config.skills.insert("tree".into(), SkillDef::default());
    let alias = config.aliases.get_mut("fast").unwrap();
    alias.prompts = vec!["managed".into(), "base".into()];
    alias.skills = vec!["tree".into(), "review".into()];
    alias.skills_mode = SkillsMode::Inline;
    let (state, capture) = capture_state(config);
    state
        .library
        .put(LibraryKind::Prompts, "managed", "", "managed prompt")
        .await
        .unwrap();
    state
        .library
        .put(LibraryKind::Skills, "tree", "SKILL.md", "managed skill")
        .await
        .unwrap();
    // SKILL.md 以外のファイルは注入せず、展開先で読めるようにする。
    state
        .library
        .put(
            LibraryKind::Skills,
            "tree",
            "references/extra.md",
            "not injected",
        )
        .await
        .unwrap();
    let cache = state.skill_cache_dir.clone();
    let app = build_router(state.clone());
    let response = send(&app, chat("/admin/chat/completions", "fast", false, None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let system = capture.take().system_prompt.unwrap();
    let tree_dir = std::fs::read_dir(&cache)
        .unwrap()
        .map(|e| e.unwrap().path().join("tree"))
        .find(|p| p.is_dir())
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(tree_dir.join("references/extra.md")).unwrap(),
        "not injected"
    );
    assert_eq!(
        system,
        format!(
            "managed prompt\n\nbase prompt\n\n# Skill: tree\n\nmanaged skill\n\nFiles referenced by this skill are under {}; read them only when needed.\n\n# Skill: review\n\nskill instructions",
            tree_dir.display()
        )
    );
    // 本文が失われた管理型 (メモリモードの再起動など) は黙って空にせず失敗させる。
    state
        .library
        .delete_all(LibraryKind::Prompts, "managed")
        .await
        .unwrap();
    let response = send(&app, chat("/admin/chat/completions", "fast", false, None)).await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        json_body(response).await["detail"]
            .as_str()
            .unwrap()
            .contains("managed prompt 'managed'")
    );
    assert!(capture.0.lock().unwrap().is_empty());
}

fn mcp_secret_state(
    config: ConfigV2,
    secrets: Option<kotoyose_storage::SecretStore>,
) -> (Arc<AppState>, Arc<Capture>) {
    let capture = Arc::new(Capture::default());
    let drivers: HashMap<String, Arc<dyn AgentDriver>> =
        HashMap::from([("local".into(), capture.clone() as Arc<dyn AgentDriver>)]);
    let state = AppState::with_drivers(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        secrets,
        drivers,
    );
    (state, capture)
}

fn secret_mcp_config() -> ConfigV2 {
    let mut config = config();
    config.mcps.insert(
        "remote".into(),
        serde_json::from_value(json!({"type":"http","url":"https://mcp.invalid","headers":{"Authorization":"secret:mcp-token","X-Partial":"Bearer secret:mcp-token","X-Plain":"plain"}})).unwrap(),
    );
    config.mcps.insert(
        "local".into(),
        serde_json::from_value(
            json!({"type":"stdio","command":"mcp","env":{"API_KEY":"secret:mcp-env"}}),
        )
        .unwrap(),
    );
    config.aliases.get_mut("fast").unwrap().mcps = vec!["remote".into(), "local".into()];
    config
}

/// `secret:NAME` を Secrets から解決して driver へ渡し、解決値を出力から伏せる。
#[tokio::test]
async fn mcp_secret_references_resolve_and_are_redacted() {
    let dir = tempfile::tempdir().unwrap();
    let store = kotoyose_storage::SecretStore::new(dir.path().join("secrets.json"), [7; 32]);
    store
        .set("mcp-token", "resolved-header-value", None)
        .unwrap();
    store.set("mcp-env", "resolved-env-value", None).unwrap();
    let (state, capture) = mcp_secret_state(secret_mcp_config(), Some(store));
    let app = build_router(state);
    let response = send(&app, chat("/admin/chat/completions", "fast", false, None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let req = capture.take();
    match &req.mcps["remote"] {
        McpServer::Http { headers, .. } => {
            assert_eq!(headers["Authorization"], "resolved-header-value");
            // headers の scheme を保って参照を解決する。
            assert_eq!(headers["X-Partial"], "Bearer resolved-header-value");
            assert_eq!(headers["X-Plain"], "plain");
        }
        _ => panic!("unexpected MCP type"),
    }
    match &req.mcps["local"] {
        McpServer::Stdio { env, .. } => assert_eq!(env["API_KEY"], "resolved-env-value"),
        _ => panic!("unexpected MCP type"),
    }
}

/// 解決値が出力に現れたら OutputGuard が伏せる。
#[tokio::test]
async fn resolved_mcp_secrets_are_masked_in_output() {
    struct Echo;
    #[async_trait]
    impl AgentDriver for Echo {
        async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
            let leaked = match &req.mcps["local"] {
                McpServer::Stdio { env, .. } => env["API_KEY"].clone(),
                _ => String::new(),
            };
            let header_token = match &req.mcps["remote"] {
                McpServer::Http { headers, .. } => headers["X-Partial"]
                    .strip_prefix("Bearer ")
                    .unwrap()
                    .to_owned(),
                _ => String::new(),
            };
            Ok(Box::pin(futures_util::stream::iter([
                TurnEvent::TextDelta {
                    text: format!("value={leaked}; header={header_token}"),
                    block: None,
                },
                TurnEvent::Done {
                    runtime_session_id: None,
                    finish_reason: "stop".into(),
                },
            ])))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let store = kotoyose_storage::SecretStore::new(dir.path().join("secrets.json"), [7; 32]);
    store
        .set("mcp-token", "resolved-header-value", None)
        .unwrap();
    store.set("mcp-env", "resolved-env-value", None).unwrap();
    let drivers: HashMap<String, Arc<dyn AgentDriver>> =
        HashMap::from([("local".into(), Arc::new(Echo) as Arc<dyn AgentDriver>)]);
    let state = AppState::with_drivers(
        secret_mcp_config(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        Some(store),
        drivers,
    );
    let response = send(
        &build_router(state),
        chat("/admin/chat/completions", "fast", false, None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await.to_string();
    assert!(!body.contains("resolved-env-value"), "{body}");
    assert!(!body.contains("resolved-header-value"), "{body}");
    assert!(body.contains("[REDACTED]"), "{body}");
}

#[tokio::test]
async fn missing_mcp_secret_fails_the_turn_without_running_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = kotoyose_storage::SecretStore::new(dir.path().join("secrets.json"), [7; 32]);
    store
        .set("mcp-token", "resolved-header-value", None)
        .unwrap();
    for secrets in [Some(store), None] {
        let missing_store = secrets.is_none();
        let (state, capture) = mcp_secret_state(secret_mcp_config(), secrets);
        let response = send(
            &build_router(state),
            chat("/admin/chat/completions", "fast", false, None),
        )
        .await;
        assert!(response.status().is_server_error());
        let detail = json_body(response).await["detail"]
            .as_str()
            .unwrap()
            .to_owned();
        if missing_store {
            assert!(
                detail.contains("secret store is not configured"),
                "{detail}"
            );
        } else {
            assert!(detail.contains("missing secret 'mcp-env'"), "{detail}");
        }
        assert!(!detail.contains("resolved-header-value"));
        assert!(capture.0.lock().unwrap().is_empty());
    }
}

/// 子機には解決済みの本文を送り、MCP は名前だけを送る (Host の秘密値を送らない)。
#[tokio::test]
async fn child_turns_receive_resolved_library_and_mcp_names_only() {
    use kotoyose_storage::LibraryKind;
    let mut c = secret_mcp_config();
    let mut connection = c.connections["local"].clone();
    connection.driver = Driver::Claude;
    connection.auth = AuthConfig::Subscription {
        config_dir: None,
        home: None,
    };
    c.connections.insert("child".into(), connection);
    c.prompts.insert("managed".into(), PromptFile::default());
    c.skills.insert("tree".into(), SkillDef::default());
    c.aliases.insert(
        "remote".into(),
        Alias {
            connection: "child".into(),
            model: "remote-model".into(),
            place: Placement::Child("child".into()),
            prompts: vec!["managed".into()],
            skills: vec!["tree".into()],
            mcps: vec!["remote".into()],
            ..Default::default()
        },
    );
    for supports_folders in [false, true] {
        // Secrets 未設定でも、子機の turn は Host の MCP 秘密値を解決しないため失敗しない。
        let (state, _) = state(c.clone(), false);
        state
            .library
            .put(LibraryKind::Prompts, "managed", "", "managed prompt")
            .await
            .unwrap();
        state
            .library
            .put(LibraryKind::Skills, "tree", "SKILL.md", "managed skill")
            .await
            .unwrap();
        state
            .library
            .put(LibraryKind::Skills, "tree", "references/a.md", "reference")
            .await
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let info = kotoyose_server::child_hub::ChildHelloInfo {
            features: if supports_folders {
                vec![kotoyose_protocol::SKILL_FOLDERS_FEATURE.into()]
            } else {
                Vec::new()
            },
            ..Default::default()
        };
        state
            .child_hub
            .register_child_with_info("child", tx, Some(info));
        let hub = state.child_hub.clone();
        let peer = tokio::spawn(async move {
            let frame = rx.recv().await.unwrap();
            let p = frame.payload.clone();
            hub.handle_incoming_frame(
                "child",
                kotoyose_protocol::Frame {
                    stream: frame.stream,
                    kind: "result".into(),
                    payload: json!({"text":"ok"}),
                },
            )
            .await
            .unwrap();
            p
        });
        let response = send(
            &build_router(state),
            request(
                "POST",
                "/admin/chat/completions",
                json!({"model":"remote","messages":[{"role":"user","content":"hi"}]}),
                None,
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let p = peer.await.unwrap();
        assert_eq!(p["prompts"], json!(["managed prompt"]));
        if supports_folders {
            // 対応する子機にはツリーを送り、子機側で展開させる。
            assert!(p.get("skills").is_none());
            assert_eq!(p["skills_mode"], "index");
            assert_eq!(
                p["skill_folders"],
                json!([{"name":"tree","files":{"SKILL.md":"managed skill","references/a.md":"reference"}}])
            );
        } else {
            // 未対応の子機には従来どおり SKILL.md の本文だけを送る。
            assert_eq!(p["skills"], json!([{"name":"tree","text":"managed skill"}]));
            assert!(p.get("skill_folders").is_none());
            assert!(p.get("skills_mode").is_none());
        }
        assert_eq!(p["preset"]["mcp_refs"], json!(["remote"]));
        assert!(!p.to_string().contains("secret:"));
    }
}

#[tokio::test]
async fn cwd_errors_distinguish_missing_alias_from_request_cwd_denials() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let missing = root.path().join("missing");
    for (cwd, expected_status, detail) in [
        (
            None,
            StatusCode::INTERNAL_SERVER_ERROR,
            "alias working directory does not exist",
        ),
        (
            // 存在しないリクエスト cwd は存在を明かさず、許可ルート外と同じ 403 にする。
            Some(missing.as_path()),
            StatusCode::FORBIDDEN,
            "cwd outside allowed roots",
        ),
        (
            Some(outside.path()),
            StatusCode::FORBIDDEN,
            "permission denied: cwd outside allowed roots",
        ),
    ] {
        let mut config = config();
        let alias = config.aliases.get_mut("fast").unwrap();
        alias.cwd = Some(missing.to_string_lossy().into_owned());
        alias.allow_cwd_override = true;
        alias.cwd_allowed_roots = vec![root.path().to_string_lossy().into_owned()];
        let (state, _) = state(config, false);
        let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
        let response = send(
            &build_router(state),
            request(
                "POST",
                "/v1/chat/completions",
                json!({"model":"fast","cwd":cwd,"messages":[{"role":"user","content":"hi"}]}),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(response.status(), expected_status);
        assert_eq!(json_body(response).await, json!({"detail":detail}));
    }
}

#[tokio::test]
async fn offline_child_returns_503_and_preserves_pool_capacity_failover_policy() {
    for model in ["primary", "pool-win"] {
        let mut config = config();
        config.aliases.get_mut("primary").unwrap().place = Placement::Child("win".into());
        // combo の候補は、場所 win で動かせる接続へ解決される。
        config.connections.insert(
            "win-conn".into(),
            Connection {
                driver: Driver::Openai,
                auth: AuthConfig::LocalLlm {
                    base_url: "http://localhost:9".into(),
                },
                on: Placement::Child("win".into()),
                provider: None,
                data_policy: DataPolicy::NoTraining,
                show_quota: false,
            },
        );
        config.places.insert(
            "win".into(),
            Place {
                on: Machine::Child("win".into()),
                isolation: Default::default(),
                cwd: None,
                roots: Vec::new(),
                description: None,
            },
        );
        config
            .aliases
            .insert("pool-win".into(), combo_alias("pool-combo", "win"));
        config
            .clients
            .get_mut("caller")
            .unwrap()
            .places
            .push(Placement::Child("win".into()));
        let (state, _) = state(config, false);
        let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
        let response = send(
            &build_router(state.clone()),
            chat("/v1/chat/completions", model, true, Some(&token)),
        )
        .await;
        let status = response.status();
        let body = json_body(response).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{model}: {body}");
        assert_eq!(body, json!({"detail":"child 'win' is not connected"}));
        // CapacityExhausted has always stopped pool selection at this candidate.
        assert!(
            state
                .pool_state
                .read()
                .await
                .get("win-conn|openai/ok")
                .is_none()
        );
    }
}

#[path = "chat_and_hub/incremental_events.rs"]
mod incremental_events;
