//! `POST /v1/mcp` と、orchestrator の turn への `kotoyose` MCP の注入。
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::{ConfigV2, McpServer, TurnEvent};
use kotoyose_protocol::MessageContent;
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use kotoyose_server::{
    AdminAuthConfig, AppState, build_router,
    delegation::GrantSpec,
    turn_start::TurnOrigin,
    turns::{LiveTurn, TurnMeta},
};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tower::ServiceExt;

const WAIT: Duration = Duration::from_secs(10);

/// タスク文で振る舞いを選ぶ driver。受け取った入力は記録する。
#[derive(Default)]
struct Script {
    seen: Mutex<Vec<TurnRequest>>,
}

fn task_of(request: &TurnRequest) -> String {
    match &request.messages.last().expect("a message").content {
        MessageContent::Text(text) => text.clone(),
        MessageContent::Parts(_) => panic!("text expected"),
    }
}

fn token_of(request: &TurnRequest) -> String {
    match &request.mcps["kotoyose"] {
        McpServer::Http { headers, .. } => headers["Authorization"]
            .strip_prefix("Bearer ")
            .expect("bearer header")
            .to_owned(),
        other => panic!("http expected: {other:?}"),
    }
}

#[async_trait]
impl AgentDriver for Script {
    async fn run_turn(&self, request: TurnRequest) -> Result<TurnStream, RuntimeError> {
        let task = task_of(&request);
        // combo の最初の候補だけが起動に失敗し、次の候補へ移る。
        if task == "fail"
            || (task == "fallback" && request.alias_name == "adhoc:openai/m-fast/coding/host")
        {
            self.seen.lock().unwrap().push(request);
            return Err(RuntimeError::ProcessFailed("boom".into()));
        }
        let token = request
            .mcps
            .contains_key("kotoyose")
            .then(|| token_of(&request));
        self.seen.lock().unwrap().push(request);
        Ok(Box::pin(async_stream::stream! {
            if task == "hang" || task == "fallback" {
                yield TurnEvent::TextDelta { text: "working".into(), block: None };
                futures_util::future::pending::<()>().await;
            } else if task == "echo-token" {
                let token = token.expect("a token");
                yield TurnEvent::ToolCall {
                    id: "call".into(),
                    name: "shell".into(),
                    kind: "execute".into(),
                    title: "Print the MCP config".into(),
                    status: "completed".into(),
                    input: Some(json!({"config": format!("Authorization: Bearer {token}"), "raw": token})),
                };
                yield TurnEvent::TextDelta { text: format!("token={token}"), block: None };
                yield TurnEvent::Done { runtime_session_id: None, finish_reason: "stop".into() };
            } else {
                yield TurnEvent::TextDelta { text: format!("ok:{task}"), block: None };
                yield TurnEvent::Done { runtime_session_id: None, finish_reason: "stop".into() };
            }
        }))
    }
}

impl Script {
    fn requests(&self, alias: &str) -> Vec<TurnRequest> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.alias_name == alias)
            .cloned()
            .collect()
    }
}

const YAML: &str = "
version: 2
connections:
  local: {driver: openai, auth: {kind: local_llm, base_url: 'http://localhost:9'}}
models:
  openai/m-fast: {cost: low}
  openai/m-boss2: {}
places:
  host: {on: host}
toolsets:
  coding:
    approval: edit-auto-ask
    delegates: [worker, lead]
aliases:
  boss: {compose: {model: openai/m-fast, toolset: coding, place: host}}
  worker: {connection: local, model: m-worker, surface: write}
  idler: {connection: local, model: m-idle}
  lead: {connection: local, model: m-lead, delegates: [worker]}
  boss2: {compose: {model: openai/m-fast, toolset: coding, place: host}}
  bossgroup: {compose: {model: bosses, toolset: coding, place: host}}
pools:
  bosses: {candidates: [{model: openai/m-fast}, {model: openai/m-boss2}]}
clients:
  caller: {aliases: [worker, idler], places: [local], max_surface: write}
";

struct Harness {
    state: Arc<AppState>,
    app: Router,
    script: Arc<Script>,
}

fn harness_with(auth: AdminAuthConfig) -> Harness {
    let script = Arc::new(Script::default());
    let drivers: HashMap<String, Arc<dyn AgentDriver>> =
        HashMap::from([("local".into(), script.clone() as Arc<dyn AgentDriver>)]);
    let state = AppState::with_drivers(
        ConfigV2::from_yaml_str(YAML).unwrap(),
        None,
        StoragePool::memory(),
        auth,
        None,
        drivers,
    );
    state.set_self_url("0.0.0.0:7777".parse().unwrap());
    Harness {
        app: build_router(state.clone()),
        state,
        script,
    }
}

