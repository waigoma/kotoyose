//! 分岐 (fork) と引き継ぎプレビューが、チャットと同じ `selection` を管理 API だけで受けること、
//! およびカタログが `allow_full` を返すことを確かめる。
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::approval::{ApprovalPolicy, PresetId, TurnApproval};
use kotoyose_domain::{ConfigV2, TurnEvent};
use kotoyose_runtime::{AgentDriver, RuntimeError, TurnRequest, TurnStream};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tower::ServiceExt;

const YAML: &str = "
version: 2
connections:
  cli: {driver: claude, on: local, auth: {kind: subscription}}
  public: {driver: claude, on: local, auth: {kind: subscription}, data_policy: trains}
models:
  claude/claude-opus-5-5: {connections: [cli]}
  claude/open-model: {connections: [public]}
toolsets:
  coding: {}
places:
  host: {on: host}
aliases:
  fast: {connection: cli, model: fast-model}
clients:
  caller: {aliases: ['*'], places: [local], max_surface: read}
";

#[derive(Default)]
struct Capture(Mutex<Vec<TurnRequest>>);

#[async_trait]
impl AgentDriver for Capture {
    async fn run_turn(&self, req: TurnRequest) -> Result<TurnStream, RuntimeError> {
        if req.model == "fail-on-start" {
            return Err(RuntimeError::ProcessFailed(
                "fixture refused to start".into(),
            ));
        }
        if req.model == "slow-first-event" {
            tokio::time::sleep(std::time::Duration::from_millis(310)).await;
        }
        let rewind_failure = req.fork_from.is_some();
        self.0.lock().unwrap().push(req);
        if rewind_failure {
            return Ok(Box::pin(futures_util::stream::iter([TurnEvent::Error {
                code: "unknown_session".into(),
                message: "fixture does not know the source session".into(),
                retryable: false,
            }])));
        }
        Ok(Box::pin(futures_util::stream::iter([
            TurnEvent::TextDelta {
                text: "hello".into(),
                block: None,
            },
            TurnEvent::Done {
                runtime_session_id: None,
                finish_reason: "stop".into(),
            },
        ])))
    }
}

fn setup() -> (Arc<AppState>, Arc<Capture>, Router) {
    let capture = Arc::new(Capture::default());
    let drivers: HashMap<String, Arc<dyn AgentDriver>> = ["cli", "public"]
        .into_iter()
        .map(|name| (name.to_owned(), capture.clone() as Arc<dyn AgentDriver>))
        .collect();
    let state = AppState::with_drivers(
        ConfigV2::from_yaml_str(YAML).expect("config"),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
        drivers,
    );
    let app = build_router(state.clone());
    (state, capture, app)
}

