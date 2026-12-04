use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::{
    Alias, ApprovalMode, AuthConfig, ClientPolicy, ComboCandidate, Compose, ConfigV2, Connection,
    DataPolicy, Driver, Machine, ModelOverride, Place, Placement, Pool, Surface, TurnEvent,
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
use tokio::sync::Notify;
use tower::ServiceExt;

/// 公開スナップショットの漏洩チェックに掛からないよう、秘密に見える値はソース上で分けて書く。
const PRIVATE_TOKEN: &str = concat!("sk-ant-", "private-token");

struct Mock {
    approval: bool,
    dropped: Arc<AtomicBool>,
    first_poll: Arc<Notify>,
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
        assert_ne!(
            req.model, "start-panic",
            "fake driver panicked during startup"
        );
        if req.model == "start-error" {
            return Err(RuntimeError::UnsupportedModel);
        }
        let approval = self.approval;
        let dropped = self.dropped.clone();
        let first_poll = self.first_poll.clone();
        Ok(Box::pin(async_stream::stream! {
            let _guard=Dropped(dropped);
            first_poll.notify_one();
            if req.model == "limited" {
                yield TurnEvent::ThinkingDelta {text:"failed candidate prefix".into()};
                yield TurnEvent::Error {code:"rate_limited".into(),message:"busy".into(),retryable:true};
                return;
            }
            if req.model == "first-hang" { tokio::time::sleep(Duration::from_secs(5)).await; }
            if approval {
                let (event,pending)=req.approvals.as_ref().expect("approvals enabled").request("tool","Permission","read").unwrap();
                yield event;
                assert_eq!(pending.wait().await.unwrap(),kotoyose_domain::ApprovalDecision::AllowOnce);
            }
            if req.model == "tool-text" {
                yield TurnEvent::TextDelta {text:"Here is the then report the result to you.".into(), block: Some("m:0".into())};
                yield TurnEvent::ToolCall {id:"t".into(),name:"Read".into(),kind:"read".into(),title:"read".into(),status:"in_progress".into(),input:None};
                yield TurnEvent::TextDelta {text:"and after the tool.".into(), block: Some("m:1".into())};
                std::future::pending::<()>().await;
            }
            yield TurnEvent::ToolCall {id:"internal".into(),name:"Read".into(),kind:"read".into(),title:"read".into(),status:"completed".into(),input:Some(json!({"token":PRIVATE_TOKEN}))};
            assert_ne!(req.model, "panic", "fake driver panicked after first event");
            yield TurnEvent::TextDelta {text:"hello".into(), block: Some("first".into()) };
            if req.model == "blocks" {
                yield TurnEvent::TextDelta {text:" world".into(), block: Some("first".into()) };
                yield TurnEvent::TextDelta {text:"Next message.".into(), block: Some("second".into()) };
            }
            if req.model=="ok" { tokio::time::sleep(Duration::from_millis(100)).await; }
            if req.model=="hang" { std::future::pending::<()>().await; }
            yield TurnEvent::Usage {prompt_tokens:3,completion_tokens:2,cache_read_tokens:0,input_includes_cache: false,cache_read_unknown: false,cache_write_tokens:0,cost_usd:None,context_tokens:None,context_window:None};
            yield TurnEvent::Done {runtime_session_id:Some("native-id".into()),finish_reason:"stop".into()};
        }))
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
    for (name, model) in [
        ("fast", "ok"),
        ("blocks", "blocks"),
        ("hang", "hang"),
        ("tool-text", "tool-text"),
        ("panic", "panic"),
        ("limited", "limited"),
        ("first-hang", "first-hang"),
        ("start-error", "start-error"),
        ("start-panic", "start-panic"),
    ] {
        c.aliases.insert(
            name.into(),
            Alias {
                connection: "local".into(),
                model: model.into(),
                ..Default::default()
            },
        );
    }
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
/// `name` の alias が、`models` (`openai/<model>`) を順に試す combo を指すようにする。
fn with_combo(config: &mut ConfigV2, name: &str, models: &[&str], cooldown: Option<u64>) {
    for model in models {
        config.models.entry(format!("openai/{model}")).or_default();
    }
    config.places.entry("host".into()).or_insert_with(|| Place {
        on: Machine::Host,
        isolation: Default::default(),
        cwd: None,
        roots: Vec::new(),
        description: None,
    });
    config.pools.insert(
        format!("{name}-combo"),
        Pool {
            candidates: models
                .iter()
                .map(|model| ComboCandidate {
                    model: format!("openai/{model}"),
                    effort: None,
                })
                .collect(),
            cooldown_seconds: cooldown,
            ..Default::default()
        },
    );
    config.aliases.insert(
        name.into(),
        Alias {
            compose: Some(Compose {
                model: format!("{name}-combo"),
                effort: None,
                toolset: None,
                place: "host".into(),
                approval: None,
            }),
            ..Default::default()
        },
    );
}

fn state(config: ConfigV2, approval: bool) -> (Arc<AppState>, Arc<AtomicBool>) {
    state_with_signal(config, approval, Arc::new(Notify::new()))
}

fn state_with_signal(
    config: ConfigV2,
    approval: bool,
    first_poll: Arc<Notify>,
) -> (Arc<AppState>, Arc<AtomicBool>) {
    let dropped = Arc::new(AtomicBool::new(false));
    let drivers: HashMap<String, Arc<dyn AgentDriver>> = HashMap::from([(
        "local".into(),
        Arc::new(Mock {
            approval,
            dropped: dropped.clone(),
            first_poll,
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

fn detached(model: &str) -> Request<Body> {
    let mut request = chat("/admin/chat/completions", model, true, None);
    request
        .headers_mut()
        .insert("x-kotoyose-detach", "1".parse().unwrap());
    request
        .headers_mut()
        .insert("x-kotoyose-events", "1".parse().unwrap());
    request
}

fn turn_id(response: &axum::response::Response) -> String {
    assert_eq!(response.status(), StatusCode::OK);
    response.headers()["x-kotoyose-turn-id"]
        .to_str()
        .unwrap()
        .into()
}

async fn attach(app: &Router, id: &str, after: i64) -> String {
    let response = send(
        app,
        request(
            "GET",
            &format!("/admin/chat/turns/{id}/events?after_seq={after}"),
            json!({}),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    String::from_utf8(
        tokio::time::timeout(Duration::from_secs(5), response.into_body().collect())
            .await
            .unwrap()
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap()
}

async fn interaction_status(state: &AppState) -> String {
    state
        .sessions
        .get_session_detail("conversation", None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap()
        .interactions[0]
        .status
        .clone()
}

#[tokio::test]
async fn detached_turn_survives_client_drop() {
    let (state, _) = state(config(), false);
    let app = build_router(state.clone());
    let response = send(&app, detached("fast")).await;
    let id = turn_id(&response);
    let mut body = response.into_body();
    for _ in 0..2 {
        body.frame().await.unwrap().unwrap();
    }
    drop(body);
    assert!(attach(&app, &id, 1).await.contains("data: [DONE]"));
    assert_eq!(interaction_status(&state).await, "completed");
}

#[tokio::test]
async fn attach_replays_from_seq() {
    let (state, _) = state(config(), false);
    let app = build_router(state);
    let response = send(&app, detached("fast")).await;
    let replay = attach(&app, &turn_id(&response), 1).await;
    let ids: Vec<i64> = replay
        .trim_end()
        .split("\n\n")
        .map(|frame| {
            frame
                .lines()
                .find_map(|line| line.strip_prefix("id: "))
                .unwrap()
                .parse()
                .unwrap()
        })
        .collect();
    assert_eq!(ids.first(), Some(&2));
    assert!(ids.windows(2).all(|pair| pair[1] == pair[0] + 1));
    assert!(replay.contains("data: [DONE]"));
}

#[tokio::test]
async fn second_turn_same_conversation_conflicts() {
    let (state, _) = state(config(), false);
    let app = build_router(state);
    let first = send(&app, detached("hang")).await;
    let _ = turn_id(&first);
    let second = send(&app, detached("fast")).await;
    assert_eq!(second.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(second).await["error"]["code"], "turn_in_progress");
}

#[tokio::test]
async fn cancel_stops_detached_turn() {
    let (state, dropped) = state(config(), false);
    let app = build_router(state.clone());
    let response = send(&app, detached("hang")).await;
    let id = turn_id(&response);
    let mut body = response.into_body();
    for _ in 0..3 {
        body.frame().await.unwrap().unwrap();
    }
    let before_stop = chrono::Utc::now();
    let response = send(
        &app,
        request(
            "POST",
            &format!("/admin/chat/turns/{id}/cancel"),
            json!({}),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(json_body(response).await["cancelled"], true);
    let after_stop = chrono::Utc::now();
    assert!(attach(&app, &id, -1).await.contains("[DONE]"));
    assert!(dropped.load(Ordering::SeqCst));
    let row = state
        .sessions
        .get_session_detail("conversation", None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap()
        .interactions
        .remove(0);
    assert_eq!(row.status, "failed");
    assert!((before_stop..=after_stop).contains(&row.completed_at.unwrap()));
}

#[tokio::test]
async fn turn_started_frame_first() {
    let (state, _) = state(config(), false);
    let app = build_router(state.clone());
    let response = send(&app, detached("fast")).await;
    let id = turn_id(&response);
    let first = response
        .into_body()
        .frame()
        .await
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap();
    let first = std::str::from_utf8(&first).unwrap();
    assert!(first.starts_with("id: 0\n"));
    let payload: Value = serde_json::from_str(
        first
            .lines()
            .find_map(|l| l.strip_prefix("data: "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(payload["kind"], "turn_started");
    assert_eq!(payload["turn_id"], id);
    assert_eq!(payload["conversation_key"], "conversation");
    assert!(payload["interaction_id"].is_i64());
    assert_eq!(payload["context_breakdown"]["mcp_servers"], json!([]));
    let row = state
        .sessions
        .find_by_id(payload["interaction_id"].as_i64().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.metadata["context_breakdown"],
        payload["context_breakdown"]
    );
}

#[tokio::test]
async fn secret_in_tool_input_redacted_in_replay_and_storage() {
    let (state, _) = state(config(), false);
    let app = build_router(state.clone());
    let response = send(&app, detached("fast")).await;
    let replay = attach(&app, &turn_id(&response), -1).await;
    assert!(replay.contains("[REDACTED]"));
    assert!(!replay.contains(PRIVATE_TOKEN));
    let listing =
        json_body(send(&app, request("GET", "/admin/chat/turns", json!({}), None)).await).await;
    let id = listing["turns"][0]["interaction_id"].as_i64().unwrap();
    let events = state.sessions.list_events(id).await.unwrap();
    let stored = serde_json::to_string(&events).unwrap();
    assert!(stored.contains("[REDACTED]"));
    assert!(!stored.contains(PRIVATE_TOKEN));
}

#[tokio::test]
async fn non_detached_v1_behaviour_unchanged() {
    let (state, dropped) = state(config(), false);
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    let app = build_router(state.clone());
    state
        .sessions
        .patch_session_settings(
            "conversation",
            &kotoyose_storage::SessionSettingsPatch {
                reasoning_effort: Some(Some("low".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut request = chat("/v1/chat/completions", "hang", true, Some(&token));
    request
        .headers_mut()
        .insert("x-kotoyose-detach", "1".parse().unwrap());
    *request.body_mut() = Body::from(
        json!({
            "model":"hang", "stream":true, "reasoning_effort":"high",
            "messages":[{"role":"user","content":"hi"}]
        })
        .to_string(),
    );
    let response = send(&app, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key("x-kotoyose-turn-id"));
    let mut body = response.into_body();
    let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(frame.starts_with(b"data: "));
    drop(body);
    tokio::task::yield_now().await;
    assert!(dropped.load(Ordering::SeqCst));
    assert_eq!(
        state
            .sessions
            .get_session_settings("conversation")
            .await
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("low")
    );
}

#[tokio::test]
async fn list_tracks_approval_and_completed_turn() {
    let mut config = config();
    config.aliases.get_mut("fast").unwrap().approval = ApprovalMode::Client;
    let (state, _) = state(config, true);
    let app = build_router(state);
    let mut start = detached("fast");
    start
        .headers_mut()
        .insert("x-kotoyose-approvals", "1".parse().unwrap());
    let response = send(&app, start).await;
    let id = turn_id(&response);
    let mut body = response.into_body();
    for _ in 0..3 {
        body.frame().await.unwrap().unwrap();
    }
    let list = || request("GET", "/admin/chat/turns", json!({}), None);
    let listing = json_body(send(&app, list()).await).await;
    let pending = &listing["turns"][0];
    assert_eq!(pending["turn_id"], id);
    assert_eq!(pending["status"], "awaiting_approval");
    let sessions = || request("GET", "/admin/sessions", json!({}), None);
    let rows = json_body(send(&app, sessions()).await).await;
    assert_eq!(rows["items"][0]["is_active"], true);
    assert_eq!(rows["items"][0]["live_status"], "awaiting_approval");
    // run_target が先頭に入るので、承認要求は 3 番目のイベントになる。
    assert_eq!(pending["last_seq"], 3);
    assert_eq!(pending["pending_approvals"][0]["tool_call_id"], "tool");
    let approval_id = pending["pending_approvals"][0]["request_id"]
        .as_str()
        .unwrap();
    let resolution = send(
        &app,
        request(
            "POST",
            &format!("/admin/chat/approvals/{approval_id}"),
            json!({"decision":"allow_once"}),
            None,
        ),
    )
    .await;
    assert_eq!(resolution.status(), StatusCode::OK);
    let replay = attach(&app, &id, 2).await;
    let listing = json_body(send(&app, list()).await).await;
    let completed = &listing["turns"][0];
    assert_eq!(completed["status"], "completed");
    let rows = json_body(send(&app, sessions()).await).await;
    assert_eq!(rows["items"][0]["is_active"], false);
    assert_eq!(rows["items"][0]["live_status"], Value::Null);
    assert_eq!(completed["pending_approvals"], json!([]));
    let terminal = completed["last_seq"].as_i64().unwrap();
    assert!(replay.contains(&format!("id: {}\ndata: [DONE]", terminal + 1)));
    assert_eq!(
        attach(&app, &id, terminal).await,
        format!("id: {}\ndata: [DONE]\n\n", terminal + 1)
    );
}

#[tokio::test]
async fn cancel_requires_csrf_and_releases_conversation() {
    let (state, _) = state(config(), false);
    let app = build_router(state);
    let first = send(&app, detached("hang")).await;
    let id = turn_id(&first);
    let path = format!("/admin/chat/turns/{id}/cancel");
    let mut unauthorized = request("POST", &path, json!({}), None);
    unauthorized.headers_mut().remove("x-kotoyose-admin");
    assert_eq!(
        send(&app, unauthorized).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(&app, request("POST", &path, json!({}), None))
            .await
            .status(),
        StatusCode::ACCEPTED
    );
    assert!(attach(&app, &id, -1).await.contains("cancelled"));
    assert_ne!(turn_id(&send(&app, detached("fast")).await), id);
    assert_eq!(
        send(
            &app,
            request("GET", "/admin/chat/turns/unknown/events", json!({}), None)
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn panicking_detached_driver_finishes_subscriptions_and_releases_lock() {
    let (state, _) = state(config(), false);
    let app = build_router(state.clone());
    let response = send(&app, detached("panic")).await;
    let id = turn_id(&response);
    let original = tokio::time::timeout(Duration::from_secs(2), response.into_body().collect())
        .await
        .unwrap()
        .unwrap()
        .to_bytes();
    let original = std::str::from_utf8(&original).unwrap();
    assert!(original.contains("\"code\":\"internal\""));
    assert!(original.contains("data: [DONE]"));
    assert_eq!(attach(&app, &id, -1).await, original);
    let listing =
        json_body(send(&app, request("GET", "/admin/chat/turns", json!({}), None)).await).await;
    assert_eq!(listing["turns"][0]["status"], "failed");
    let row = state
        .sessions
        .find_by_id(listing["turns"][0]["interaction_id"].as_i64().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.error_message.as_deref(), Some("turn execution failed"));
    let replacement = send(&app, detached("fast")).await;
    assert_ne!(turn_id(&replacement), id);
}

#[tokio::test]
async fn detached_pool_retries_first_event_error_and_records_cooldown() {
    let mut config = config();
    with_combo(&mut config, "pool", &["limited", "ok"], Some(90));
    let (state, _) = state(config, false);
    let app = build_router(state.clone());
    let response = send(&app, detached("pool")).await;
    assert!(!response.headers().contains_key("x-resolved-model"));
    let id = turn_id(&response);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = std::str::from_utf8(&body).unwrap();
    let frames: Vec<Value> = body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter(|data| *data != "[DONE]")
        .map(|data| serde_json::from_str(data).unwrap())
        .collect();
    assert_eq!(frames[0]["requested"], "pool");
    let listing =
        json_body(send(&app, request("GET", "/admin/chat/turns", json!({}), None)).await).await;
    assert_eq!(listing["turns"][0]["requested_pool"], "pool");
    assert!(frames[0].get("context_breakdown").is_none());
    assert_eq!(frames[1]["model"], "pool");
    let chunks: Vec<_> = frames[2..]
        .iter()
        .filter(|frame| frame["object"] == "chat.completion.chunk")
        .collect();
    assert!(!chunks.is_empty());
    assert!(
        chunks
            .iter()
            .all(|chunk| chunk["model"] == "adhoc:openai/ok/-/host")
    );
    let listing =
        json_body(send(&app, request("GET", "/admin/chat/turns", json!({}), None)).await).await;
    assert_eq!(
        listing["turns"][0]["resolved_model"],
        "adhoc:openai/ok/-/host"
    );
    let replay = attach(&app, &id, 1).await;
    assert!(replay.contains("id: 2\nevent: kotoyose"));
    assert!(replay.contains(r#""model":"adhoc:openai/ok/-/host""#));
    // 実行する候補が決まった時点の run_target は 1 回だけで、付け直しでも再生される。
    assert_eq!(replay.matches(r#""kind":"run_target""#).count(), 1);
    assert!(replay.contains(r#""model_ref":"openai/ok""#));
    assert!(replay.contains(r#""combo":"pool-combo""#));
    assert!(replay.contains("tool_call"));
    assert!(!replay.contains("failed candidate prefix"));
    assert!(!replay.contains("rate_limited"));
    assert!(replay.contains("data: [DONE]"));
    let detail = state
        .sessions
        .get_session_detail("conversation", None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.interactions[0].model, "adhoc:openai/ok/-/host");
    assert_eq!(interaction_status(&state).await, "completed");
    assert!(
        state.pool_state.read().await["local|openai/limited"]
            .cooldown_until
            .unwrap()
            > chrono::Utc::now()
    );
}

#[tokio::test]
async fn detached_start_and_pool_failures_are_terminal_events() {
    for (model, code) in [
        ("start-error", "unsupported_model"),
        ("start-panic", "internal"),
        ("exhausted", "rate_limited"),
    ] {
        let mut config = config();
        with_combo(&mut config, "exhausted", &["limited"], None);
        let (state, _) = state(config, false);
        let app = build_router(state.clone());
        let id = turn_id(&send(&app, detached(model)).await);
        let replay = attach(&app, &id, -1).await;
        assert_eq!(replay.matches(&format!(r#""code":"{code}""#)).count(), 1);
        assert!(!replay.contains("failed candidate prefix"));
        assert!(replay.ends_with("data: [DONE]\n\n"));
        assert_eq!(interaction_status(&state).await, "failed");
        if model == "exhausted" {
            let detail = state
                .sessions
                .get_session_detail("conversation", None, None, Some("admin"))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(detail.interactions[0].provider, None);
            assert_eq!(detail.interactions[0].model, "exhausted");
        }

        assert_ne!(turn_id(&send(&app, detached("fast")).await), id);
    }
}

#[tokio::test]
async fn detached_pool_skips_cooled_candidate_before_validation() {
    for members in [vec!["limited", "ok"], vec!["limited"]] {
        let all_cooled = members.len() == 1;
        let mut config = config();
        // 禁止された cwd を持つ候補は準備まで進むと 403 になる。
        let mut restricted = config.connections["local"].clone();
        restricted.data_policy = DataPolicy::TrainingAllowed;
        config.connections.insert("restricted".into(), restricted);
        let project = tempfile::tempdir().unwrap();
        with_combo(&mut config, "pool", &members, None);
        // 同じ provider の接続が 2 つあるので、モデルごとに接続を決める。
        for (model, connection) in [("openai/limited", "restricted"), ("openai/ok", "local")] {
            config.models.insert(
                model.into(),
                ModelOverride {
                    connections: vec![connection.into()],
                    ..ModelOverride::default()
                },
            );
        }
        let host = config.places.get_mut("host").unwrap();
        host.cwd = Some(project.path().to_string_lossy().into());
        host.roots = vec![project.path().to_string_lossy().into()];
        let (state, _) = state(config, false);
        state
            .pool_state
            .write()
            .await
            .entry("restricted|openai/limited".into())
            .or_default()
            .cooldown_until = Some(chrono::Utc::now() + chrono::Duration::minutes(1));
        let app = build_router(state.clone());
        let mut request = detached("pool");
        let mut body: Value = serde_json::from_slice(
            &std::mem::take(request.body_mut())
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        body["cwd"] = json!(project.path());
        *request.body_mut() = Body::from(body.to_string());
        let id = turn_id(&send(&app, request).await);
        let replay = attach(&app, &id, -1).await;
        assert!(!replay.contains("context_breakdown"));
        let detail = state
            .sessions
            .get_session_detail("conversation", None, None, Some("admin"))
            .await
            .unwrap()
            .unwrap();
        if all_cooled {
            assert!(replay.contains("service_unavailable"));
            assert_eq!(detail.interactions[0].provider, None);
        } else {
            assert!(replay.contains(r#""model":"adhoc:openai/ok/-/host""#));
        }
    }
}

#[tokio::test]
async fn detached_preparation_failure_omits_context_breakdown() {
    let mut config = config();
    let root = tempfile::tempdir().unwrap();
    config.aliases.get_mut("fast").unwrap().cwd =
        Some(root.path().join("missing").to_string_lossy().into());
    let (state, _) = state(config, false);
    let app = build_router(state.clone());
    let id = turn_id(&send(&app, detached("fast")).await);
    let replay = attach(&app, &id, -1).await;
    assert!(!replay.contains("context_breakdown"));
    assert!(replay.contains(r#""code":"internal""#));
    assert_eq!(interaction_status(&state).await, "failed");
}

#[tokio::test]
async fn detached_turn_is_listed_and_cancellable_before_first_event() {
    let first_poll = Arc::new(Notify::new());
    let (state, dropped) = state_with_signal(config(), false, first_poll.clone());
    let app = build_router(state.clone());
    let (id, mut body) = tokio::time::timeout(Duration::from_secs(1), async {
        let response = send(&app, detached("first-hang")).await;
        let id = turn_id(&response);
        let mut body = response.into_body();
        let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert!(
            String::from_utf8(frame.to_vec())
                .unwrap()
                .contains("turn_started")
        );
        let listing =
            json_body(send(&app, request("GET", "/admin/chat/turns", json!({}), None)).await).await;
        assert_eq!(listing["turns"][0]["turn_id"], id);
        assert_eq!(listing["turns"][0]["status"], "running");
        assert!(listing["turns"][0].get("resolved_model").is_none());
        first_poll.notified().await;
        (id, body)
    })
    .await
    .expect("turn registered before the first driver event");
    tokio::time::timeout(Duration::from_secs(1), async {
        let response = send(
            &app,
            request(
                "POST",
                &format!("/admin/chat/turns/{id}/cancel"),
                json!({}),
                None,
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert_eq!(json_body(response).await["cancelled"], true);
        let tail = std::mem::take(&mut body)
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let tail = std::str::from_utf8(&tail).unwrap();
        assert!(tail.contains(r#""code":"cancelled""#));
        assert!(tail.ends_with("data: [DONE]\n\n"));
    })
    .await
    .expect("preflight cancelled promptly");
    assert!(dropped.load(Ordering::SeqCst));
    assert_eq!(interaction_status(&state).await, "failed");
    assert_ne!(turn_id(&send(&app, detached("fast")).await), id);
}

#[tokio::test]
async fn detached_alias_times_out_before_first_event() {
    let mut config = config();
    config
        .aliases
        .get_mut("first-hang")
        .unwrap()
        .timeout_seconds = Some(1);
    let (state, _) = state(config, false);
    let app = build_router(state.clone());
    let response = tokio::time::timeout(Duration::from_secs(3), send(&app, detached("first-hang")))
        .await
        .unwrap();
    let replay = attach(&app, &turn_id(&response), -1).await;
    assert!(replay.contains(r#""code":"timeout""#));
    assert!(replay.ends_with("data: [DONE]\n\n"));
    assert_eq!(interaction_status(&state).await, "failed");
    turn_id(&send(&app, detached("fast")).await);
}

#[tokio::test]
async fn settings_saved_from_console_turn() {
    let mut config = config();
    let alias = config.aliases.get_mut("fast").unwrap();
    alias.allow_cwd_override = true;
    alias.cwd_allowed_roots = vec!["/tmp".into()];
    let (state, _) = state(config, false);
    let app = build_router(state);
    let mut turn = chat("/admin/chat/completions", "fast", true, None);
    *turn.body_mut() = Body::from(
        json!({
            "model":"fast", "stream":true, "reasoning_effort":"high", "cwd":"/tmp",
            "messages":[{"role":"user","content":"hi"}]
        })
        .to_string(),
    );
    let response = send(&app, turn).await;
    assert_eq!(response.status(), StatusCode::OK);
    response.into_body().collect().await.unwrap();
    let detail = send(
        &app,
        request("GET", "/admin/sessions/conversation", Value::Null, None),
    )
    .await;
    let settings = json_body(detail).await["settings"].clone();
    assert_eq!(settings["cwd"], "/tmp");
    assert_eq!(settings["reasoning_effort"], "high");
}

#[tokio::test]
async fn detached_text_block_marker_replays_after_previous_block_cursor() {
    for (model, count) in [("fast", 0), ("blocks", 1)] {
        let (state, _) = state(config(), false);
        let app = build_router(state.clone());
        let response = send(&app, detached(model)).await;
        let id = turn_id(&response);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let sse = std::str::from_utf8(&bytes).unwrap();
        assert_eq!(sse.matches("text_block_start").count(), count);
        assert_eq!(attach(&app, &id, -1).await, sse);
        if count == 1 {
            let (before, after) = sse.split_once("text_block_start").unwrap();
            let content = |frames: &str| -> String {
                frames
                    .lines()
                    .filter_map(|line| line.strip_prefix("data: "))
                    .filter_map(|data| serde_json::from_str::<Value>(data).ok())
                    .filter_map(|frame| {
                        frame["choices"][0]["delta"]["content"]
                            .as_str()
                            .map(str::to_owned)
                    })
                    .collect()
            };
            assert_eq!(content(before), "hello world");
            assert_eq!(content(after), "Next message.");
            let detail = state
                .sessions
                .get_session_detail("conversation", None, None, Some("admin"))
                .await
                .unwrap()
                .unwrap();
            let blocks: Vec<_> = state
                .sessions
                .list_events(detail.interactions[0].id)
                .await
                .unwrap()
                .into_iter()
                .filter(|row| row.kind == "text_delta")
                .map(|row| row.payload.unwrap()["block"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(blocks.first().map(String::as_str), Some("first"));
            assert_eq!(blocks.last().map(String::as_str), Some("second"));
            let cursor: i64 = before
                .lines()
                .filter_map(|line| line.strip_prefix("id: "))
                .next_back()
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(
                attach(&app, &id, cursor)
                    .await
                    .matches("text_block_start")
                    .count(),
                1
            );
        }
    }
}

#[tokio::test]
async fn stopped_turn_lists_error_code_and_deleting_conversation_drops_its_turns() {
    let (state, _) = state(config(), false);
    let app = build_router(state);
    let response = send(&app, detached("hang")).await;
    let id = turn_id(&response);
    let turns = || request("GET", "/admin/chat/turns", json!({}), None);
    let cancel = request(
        "POST",
        &format!("/admin/chat/turns/{id}/cancel"),
        json!({}),
        None,
    );
    assert_eq!(send(&app, cancel).await.status(), StatusCode::ACCEPTED);
    assert!(attach(&app, &id, -1).await.contains("cancelled"));
    let listed = json_body(send(&app, turns()).await).await;
    assert_eq!(listed["turns"][0]["status"], "failed");
    assert_eq!(listed["turns"][0]["error_code"], "cancelled");
    let deleted = send(
        &app,
        request("DELETE", "/admin/sessions/conversation", json!({}), None),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let listed = json_body(send(&app, turns()).await).await;
    assert_eq!(listed["turns"], json!([]));
}

#[tokio::test]
async fn cancel_after_tool_keeps_text_before_it_in_replay_and_storage() {
    let (state, _) = state(config(), false);
    let app = build_router(state.clone());
    let response = send(&app, detached("tool-text")).await;
    let id = turn_id(&response);
    let mut body = response.into_body();
    let mut seen = String::new();
    while !seen.contains("tool_call") || !seen.contains("\"and") {
        let frame = body.frame().await.unwrap().unwrap();
        seen.push_str(&String::from_utf8_lossy(frame.data_ref().unwrap()));
    }
    let cancel = request(
        "POST",
        &format!("/admin/chat/turns/{id}/cancel"),
        json!({}),
        None,
    );
    assert_eq!(send(&app, cancel).await.status(), StatusCode::ACCEPTED);
    let replay = attach(&app, &id, -1).await;
    let text = "Here is the then report the result to you.";
    let tool = replay.find("tool_call").unwrap();
    let mut joined = String::new();
    for line in replay[..tool]
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
    {
        if let Ok(v) = serde_json::from_str::<Value>(line)
            && let Some(t) = v["choices"][0]["delta"]["content"].as_str()
        {
            joined.push_str(t);
        }
    }
    assert_eq!(joined, text);
    assert!(replay.contains("cancelled"));
    let listed =
        json_body(send(&app, request("GET", "/admin/chat/turns", json!({}), None)).await).await;
    let interaction = listed["turns"][0]["interaction_id"].as_i64().unwrap();
    let events = json_body(
        send(
            &app,
            request(
                "GET",
                &format!("/admin/interactions/{interaction}/events"),
                json!({}),
                None,
            ),
        )
        .await,
    )
    .await;
    let stored: Vec<_> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["kind"].as_str().unwrap(),
                e["payload"]["text"].as_str().unwrap_or(""),
            )
        })
        .collect();
    let tool = stored
        .iter()
        .position(|(kind, _)| *kind == "tool_call")
        .unwrap();
    let before: String = stored[..tool].iter().map(|(_, t)| *t).collect();
    let after: String = stored[tool..].iter().map(|(_, t)| *t).collect();
    assert_eq!(before, text);
    // キャンセル時にガードが保留していた末尾も保存される。
    assert_eq!(after, "and after the tool.");
    assert_eq!(stored.last().unwrap().0, "error");
}