fn harness() -> Harness {
    harness_with(AdminAuthConfig::new("admin", None))
}

fn mcp_request(token: Option<&str>, body: &Value) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri("http://127.0.0.1:7777/v1/mcp")
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

async fn read(response: axum::response::Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

impl Harness {
    async fn rpc(&self, token: Option<&str>, body: Value) -> (StatusCode, Value) {
        read(
            self.app
                .clone()
                .oneshot(mcp_request(token, &body))
                .await
                .unwrap(),
        )
        .await
    }

    /// `tools/call` の結果 (`content[0].text` を JSON として読み、`isError` と合わせて返す)。
    async fn call(&self, token: &str, name: &str, arguments: Value) -> (bool, Value) {
        let (status, body) = self
            .rpc(
                Some(token),
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let result = &body["result"];
        let text = result["content"][0]["text"].as_str().expect("text content");
        let value = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
        (result["isError"].as_bool().expect("isError"), value)
    }

    async fn key(&self) -> String {
        self.state
            .api_keys
            .create("key", Some("caller"))
            .await
            .unwrap()
            .1
    }

    /// 取り消されるまで動く親 turn と、その grant のトークン。
    fn parent(&self, key: &str) -> (Arc<LiveTurn>, String) {
        let lease = self.state.turns.reserve("admin", key).unwrap();
        let turn = self.state.turns.start_reserved(
            TurnMeta {
                owner: "admin".into(),
                conversation_key: key.into(),
                interaction_id: 1,
                model: "boss".into(),
                request_id: "request".into(),
                context_breakdown: None,
                requested_pool: None,
                origin_child: false,
                turn_origin: None,
                wake_notices: None,
            },
            lease,
            |mut cancel, _| {
                Box::pin(async_stream::stream! {
                    let _ = cancel.changed().await;
                    yield TurnEvent::Error {
                        code: "cancelled".into(),
                        message: "turn cancelled".into(),
                        retryable: false,
                    };
                })
            },
        );
        let grant = self
            .state
            .delegation
            .issue(GrantSpec {
                owner: "admin".into(),
                policy: None,
                parent_alias: "boss".into(),
                parent_conversation_key: key.into(),
                approvals: false,
                parent_compose: None,
                origin: TurnOrigin::Direct,
            })
            .unwrap();
        self.state.delegation.attach(&grant, turn.clone());
        (turn, grant.token.clone())
    }

    /// 管理 API から orchestrator の turn を detached で始め、turn ID を返す。
    async fn orchestrate(&self, model: &str, task: &str, key: &str) -> String {
        let mut request = Request::builder()
            .method("POST")
            .uri("http://localhost/admin/chat/completions")
            .header("origin", "http://localhost")
            .header("x-kotoyose-admin", "1")
            .header("content-type", "application/json")
            .header("x-kotoyose-detach", "1")
            .header("x-conversation-key", key)
            .body(Body::from(
                json!({"model":model,"stream":true,"messages":[{"role":"user","content":task}]})
                    .to_string(),
            ))
            .unwrap();
        request
            .headers_mut()
            .insert("x-kotoyose-events", "1".parse().unwrap());
        let response = self.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.headers()["x-kotoyose-turn-id"]
            .to_str()
            .unwrap()
            .to_owned()
    }

    async fn replay(&self, turn_id: &str) -> String {
        let request = Request::builder()
            .method("GET")
            .uri(format!(
                "http://localhost/admin/chat/turns/{turn_id}/events?after_seq=-1"
            ))
            .header("origin", "http://localhost")
            .header("x-kotoyose-admin", "1")
            .body(Body::empty())
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let bytes = tokio::time::timeout(WAIT, response.into_body().collect())
            .await
            .expect("turn ended")
            .unwrap()
            .to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    async fn until_requested(&self, alias: &str) -> TurnRequest {
        tokio::time::timeout(WAIT, async {
            loop {
                if let Some(request) = self.script.requests(alias).pop() {
                    return request;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the driver was called")
    }
}

#[tokio::test]
async fn initialize_returns_protocol_and_tools_capability() {
    let h = harness();
    let key = h.key().await;
    let (status, body) = h
        .rpc(
            Some(&key),
            json!({"jsonrpc":"2.0","id":7,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], 7);
    assert_eq!(body["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(body["result"]["capabilities"]["tools"], json!({}));
    assert_eq!(body["result"]["serverInfo"]["name"], "kotoyose");
    let (_, ping) = h
        .rpc(Some(&key), json!({"jsonrpc":"2.0","id":8,"method":"ping"}))
        .await;
    assert_eq!(ping["result"], json!({}));
}

#[tokio::test]
async fn notification_returns_202() {
    let h = harness();
    let key = h.key().await;
    let (status, body) = h
        .rpc(
            Some(&key),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body, Value::Null);
}

#[tokio::test]
async fn unknown_method_is_32601() {
    let h = harness();
    let key = h.key().await;
    let (status, body) = h
        .rpc(
            Some(&key),
            json!({"jsonrpc":"2.0","id":3,"method":"resources/list"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["error"]["code"], -32601);
    assert_eq!(body["id"], 3);
    let get = Request::builder()
        .method("GET")
        .uri("http://127.0.0.1:7777/v1/mcp")
        .header("authorization", format!("Bearer {key}"))
        .body(Body::empty())
        .unwrap();
    let response = h.app.clone().oneshot(get).await.unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn missing_or_admin_cookie_auth_is_401() {
    let h = harness_with(AdminAuthConfig::new("admin", Some("secret".into())));
    let ping = json!({"jsonrpc":"2.0","id":1,"method":"ping"});
    assert_eq!(h.rpc(None, ping.clone()).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        h.rpc(Some("kyd_unknown0123456789"), ping.clone()).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        h.rpc(Some("kys_unknown0123456789"), ping.clone()).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (session, _) = h
        .state
        .admin_sessions
        .create("admin")
        .map_err(|_| ())
        .unwrap();
    let mut request = mcp_request(None, &ping);
    request.headers_mut().insert(
        "cookie",
        format!("kotoyose_admin_session={session}").parse().unwrap(),
    );
    let (status, _) = read(h.app.clone().oneshot(request).await.unwrap()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn admin_basic_credentials_are_refused() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let h = harness_with(AdminAuthConfig::new("admin", Some("secret".into())));
    let ping = json!({"jsonrpc":"2.0","id":1,"method":"ping"});
    let mut request = mcp_request(None, &ping);
    request.headers_mut().insert(
        "authorization",
        format!("Basic {}", STANDARD.encode("admin:secret"))
            .parse()
            .unwrap(),
    );
    let (status, _) = read(h.app.clone().oneshot(request).await.unwrap()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn kys_key_runs_only_its_named_targets() {
    let h = harness();
    let key = h.key().await;
    // client に無い alias (lead) と、一時的な組み合わせ (compose) は使えない。
    let (error, text) = h
        .call(&key, "ask_agent", json!({"alias":"lead","task":"hi"}))
        .await;
    assert!(error, "{text}");
    let (error, text) = h
        .call(
            &key,
            "ask_agent",
            json!({"compose":{"model":"openai/m-fast","place":"host"},"task":"hi"}),
        )
        .await;
    assert!(error, "{text}");
    assert!(h.script.requests("lead").is_empty());
    let (error, value) = h
        .call(&key, "ask_agent", json!({"alias":"worker","task":"hi"}))
        .await;
    assert!(!error, "{value}");
}

#[tokio::test]
async fn an_empty_or_missing_task_is_a_tool_error() {
    let h = harness();
    let key = h.key().await;
    for arguments in [
        json!({"alias":"worker"}),
        json!({"alias":"worker","task":"  "}),
    ] {
        let (error, text) = h.call(&key, "ask_agent", arguments).await;
        assert!(error);
        assert_eq!(text, "task is required");
    }
}

#[tokio::test]
async fn browser_origins_are_refused_but_cli_clients_are_not() {
    let h = harness();
    let key = h.key().await;
    let ping = json!({"jsonrpc":"2.0","id":1,"method":"ping"});
    let with_origin = |origin: &str| {
        let mut request = mcp_request(Some(&key), &ping);
        request
            .headers_mut()
            .insert("origin", origin.parse().unwrap());
        request
    };
    // CLI の MCP クライアントは Origin を送らない。
    assert_eq!(h.rpc(Some(&key), ping.clone()).await.0, StatusCode::OK);
    // 自分の origin (Host と同じ) は通す。
    let own = h
        .app
        .clone()
        .oneshot(with_origin("http://127.0.0.1:7777"))
        .await
        .unwrap();
    assert_eq!(own.status(), StatusCode::OK);
    for foreign in ["https://evil.example", "http://127.0.0.1:9999", "null"] {
        let response = h.app.clone().oneshot(with_origin(foreign)).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{foreign}");
    }
}

#[tokio::test]
async fn kys_key_lists_only_client_aliases() {
    let h = harness();
    let key = h.key().await;
    let (error, value) = h.call(&key, "list_agents", json!({})).await;
    assert!(!error, "{value}");
    let names: Vec<_> = value["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| agent["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["idler", "worker"]);
    assert!(value.get("team").is_none());
}

#[tokio::test]
async fn kyd_token_from_ended_turn_is_401() {
    let h = harness();
    let (turn, token) = h.parent("conv-ended");
    let ping = json!({"jsonrpc":"2.0","id":1,"method":"ping"});
    assert_eq!(h.rpc(Some(&token), ping.clone()).await.0, StatusCode::OK);
    h.state.turns.cancel(&turn.turn_id);
    tokio::time::timeout(WAIT, async {
        while h.state.delegation.caller_for_token(&token).is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("grant revoked");
    assert_eq!(h.rpc(Some(&token), ping).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn tools_list_has_five_tools_with_schemas() {
    let h = harness();
    let key = h.key().await;
    let (_, body) = h
        .rpc(
            Some(&key),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        )
        .await;
    let tools = body["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "list_agents",
            "ask_agent",
            "start_agent",
            "agent_status",
            "cancel_agent"
        ]
    );
    for tool in tools {
        assert!(
            tool["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        );
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
    for name in [1, 2] {
        let properties = &tools[name]["inputSchema"]["properties"];
        for field in [
            "alias",
            "compose",
            "task",
            "conversation_id",
            "cwd",
            "effort",
        ] {
            assert!(properties.get(field).is_some(), "{name}: {field}");
        }
        assert_eq!(tools[name]["inputSchema"]["required"], json!(["task"]));
        assert_eq!(properties["compose"]["required"], json!(["model"]));
        assert_eq!(properties["worktree"]["type"], "boolean");
    }
    assert_eq!(tools[3]["inputSchema"]["required"], json!(["task_id"]));
    assert_eq!(tools[4]["inputSchema"]["required"], json!(["task_id"]));
}

#[tokio::test]
async fn ask_agent_both_alias_and_compose_is_tool_error() {
    let h = harness();
    let (_turn, token) = h.parent("conv-both");
    let (error, value) = h
        .call(
            &token,
            "ask_agent",
            json!({"alias":"worker","compose":{"model":"openai/m-fast","place":"host"},"task":"hi"}),
        )
        .await;
    assert!(error);
    assert_eq!(value, "Give either alias or compose");
    let (error, value) = h.call(&token, "start_agent", json!({"task":"hi"})).await;
    assert!(error);
    assert_eq!(value, "Give either alias or compose");
}

#[tokio::test]
async fn orchestrator_turn_gets_kotoyose_mcp_with_kyd_header() {
    let h = harness();
    h.orchestrate("boss", "hang", "conv-boss").await;
    let request = h.until_requested("boss").await;
    let McpServer::Http { url, headers } = &request.mcps["kotoyose"] else {
        panic!("http expected");
    };
    assert_eq!(url, "http://127.0.0.1:7777/v1/mcp");
    let token = headers["Authorization"].strip_prefix("Bearer ").unwrap();
    assert!(token.starts_with("kyd_"));
    // 親が動いている間、そのトークンで委譲できる。
    let (error, value) = h
        .call(token, "ask_agent", json!({"alias":"worker","task":"hi"}))
        .await;
    assert!(!error, "{value}");
    assert_eq!(value["text"], "ok:hi");
    let (_, list) = h.call(token, "list_agents", json!({})).await;
    let names: Vec<_> = list["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| agent["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["lead", "worker"]);
}

#[tokio::test]
async fn failed_parent_turn_revokes_its_grant() {
    let h = harness();
    let id = h.orchestrate("boss", "fail", "conv-fail").await;
    let request = h.until_requested("boss").await;
    let token = token_of(&request);
    h.replay(&id).await;
    tokio::time::timeout(WAIT, async {
        while h.state.delegation.caller_for_token(&token).is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("grant revoked after the turn failed");
    assert_eq!(
        h.rpc(
            Some(&token),
            json!({"jsonrpc":"2.0","id":1,"method":"ping"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_combo_member_that_fails_to_start_loses_its_grant() {
    let h = harness();
    let id = h.orchestrate("bossgroup", "fallback", "conv-pool").await;
    let failed = token_of(&h.until_requested("adhoc:openai/m-fast/coding/host").await);
    let chosen = token_of(&h.until_requested("adhoc:openai/m-boss2/coding/host").await);
    let ping = json!({"jsonrpc":"2.0","id":1,"method":"ping"});
    // 起動に失敗した候補の grant は、親 turn が続いていても使えない。選ばれた候補のは使える。
    assert_eq!(
        h.rpc(Some(&failed), ping.clone()).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(h.rpc(Some(&chosen), ping).await.0, StatusCode::OK);
    h.state.turns.cancel(&id);
    h.replay(&id).await;
}

#[tokio::test]
async fn alias_without_delegates_or_team_gets_no_kotoyose_mcp() {
    let h = harness();
    let id = h.orchestrate("worker", "plain", "conv-plain").await;
    h.replay(&id).await;
    let request = h.until_requested("worker").await;
    assert!(!request.mcps.contains_key("kotoyose"));
}

#[tokio::test]
async fn delegated_child_gets_no_kotoyose_mcp() {
    let h = harness();
    let (_turn, token) = h.parent("conv-depth");
    // lead は自分も delegates を持つが、子として動くときは kotoyose を受け取らない。
    let (error, value) = h
        .call(&token, "ask_agent", json!({"alias":"lead","task":"child"}))
        .await;
    assert!(!error, "{value}");
    let requests = h.script.requests("lead");
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].mcps.contains_key("kotoyose"));
    // 直接呼ぶ turn なら同じ alias が受け取る。
    let id = h.orchestrate("lead", "direct", "conv-lead").await;
    h.replay(&id).await;
    assert!(
        h.script
            .requests("lead")
            .iter()
            .any(|request| request.mcps.contains_key("kotoyose"))
    );
}

#[tokio::test]
async fn delegation_token_is_redacted_from_tool_output() {
    let h = harness();
    let id = h.orchestrate("boss", "echo-token", "conv-redact").await;
    let request = h.until_requested("boss").await;
    let token = token_of(&request);
    let replay = h.replay(&id).await;
    assert!(replay.contains("[REDACTED]"), "{replay}");
    assert!(!replay.contains(&token), "{replay}");
    let detail = h
        .state
        .sessions
        .get_session_detail("conv-redact", None, None, Some("admin"))
        .await
        .unwrap()
        .unwrap();
    let stored = serde_json::to_string(&detail.interactions).unwrap();
    assert!(!stored.contains(&token));
    let events = h
        .state
        .sessions
        .list_events(detail.interactions[0].id)
        .await
        .unwrap();
    assert!(!serde_json::to_string(&events).unwrap().contains(&token));
}

#[tokio::test]
async fn generation_metrics_are_in_admin_replay_and_history_but_absent_from_v1() {
    let h = harness();
    let turn = h.orchestrate("worker", "metrics", "metrics-history").await;
    let frames = h.replay(&turn).await;
    let metrics = frames
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.strip_prefix("data: ")?).ok())
        .find_map(|frame| frame.get("metrics").cloned())
        .expect("admin terminal metrics");
    assert!(metrics["ttft_ms"].is_number());
    let request = Request::builder()
        .uri("/admin/sessions/metrics-history")
        .header("x-kotoyose-admin", "1")
        .body(Body::empty())
        .unwrap();
    let response = h.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let history: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(history["turns"][0]["metrics"], metrics);

    let key = h.key().await;
    let request = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json")
        .header("x-kotoyose-events", "1")
        .header("x-kotoyose-detach", "1")
        .header("x-conversation-key", "client-metrics-history")
        .body(Body::from(
            json!({"model":"worker","stream":true,"messages":[{"role":"user","content":"hello"}]})
                .to_string(),
        ))
        .unwrap();
    let response = h.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let frames = std::str::from_utf8(&bytes).unwrap();
    assert!(frames.contains("data: [DONE]"));
    assert!(!frames.contains("\"metrics\""));

    let request = Request::builder()
        .uri("/v1/sessions/client-metrics-history")
        .header("authorization", format!("Bearer {key}"))
        .body(Body::empty())
        .unwrap();
    let response = h.app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let history: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(history["turns"].as_array().unwrap().len(), 1);
    assert!(history["turns"][0].get("metrics").is_none());
}