fn request(method: &str, path: &str, body: Value, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(Body::from(body.to_string())).expect("request")
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.expect("router");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// 転送元の会話を 1 件作る。
async fn source(app: &Router, token: &str) {
    let mut turn = request(
        "POST",
        "/v1/chat/completions",
        json!({"model": "fast", "messages": [{"role": "user", "content": "first"}]}),
        Some(token),
    );
    turn.headers_mut()
        .insert("x-conversation-key", "source".parse().unwrap());
    assert_eq!(send(app, turn).await.0, StatusCode::OK);
}

fn fork_body(selection: Value) -> Value {
    json!({
        "source_conversation_key": "source", "model": "fast", "message": "next",
        "selection": selection,
    })
}

#[tokio::test]
async fn fork_runs_the_selected_adhoc_alias() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    capture.0.lock().unwrap().clear();

    let (status, body) = send(
        &app,
        request(
            "POST",
            "/admin/sessions/continue",
            fork_body(json!({
                "model": "claude/claude-opus-5-5", "toolset": "coding", "place": "host", "approval": "edit-auto"
            })),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["model"], "adhoc:claude/claude-opus-5-5/coding/host");
    assert_eq!(capture.0.lock().unwrap()[0].model, "claude-opus-5-5");
    // 分岐先の会話に、選んだ組み合わせを記録する。
    let key = body["conversation_key"].as_str().unwrap();
    let settings = state.sessions.get_session_settings(key).await.unwrap();
    assert_eq!(settings.model.as_deref(), Some("claude/claude-opus-5-5"));
    assert_eq!(settings.place.as_deref(), Some("host"));
}

#[tokio::test]
async fn fork_keeps_an_approval_override() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    capture.0.lock().unwrap().clear();

    let (status, body) = send(
        &app,
        request(
            "POST",
            "/admin/sessions/continue",
            fork_body(json!({"approval": "full"})),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        capture.0.lock().unwrap()[0].approval,
        TurnApproval::Policy(ApprovalPolicy::preset(PresetId::Full))
    );
}

#[tokio::test]
async fn fork_selection_is_checked_against_the_data_policy_of_the_real_target() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    capture.0.lock().unwrap().clear();

    // 名前付きの転送先 fast は安全でも、選んだ組み合わせが学習利用の接続なら止める。
    let body = fork_body(json!({"model": "claude/open-model", "place": "host"}));
    for path in [
        "/admin/sessions/continue",
        "/admin/sessions/handoff-preview",
    ] {
        let (status, response) = send(&app, request("POST", path, body.clone(), None)).await;
        let blocked =
            status == StatusCode::FORBIDDEN || response["policy_blocked_reason"].is_string();
        assert!(blocked, "{path}: {status} {response}");
    }
    assert!(capture.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn fork_selection_errors_are_422() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    capture.0.lock().unwrap().clear();
    let (status, body) = send(
        &app,
        request(
            "POST",
            "/admin/sessions/handoff-preview",
            fork_body(json!({"model": "claude/claude-opus-5-5"})),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["detail"], "selection.place is required");
    assert!(capture.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn v1_fork_ignores_selection() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    capture.0.lock().unwrap().clear();

    let (status, body) = send(
        &app,
        request(
            "POST",
            "/v1/sessions/continue",
            fork_body(json!({"model": "claude/claude-opus-5-5", "place": "host"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(capture.0.lock().unwrap()[0].model, "fast-model");
}

#[tokio::test]
async fn catalog_allows_every_preset_for_the_admin() {
    let (_state, _capture, app) = setup();
    let (status, body) = send(
        &app,
        request("GET", "/admin/components/catalog", Value::Null, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["allow_full"], true);
}

#[tokio::test]
async fn chat_handoff_is_persistent_system_context_and_deletes_with_session() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    for (key, source, expected) in [
        ("fork", Some("source"), StatusCode::OK),
        ("fork", Some("source"), StatusCode::BAD_REQUEST),
        ("fork", None, StatusCode::OK),
        ("chain", Some("fork"), StatusCode::OK),
    ] {
        let mut body = json!({"model":"fast", "messages":[{"role":"user","content":"next"}]});
        if let Some(source) = source {
            body["handoff"] = json!({"source_session":source});
        }
        let mut turn = request("POST", "/admin/chat/completions", body, None);
        turn.headers_mut()
            .insert("x-conversation-key", key.parse().unwrap());
        let (status, output) = send(&app, turn).await;
        assert_eq!(status, expected, "{output}");
    }
    {
        let requests = capture.0.lock().unwrap();
        assert_eq!(requests.len(), 4);
        let first = requests[1].system_prompt.as_deref().unwrap();
        assert!(first.contains("User: first\nAssistant: hello"));
        assert!(!first.contains("Full transcript:"));
        assert_eq!(requests[2].system_prompt.as_deref(), Some(first));
        let chained = requests[3].system_prompt.as_deref().unwrap();
        assert!(chained.contains("Included: the last 3 of 3 turns."));
        assert!(chained.contains("User: first\nAssistant: hello\n\nUser: next"));
    }
    let (_, detail) = send(
        &app,
        request("GET", "/admin/sessions/fork", Value::Null, None),
    )
    .await;
    assert_eq!(detail["rewind_context"][0]["prompt"], "first");
    let mut record = state
        .sessions
        .handoff("fork", "admin")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.file_reason.as_deref(), Some("no working directory"));
    record.source_session = "chain".into();
    record.source_owner = Some("admin".into());
    record.kept = None;
    state
        .sessions
        .update_handoff("fork", "admin", record.created_at, record)
        .await
        .unwrap();
    let mut chain = state
        .sessions
        .handoff("chain", "admin")
        .await
        .unwrap()
        .unwrap();
    chain.kept = None;
    state
        .sessions
        .update_handoff("chain", "admin", chain.created_at, chain)
        .await
        .unwrap();
    let (_, cycle) = send(
        &app,
        request(
            "POST",
            "/admin/sessions/handoff-preview",
            json!({"model":"fast","source_conversation_key":"chain"}),
            None,
        ),
    )
    .await;
    assert_eq!(cycle["handoff_turns_total"], 3);
    assert_eq!(cycle["tail_turns"], 3);
    assert_eq!(cycle["file_planned"], false);
    let key = "/admin/sessions/fork";
    let (status, detail) = send(&app, request("GET", key, Value::Null, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["turns"][0]["prompt"], "next");
    assert_eq!(detail["handoff"]["turns_included"], 1);
    assert!(detail["handoff"].get("tail").is_none());
    let (_, tail) = send(
        &app,
        request(
            "GET",
            "/admin/session-handoffs/tail?conversation_key=fork",
            Value::Null,
            None,
        ),
    )
    .await;
    assert_eq!(tail["tail"], "User: first\nAssistant: hello");
    assert!(
        send(&app, request("DELETE", key, Value::Null, None))
            .await
            .0
            .is_success()
    );
    assert_eq!(
        send(
            &app,
            request(
                "GET",
                "/admin/session-handoffs/tail?conversation_key=fork",
                Value::Null,
                None
            )
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn chat_handoff_names_the_source_by_its_model_ref() {
    let (state, _capture, app) = setup();
    for (key, body) in [
        (
            "adhoc-source",
            json!({
                "model": "adhoc:claude/claude-opus-5-5/-/host",
                "selection": {"model": "claude/claude-opus-5-5", "place": "host", "approval": "full"},
                "messages": [{"role": "user", "content": "first"}],
            }),
        ),
        (
            "adhoc-fork",
            json!({
                "model": "fast", "handoff": {"source_session": "adhoc-source"},
                "messages": [{"role": "user", "content": "next"}],
            }),
        ),
    ] {
        let mut turn = request("POST", "/admin/chat/completions", body, None);
        turn.headers_mut()
            .insert("x-conversation-key", key.parse().unwrap());
        let (status, output) = send(&app, turn).await;
        assert_eq!(status, StatusCode::OK, "{output}");
    }
    let record = state
        .sessions
        .handoff("adhoc-fork", "admin")
        .await
        .unwrap()
        .unwrap();
    // 区切りには内部の alias 名 (adhoc:...) ではなく、モデル参照を出す。
    assert_eq!(record.from, "claude/claude-opus-5-5");
}

#[tokio::test]
async fn chat_handoff_denies_the_resolved_target_and_v1_ignores_the_field() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    let selection = json!({"model": "claude/open-model", "place": "host"});
    let (_, preview) = send(
        &app,
        request(
            "POST",
            "/admin/sessions/handoff-preview",
            fork_body(selection.clone()),
            None,
        ),
    )
    .await;
    let (status, denied) = send(
        &app,
        request(
            "POST",
            "/admin/chat/completions",
            json!({
                "model":"fast", "selection":selection, "handoff":{"source_session":"source"},
                "messages":[{"role":"user","content":"next"}]
            }),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(denied["detail"], preview["policy_blocked_reason"]);
    assert_eq!(capture.0.lock().unwrap().len(), 1);

    for handoff in [
        json!({"source_session":"source"}),
        json!("invalid admin shape"),
    ] {
        let turn = request(
            "POST",
            "/v1/chat/completions",
            json!({
                "model":"fast", "handoff":handoff,
                "messages":[{"role":"user","content":"client"}]
            }),
            Some(&token),
        );
        assert_eq!(send(&app, turn).await.0, StatusCode::OK);
    }
    let requests = capture.0.lock().unwrap();
    assert!(requests[1..].iter().all(|req| req.system_prompt.is_none()));
}

#[tokio::test]
async fn chat_handoff_writes_a_contained_file_and_records_file_errors() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    let cwd = tempfile::tempdir().unwrap();
    assert!(
        std::process::Command::new("git")
            .arg("init")
            .current_dir(cwd.path())
            .output()
            .unwrap()
            .status
            .success()
    );
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .cwd = Some(cwd.path().to_string_lossy().into_owned());
    for key in ["../file", "cannot-write"] {
        if key == "cannot-write" {
            std::fs::remove_dir_all(cwd.path().join(".kotoyose")).unwrap();
            std::fs::write(cwd.path().join(".kotoyose"), "regular file").unwrap();
        }
        let mut turn = request(
            "POST",
            "/admin/chat/completions",
            json!({
                "model":"fast", "handoff":{"source_session":"source"},
                "messages":[{"role":"user","content":"next"}]
            }),
            None,
        );
        turn.headers_mut()
            .insert("x-conversation-key", key.parse().unwrap());
        let (status, result) = send(&app, turn).await;
        assert_eq!(status, StatusCode::OK, "{result}");
    }
    let (_, detail) = send(
        &app,
        request(
            "GET",
            "/admin/session-handoffs/tail?conversation_key=..%2Ffile",
            Value::Null,
            None,
        ),
    )
    .await;
    assert_eq!(detail["tail"], "User: first\nAssistant: hello");
    let entry = state
        .sessions
        .handoff("../file", "admin")
        .await
        .unwrap()
        .unwrap();
    let path = entry.file.unwrap();
    assert!(path.starts_with(".kotoyose/handoff/"));
    assert!(!path.contains(".."));
    let requests = capture.0.lock().unwrap();
    assert!(
        requests[1]
            .system_prompt
            .as_ref()
            .unwrap()
            .contains(&format!("Full transcript: {path}"))
    );
    assert!(
        !requests[2]
            .system_prompt
            .as_ref()
            .unwrap()
            .contains("Full transcript:")
    );
}

fn handoff_turn(key: &str, handoff: Value) -> Request<Body> {
    let mut turn = request(
        "POST",
        "/admin/chat/completions",
        json!({
            "model":"fast", "handoff":handoff,
            "messages":[{"role":"user","content":"next"}]
        }),
        None,
    );
    turn.headers_mut()
        .insert("x-conversation-key", key.parse().unwrap());
    turn
}

#[tokio::test]
async fn preview_and_turn_share_the_selected_runtime_history() {
    let (state, capture, app) = setup();
    for (runtime, provider, prompt, origin) in [
        ("wanted", "claude", "selected context", "personal"),
        ("other", "claude", "excluded context", "work"),
        ("wanted", "codex", "excluded provider", "work"),
    ] {
        state
            .sessions
            .record_received(kotoyose_storage::InteractionRecord {
                conversation_key: Some("shared".into()),
                runtime_session_id: Some(runtime.into()),
                provider: Some(provider.into()),
                api_key_name: Some("admin".into()),
                prompt: prompt.into(),
                metadata: json!({"origin_hint":origin}),
                ..Default::default()
            })
            .await
            .unwrap();
    }
    let selection = json!({"model":"claude/open-model", "place":"host"});
    let (_, preview) = send(
        &app,
        request(
            "POST",
            "/admin/sessions/handoff-preview",
            json!({
                "model":"fast", "selection":selection, "source_conversation_key":"shared",
                "source_provider":"claude", "source_runtime_session_id":"wanted"
            }),
            None,
        ),
    )
    .await;
    assert_eq!(preview["allowed"], true);
    assert_eq!(preview["tail_turns"], 1);
    let mut turn = request(
        "POST",
        "/admin/chat/completions",
        json!({
            "model":"fast", "selection":selection,
            "handoff":{"source_session":"shared","source_provider":"claude","source_runtime_session_id":"wanted"},
            "messages":[{"role":"user","content":"next"}]
        }),
        None,
    );
    turn.headers_mut()
        .insert("x-conversation-key", "selected-fork".parse().unwrap());
    let (status, result) = send(&app, turn).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let requests = capture.0.lock().unwrap();
    let system = requests[0].system_prompt.as_ref().unwrap();
    assert!(system.ends_with(preview["handoff_summary"].as_str().unwrap()));
    assert!(!system.contains("excluded"));
}

#[tokio::test]
async fn failed_start_cleans_up_and_resend_replaces_unstarted_record() {
    let (state, _, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    let cwd = tempfile::tempdir().unwrap();
    assert!(
        std::process::Command::new("git")
            .arg("init")
            .current_dir(cwd.path())
            .output()
            .unwrap()
            .status
            .success()
    );
    {
        let mut config = state.config.write().await;
        let alias = config.aliases.get_mut("fast").unwrap();
        alias.cwd = Some(cwd.path().to_string_lossy().into_owned());
        alias.model = "fail-on-start".into();
    }
    let key = "retry-fork";
    let handoff = json!({"source_session":"source"});
    let (status, result) = send(&app, handoff_turn(key, handoff.clone())).await;
    assert!(status.is_server_error(), "{status} {result}");
    assert!(
        state
            .sessions
            .handoff(key, "admin")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        std::fs::read_dir(cwd.path().join(".kotoyose/handoff"))
            .unwrap()
            .count(),
        0
    );

    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .model = "fast-model".into();
    assert_eq!(
        send(&app, handoff_turn("good-fork", handoff.clone()))
            .await
            .0,
        StatusCode::OK
    );
    let mut stale = state
        .sessions
        .handoff("good-fork", "admin")
        .await
        .unwrap()
        .unwrap();
    stale.source_session = "abandoned".into();
    stale.file = None;
    assert!(
        state
            .sessions
            .insert_handoff(key, "admin", stale)
            .await
            .unwrap()
    );
    assert_eq!(
        send(&app, handoff_turn(key, handoff)).await.0,
        StatusCode::OK
    );
    let current = state.sessions.handoff(key, "admin").await.unwrap().unwrap();
    assert_eq!(current.source_session, "source");
    assert!(cwd.path().join(current.file.unwrap()).is_file());
}

#[tokio::test]
async fn stored_handoff_is_rechecked_when_the_target_alias_changes() {
    let (state, capture, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    let key = "policy-fork";
    assert_eq!(
        send(&app, handoff_turn(key, json!({"source_session":"source"})))
            .await
            .0,
        StatusCode::OK
    );
    let mut turn = request(
        "POST",
        "/admin/chat/completions",
        json!({
            "model":"fast","selection":{"model":"claude/open-model","place":"host"},
            "messages":[{"role":"user","content":"second"}]
        }),
        None,
    );
    turn.headers_mut()
        .insert("x-conversation-key", key.parse().unwrap());
    let (status, result) = send(&app, turn).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{result}");
    assert!(
        result["detail"]
            .as_str()
            .unwrap()
            .contains("handoff requires no_training")
    );
    assert_eq!(capture.0.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn offline_child_does_not_leave_a_handoff_record() {
    let (state, _, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    {
        let mut config = state.config.write().await;
        let place = kotoyose_domain::Placement::Child("offline".into());
        config.aliases.get_mut("fast").unwrap().place = place.clone();
        config.connections.get_mut("cli").unwrap().on = place;
    }
    let key = "offline-fork";
    let (status, result) = send(&app, handoff_turn(key, json!({"source_session":"source"}))).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{result}");
    assert!(
        state
            .sessions
            .handoff(key, "admin")
            .await
            .unwrap()
            .is_none()
    );
}

#[path = "fork_selection/rewind.rs"]
mod rewind;

#[tokio::test]
async fn attached_turn_metrics_include_wait_for_first_output() {
    let (state, _, app) = setup();
    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .model = "slow-first-event".into();
    let mut turn = request(
        "POST",
        "/admin/chat/completions",
        json!({"model":"fast","messages":[{"role":"user","content":"hello"}]}),
        None,
    );
    turn.headers_mut()
        .insert("x-conversation-key", "slow".parse().unwrap());
    assert_eq!(send(&app, turn).await.0, StatusCode::OK);
    let (_, detail) = send(
        &app,
        request("GET", "/admin/sessions/slow", Value::Null, None),
    )
    .await;
    let row = &detail["turns"][0];
    assert!(row["duration_ms"].as_i64().unwrap() >= 300, "{row}");
    assert!(row["metrics"]["ttft_ms"].as_i64().unwrap() >= 300, "{row}");
}

#[tokio::test]
async fn admin_stats_weights_hourly_durations_by_turn_count() {
    let (state, _, app) = setup();
    let now = chrono::Utc::now();
    for (hours_ago, duration) in [(0, Some(100)), (2, Some(200)), (2, Some(600)), (2, None)] {
        let id = state
            .sessions
            .record_received(kotoyose_storage::InteractionRecord {
                received_at: now - chrono::Duration::hours(hours_ago),
                duration_ms: duration,
                ..Default::default()
            })
            .await
            .unwrap();
        if duration.is_some() {
            state
                .sessions
                .record_failed(id, "fixture error")
                .await
                .unwrap();
        }
    }
    let (status, stats) = send(&app, request("GET", "/admin/stats", Value::Null, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stats["past_24h"]["avg_duration_ms"], 300);
    assert_eq!(stats["past_7d"]["avg_duration_ms"], 300);
}

#[tokio::test]
async fn deleting_sessions_removes_host_and_child_handoff_files() {
    use kotoyose_protocol::{Frame, handoff};
    use kotoyose_server::child_hub::ChildHelloInfo;

    let (state, _, app) = setup();
    let (_, token) = state.api_keys.create("key", Some("caller")).await.unwrap();
    source(&app, &token).await;
    let cwd = tempfile::tempdir().unwrap();
    assert!(
        std::process::Command::new("git")
            .arg("init")
            .current_dir(cwd.path())
            .output()
            .unwrap()
            .status
            .success()
    );

    state
        .config
        .write()
        .await
        .aliases
        .get_mut("fast")
        .unwrap()
        .cwd = Some(cwd.path().to_string_lossy().into_owned());
    let turn = handoff_turn("host-fork", json!({"source_session":"source"}));
    assert_eq!(send(&app, turn).await.0, StatusCode::OK);
    let mut record = state
        .sessions
        .handoff("host-fork", "admin")
        .await
        .unwrap()
        .unwrap();
    let path = cwd.path().join(
        record
            .file
            .as_ref()
            .unwrap_or_else(|| panic!("{:?}", record.file_reason)),
    );
    assert!(path.is_file());
    assert_eq!(
        send(
            &app,
            request(
                "DELETE",
                "/admin/sessions/host-fork?include_subagents=true",
                Value::Null,
                None
            )
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert!(!path.exists());
    assert!(
        state
            .sessions
            .handoff("host-fork", "admin")
            .await
            .unwrap()
            .is_none()
    );

    record.place = "child:desktop".into();
    record.cwd = Some("/work".into());
    record.file = Some(kotoyose_runtime::handoff_file::relative_path("child-fork"));
    assert!(
        state
            .sessions
            .insert_handoff("child-fork", "admin", record)
            .await
            .unwrap()
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    state.child_hub.register_child_with_info(
        "desktop",
        tx,
        Some(ChildHelloInfo {
            features: vec![handoff::FEATURE.into()],
            ..Default::default()
        }),
    );
    let remove = async {
        let sent = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(sent.kind, handoff::REMOVE);
        assert_eq!(
            sent.payload,
            json!({"cwd":"/work","session_key":"child-fork"})
        );
        state
            .child_hub
            .handle_incoming_frame(
                "desktop",
                Frame {
                    stream: sent.stream,
                    kind: handoff::RESULT.into(),
                    payload: json!({}),
                },
            )
            .await
            .unwrap();
    };
    let ((status, _), ()) = tokio::join!(
        send(
            &app,
            request("DELETE", "/admin/sessions/child-fork", Value::Null, None)
        ),
        remove
    );
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        state
            .sessions
            .handoff("child-fork", "admin")
            .await
            .unwrap()
            .is_none()
    );
}
