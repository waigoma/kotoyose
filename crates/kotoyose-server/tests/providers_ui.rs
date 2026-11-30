use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::{Alias, ConfigV2, Connection, Placement};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::{SecretStore, StoragePool};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU16, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Semaphore;
use tower::ServiceExt;

async fn request(
    app: &Router,
    method: &str,
    path: &str,
    body: Value,
    csrf: bool,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("origin", "http://localhost")
        .header("content-type", "application/json");
    if csrf {
        req = req.header("x-kotoyose-admin", "1");
    }
    let response = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let data = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&data).unwrap())
}
fn conn(provider: &str, auth: Value) -> Connection {
    serde_json::from_value(json!({"driver":if provider == "codex" {"codex"} else if provider == "claude" {"claude"} else {"acp"},"provider":provider,"auth":auth})).unwrap()
}
#[tokio::test]
async fn console_connections_have_canonical_names_live_states_and_inferred_places() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("auth.json"), b"{\"token\":\"test\"}").unwrap();
    let mut config = ConfigV2::default();
    for p in ["agy-cli", "cursor-cli", "grok-build", "claude", "codex"] {
        config.connections.insert(
            p.into(),
            conn(p, json!({"kind":"subscription","home":dir.path()})),
        );
    }
    config.aliases.insert(
        "win-route".into(),
        Alias {
            connection: "agy-cli".into(),
            place: Placement::Child("win".into()),
            ..Default::default()
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let probe_server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().fallback(|| async { StatusCode::OK }),
        )
        .await
        .unwrap();
    });
    let secret_dir = tempfile::tempdir().unwrap();
    let secrets = SecretStore::new(secret_dir.path().join("secrets.json"), [7; 32]);
    secrets.set("present", "hidden-value", None).unwrap();
    for (id, secret) in [("key-ok", "present"), ("key-missing", "absent")] {
        let mut c = conn(
            "claude",
            json!({"kind":"api_key","secret":secret,"base_url":base_url}),
        );
        c.driver = kotoyose_domain::Driver::Openai;
        config.connections.insert(id.into(), c);
    }
    config.connections.insert(
        "env-key".into(),
        conn(
            "openai",
            json!({"kind":"api_key","env":"PATH","base_url":format!("{base_url}/v1")}),
        ),
    );
    config.connections.insert(
        "endpoint".into(),
        conn(
            "local",
            json!({"kind":"local_llm","base_url":"http://localhost:9"}),
        ),
    );
    let state = AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        Some(secrets),
    );
    let registry_dir = tempfile::tempdir().unwrap();
    std::fs::write(registry_dir.path().join("children.json"), json!({"children":[{"name":"win","revoked":false,"last_heartbeat":"2026-01-01T00:00:00Z"}],"codes":[]}).to_string()).unwrap();
    kotoyose_server::child_mtls::initialize(registry_dir.path(), &state).unwrap();
    let app = build_router(state.clone());
    let (status, body) = request(&app, "GET", "/admin/connections", json!({}), false).await;
    assert_eq!(status, StatusCode::OK);
    let rows = body["connections"].as_array().unwrap();
    let row = |id: &str| rows.iter().find(|r| r["id"] == id).unwrap();
    for (id, p) in [
        ("agy-cli", "antigravity"),
        ("cursor-cli", "cursor"),
        ("grok-build", "grok"),
        ("claude", "claude"),
        ("codex", "codex"),
    ] {
        assert_eq!(row(id)["provider"], p);
        assert_eq!(row(id)["kind"], "subscription");
        assert!(row(id)["state"]["checked_at"].is_string());
    }
    assert_eq!(row("agy-cli")["on"], "child:win");
    assert_eq!(row("agy-cli")["routes"], json!(["win-route"]));
    assert_eq!(row("agy-cli")["state"]["child_state"], "disconnected");
    assert!(
        [
            "ok",
            "expiring",
            "expired",
            "logged_out",
            "login_required",
            "unknown"
        ]
        .contains(&row("codex")["state"]["auth"].as_str().unwrap())
    );
    assert!(row("codex")["state"]["quota"].is_array());
    assert_eq!(row("key-ok")["state"]["auth"], "ok");
    assert_eq!(row("key-missing")["state"]["auth"], "unknown");
    assert!(row("key-missing")["state"]["checked_at"].is_null());
    probe_server.abort();
    assert_eq!(row("env-key")["state"]["auth"], "ok");
    assert_eq!(row("endpoint")["state"]["auth"], "ok");
    assert_eq!(row("endpoint")["endpoint"], "http://localhost:9");
    assert!(!body.to_string().contains("hidden-value"));
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let session = state.child_hub.register_child("win", tx);
    let hub = state.child_hub.clone();
    tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            hub.handle_incoming_frame(
                "win",
                kotoyose_protocol::Frame {
                    stream: frame.stream,
                    kind: if frame.kind == "quota" {
                        "quota_result"
                    } else {
                        "status_result"
                    }
                    .into(),
                    payload: json!({"auth":"ok","state":"logged_in","quota":[]}),
                },
            )
            .await
            .unwrap();
        }
    });
    let (_, body) = request(
        &app,
        "POST",
        "/admin/connections/agy-cli/probe",
        json!({}),
        true,
    )
    .await;
    assert_eq!(body["connection"]["state"]["child_state"], "online");
    state.child_hub.disconnect("win", &session);
    assert_eq!(
        request(&app, "GET", "/admin/connections", json!({}), false)
            .await
            .1["connections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "agy-cli")
            .unwrap()["state"]["child_state"],
        "disconnected"
    );
    state
        .child_registry
        .read()
        .unwrap()
        .as_ref()
        .unwrap()
        .revoke("win")
        .unwrap();
    assert_eq!(
        request(
            &app,
            "POST",
            "/admin/connections/agy-cli/probe",
            json!({}),
            true
        )
        .await
        .1["state"]["child_state"],
        "revoked"
    );
    for operation in ["probe", "refresh"] {
        let path = format!("/admin/connections/codex/{operation}");
        assert_eq!(
            request(&app, "POST", &path, json!({}), false).await.0,
            StatusCode::FORBIDDEN
        );
        let (status, body) = request(&app, "POST", &path, json!({}), true).await;
        assert_eq!(status, StatusCode::OK);
        assert_ne!(body["connection"]["state"]["auth"], "logged_in");
    }
    std::fs::remove_file(dir.path().join("auth.json")).unwrap();
    let (status, refreshed) = request(
        &app,
        "POST",
        "/admin/connections/codex/refresh",
        json!({}),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(refreshed["state"]["quota"].is_array());
    let (_, body) = request(&app, "GET", "/admin/config", json!({}), false).await;
    assert_eq!(body["connections"]["agy-cli"]["on"], "child:win");
    assert_eq!(body["aliases"]["win-route"]["connection"], "agy-cli");
    assert!(body.get("routes").is_none());
    assert!(body.get("models").is_none());
    assert!(body["catalog"]["drivers"]["cli.acp"].is_object());
}

#[tokio::test]
async fn console_crud_settings_machine_and_tools_contracts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    let state = AppState::new(
        ConfigV2::default(),
        Some(path.clone()),
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    let app = build_router(state);
    let body = json!({"provider":"cursor","profile":"cursor-cli","kind":"subscription","config_dir":dir.path(),"show_quota":false,"secret":"subscription-reference"});
    assert_eq!(
        request(&app, "POST", "/admin/connections/new", body.clone(), false)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (status, saved) = request(&app, "POST", "/admin/connections/new", body.clone(), true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["connection"]["profile"], "cursor-cli");
    assert_eq!(saved["connection"]["secret"], "subscription-reference");
    assert_eq!(
        request(&app, "POST", "/admin/connections/new", body.clone(), true)
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        request(&app, "PUT", "/admin/connections/new", body.clone(), true)
            .await
            .0,
        StatusCode::OK
    );
    let mut without_secret = body.clone();
    without_secret.as_object_mut().unwrap().remove("secret");
    let (status, updated) = request(
        &app,
        "PUT",
        "/admin/connections/new",
        without_secret.clone(),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["connection"]["secret"], "subscription-reference");
    without_secret["secret"] = json!("");
    let (_, cleared) = request(&app, "PUT", "/admin/connections/new", without_secret, true).await;
    assert!(cleared["connection"]["secret"].is_null());
    assert_eq!(
        request(&app, "DELETE", "/admin/connections/new", json!({}), true)
            .await
            .0,
        StatusCode::OK
    );
    let order = json!({"provider_order":["grok","claude","codex"]});
    assert_eq!(
        request(
            &app,
            "PUT",
            "/admin/settings/provider-order",
            order.clone(),
            false
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(
            &app,
            "PUT",
            "/admin/settings/provider-order",
            order.clone(),
            true
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        request(
            &app,
            "PUT",
            "/admin/settings/provider-order",
            json!({"provider_order":"bad"}),
            true
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        request(&app, "PUT", "/admin/settings", json!({"extra":42}), true)
            .await
            .0,
        StatusCode::OK
    );
    let (_, settings) = request(&app, "GET", "/admin/settings", json!({}), false).await;
    assert_eq!(settings["provider_order"], order["provider_order"]);
    assert_eq!(settings["extra"], 42);
    let saved = ConfigV2::from_yaml_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(saved.settings.contains_key("provider_order"));
    let (status, machine) = request(&app, "GET", "/admin/machine", json!({}), false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(machine["platform"], std::env::consts::OS);
    assert_eq!(machine["arch"], std::env::consts::ARCH);
    assert!(machine["isolation"]["bwrap"].is_boolean());
    assert_eq!(
        machine["isolation"]["enabled"],
        machine["isolation"]["bwrap"]
    );
    assert_eq!(
        machine["isolation"]["landlock"],
        kotoyose_runtime::isolation::landlock_available()
    );
    for driver in [
        "claude.agent-sdk",
        "codex.app-server",
        "cli.acp",
        "cli.print",
        "openai",
    ] {
        let d = &machine["drivers"][driver];
        assert!(d["installed"].is_boolean());
        assert!(d["available"].is_boolean());
        assert!(d.get("cli_version").is_some());
        if driver != "openai" && d["installed"] == true {
            assert!(d["cli_version"].as_str().is_some_and(|v| !v.is_empty()));
        }
    }
    let (status, tools) = request(&app, "GET", "/admin/tools", json!({}), false).await;
    assert_eq!(status, StatusCode::OK);
    assert!(tools["tools"].is_array());
    assert_eq!(tools["connections"]["grok"]["profile"], "grok-build");
    for provider in ["claude", "codex", "cursor", "grok", "antigravity"] {
        assert_eq!(tools["connections"][provider]["child_login"], true);
        assert_eq!(tools["connections"][provider]["host_login"], true);
    }
}

#[tokio::test]
async fn settings_mask_secrets_on_read_and_write_and_delete_empty_values() {
    let state = AppState::new(
        ConfigV2::default(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    let app = build_router(state.clone());
    let updates = json!({"anthropic_auth_token":"plaintext-1234","openai_api_key":"plaintext-5678","anthropic_api_key":"secret:anthropic","custom_password":"秘密あいうえお","empty_token":null,"migration_v1_subscription_secrets":{"connection":"internal-plaintext"},"ordinary":42});
    let (status, written) = request(&app, "PUT", "/admin/settings", updates, true).await;
    assert_eq!(status, StatusCode::OK);
    let (_, read) = request(&app, "GET", "/admin/settings", json!({}), false).await;
    assert_eq!(written["settings"], read);
    assert_eq!(
        read["anthropic_auth_token"],
        json!({"set":true,"hint":"…1234"})
    );
    assert_eq!(read["openai_api_key"], json!({"set":true,"hint":"…5678"}));
    assert_eq!(
        read["anthropic_api_key"],
        json!({"set":true,"hint":"secret:anthropic","secret":"anthropic"})
    );
    assert_eq!(read["custom_password"]["hint"], "…いうえお");
    assert_eq!(read["empty_token"], json!({"set":false}));
    assert!(read.get("migration_v1_subscription_secrets").is_none());
    assert!(!written.to_string().contains("plaintext"));
    let (_, config) = request(&app, "GET", "/admin/config", json!({}), false).await;
    assert_eq!(config["settings"], read);
    assert!(!config.to_string().contains("plaintext"));
    assert!(
        config["settings"]
            .get("migration_v1_subscription_secrets")
            .is_none()
    );

    let (_, deleted) = request(
        &app,
        "PUT",
        "/admin/settings",
        json!({"anthropic_auth_token":""}),
        true,
    )
    .await;
    assert!(deleted["settings"].get("anthropic_auth_token").is_none());
    assert!(
        !state
            .config
            .read()
            .await
            .settings
            .contains_key("anthropic_auth_token")
    );
}

#[tokio::test]
async fn typed_control_completes_results_and_errors_and_preserves_raw_contract() {
    use kotoyose_protocol::Frame;
    use std::{sync::Arc, time::Duration};
    let hub = Arc::new(kotoyose_server::child_hub::ChildHub::default());
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    hub.register_child("child", tx);
    for kind in [
        "quota_result",
        "quota_error",
        "status_error",
        "status_result",
    ] {
        let requester = hub.clone();
        let pending = tokio::spawn(async move {
            requester
                .request_control_typed(
                    "child",
                    "quota",
                    json!({}),
                    Duration::from_secs(30),
                    Some("quota_cancel"),
                )
                .await
        });
        let request = rx.recv().await.unwrap();
        let payload = json!({"auth":"ok","quota":[]});
        hub.handle_incoming_frame(
            "child",
            Frame {
                stream: request.stream,
                kind: kind.into(),
                payload: payload.clone(),
            },
        )
        .await
        .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(1), pending)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(reply, (kind.to_owned(), payload));
    }
    let requester = hub.clone();
    let pending = tokio::spawn(async move {
        requester
            .request_control("child", "status", json!({}))
            .await
    });
    let request = rx.recv().await.unwrap();
    hub.handle_incoming_frame(
        "child",
        Frame {
            stream: request.stream,
            kind: "status_result".into(),
            payload: json!({"state":"logged_in"}),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        pending.await.unwrap().unwrap(),
        json!({"state":"logged_in"})
    );
    let error = hub
        .request_control_typed(
            "child",
            "quota",
            json!({}),
            Duration::from_millis(1),
            Some("quota_cancel"),
        )
        .await;
    assert!(matches!(
        error,
        Err(kotoyose_runtime::RuntimeError::Timeout)
    ));
    let request = rx.recv().await.unwrap();
    let cancel = rx.recv().await.unwrap();
    assert_eq!(cancel.kind, "quota_cancel");
    assert_eq!(cancel.stream, request.stream);
}

#[tokio::test]
async fn child_quota_falls_back_to_status_and_cache_is_invalidated() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let mut config = ConfigV2::default();
    let mut connection = conn("grok-build", json!({"kind":"subscription"}));
    connection.on = Placement::Child("win".into());
    connection.show_quota = true;
    config.connections.insert("grok".into(), connection);
    let state = AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel::<kotoyose_protocol::Frame>(8);
    let session = state.child_hub.register_child("win", tx);
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let hub = state.child_hub.clone();
    let responder = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            seen.fetch_add(1, Ordering::SeqCst);
            assert_eq!(frame.payload["provider"], "grok");
            assert_eq!(frame.payload["profile"], "grok-build");
            let (kind, payload) = if frame.kind == "quota" {
                assert_eq!(
                    frame.payload["command"],
                    json!(kotoyose_runtime::quota::pinned_quota_command("grok"))
                );
                ("quota_error", json!({"message":"unavailable"}))
            } else {
                assert_eq!(frame.kind, "status");
                assert_eq!(frame.payload["command"], json!(["models"]));
                ("status_result", json!({"state":"logged_in"}))
            };
            hub.handle_incoming_frame(
                "win",
                kotoyose_protocol::Frame {
                    stream: frame.stream,
                    kind: kind.into(),
                    payload,
                },
            )
            .await
            .unwrap();
        }
    });
    let app = build_router(state.clone());
    for _ in 0..2 {
        let (_, body) = request(&app, "GET", "/admin/connections", json!({}), false).await;
        let status = &body["connections"][0]["state"];
        assert_eq!(status["auth"], "ok");
        assert_eq!(status["quota"], json!([]));
        assert_eq!(status["child_state"], "online");
    }
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert_eq!(
        request(
            &app,
            "POST",
            "/admin/connections/grok/probe",
            json!({}),
            true
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(count.load(Ordering::SeqCst), 4);
    assert_eq!(
        request(&app, "POST", "/admin/connections/refresh", json!({}), true)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(count.load(Ordering::SeqCst), 6);
    state.child_hub.disconnect("win", &session);
    let (_, body) = request(&app, "GET", "/admin/connections", json!({}), false).await;
    assert_ne!(body["connections"][0]["state"]["child_state"], "online");
    assert_eq!(count.load(Ordering::SeqCst), 6);
    responder.abort();
}

#[tokio::test]
async fn console_config_returns_native_v2_library_shapes() {
    let mut config = ConfigV2::default();
    config.mcps.insert("stdio".into(), serde_json::from_value(json!({"type":"stdio","command":"mcp","args":["--stdio"],"env":{"TOKEN":"secret:token"}})).unwrap());
    config.mcps.insert(
        "http".into(),
        serde_json::from_value(json!({"type":"http","url":"https://mcp.invalid","headers":{}}))
            .unwrap(),
    );
    config.prompts.insert(
        "prompt".into(),
        serde_json::from_value(json!({"path":"/prompt.md","description":"prompt"})).unwrap(),
    );
    config.skills.insert(
        "skill".into(),
        serde_json::from_value(json!({"path":"/SKILL.md","description":"skill"})).unwrap(),
    );
    let expected = serde_json::to_value(&config).unwrap();
    let app = build_router(AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    ));
    let (status, body) = request(&app, "GET", "/admin/config", json!({}), false).await;
    assert_eq!(status, StatusCode::OK);
    for field in [
        "version", "aliases", "pools", "clients", "mcps", "prompts", "skills",
    ] {
        assert_eq!(body[field], expected[field], "{field}");
    }
    assert!(body["mcps"]["stdio"].get("server").is_none());
    assert!(body.get("route_sanctions").is_none());
}

#[tokio::test]
async fn mcp_and_config_secrets_are_masked_and_references_report_usage() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = SecretStore::new(dir.path().join("secrets.json"), [7; 32]);
    secrets.set("shared", "private-value", None).unwrap();
    secrets.set("unused", "unused-value", None).unwrap();
    let mut config = ConfigV2::default();
    config.connections.insert(
        "client".into(),
        conn("claude", json!({"kind":"api_key","secret":"shared"})),
    );
    config.mcps.insert("local".into(), serde_json::from_value(json!({"type":"stdio","command":"mcp","env":{"API_KEY":"inline-secret","API_TOKEN":"secret:shared","ORDINARY":"visible"}})).unwrap());
    config.mcps.insert("remote".into(), serde_json::from_value(json!({"type":"http","url":"https://example.invalid","headers":{"Authorization":"Bearer private","X-API-KEY":"secret:shared"}})).unwrap());
    config.settings.insert(
        "nested".into(),
        serde_yaml_ng::from_str("access_token: secret:shared\npassword: inline-password").unwrap(),
    );
    let app = build_router(AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", Some("test-token".into())),
        Some(secrets),
    ));
    let auth_get = |path: &str| {
        let app = app.clone();
        let path = path.to_owned();
        async move {
            let req = Request::builder()
                .method("GET")
                .uri(format!("http://localhost{path}"))
                .header("authorization", "Basic YWRtaW46dGVzdC10b2tlbg==")
                .body(Body::empty())
                .unwrap();
            let response = app.oneshot(req).await.unwrap();
            let status = response.status();
            let data = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice::<Value>(&data).unwrap())
        }
    };
    for path in ["/admin/config", "/admin/mcps"] {
        let (status, value) = auth_get(path).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["mcps"]["local"]["env"]["API_KEY"], "***");
        assert_eq!(value["mcps"]["local"]["env"]["API_TOKEN"], "secret:shared");
        assert_eq!(value["mcps"]["remote"]["headers"]["Authorization"], "***");
        assert!(!value.to_string().contains("inline-password"));
    }
    let (status, value) = auth_get("/admin/secrets").await;
    assert_eq!(status, StatusCode::OK);
    let shared = value["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "shared")
        .unwrap();
    assert_eq!(
        shared["used_by"],
        json!([
            "connections.client",
            "mcps.local",
            "mcps.remote",
            "settings.nested"
        ])
    );
    let unused = value["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "unused")
        .unwrap();
    assert_eq!(unused["used_by"], json!([]));
}

#[tokio::test]
async fn put_mcp_preserves_masked_secrets_and_rejects_unknown_placeholders() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    let mut config = ConfigV2::default();
    config.mcps.insert("local".into(), serde_json::from_value(json!({"type":"stdio","command":"mcp","args":["--old"],"env":{"API_KEY":"original-secret"}})).unwrap());
    config.mcps.insert("remote".into(), serde_json::from_value(json!({"type":"http","url":"https://example.invalid","headers":{"Authorization":"original-header"}})).unwrap());
    let state = AppState::new(
        config,
        Some(path.clone()),
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    let app = build_router(state.clone());

    let edited = json!({"type":"stdio","command":"mcp","args":["--new"],"env":{"API_KEY":"***"}});
    assert_eq!(
        request(&app, "PUT", "/admin/mcps/local", edited.clone(), false)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(&app, "PUT", "/admin/mcps/local", edited.clone(), true)
            .await
            .0,
        StatusCode::OK
    );
    let expected = json!({"type":"stdio","command":"mcp","args":["--new"],"env":{"API_KEY":"original-secret"}});
    assert_eq!(
        serde_json::to_value(&state.config.read().await.mcps["local"]).unwrap(),
        expected
    );

    // Http と Sse は同じ headers を引き継ぐ。
    let remote =
        json!({"type":"sse","url":"https://example.invalid/sse","headers":{"Authorization":"***"}});
    assert_eq!(
        request(&app, "PUT", "/admin/mcps/remote", remote, true)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        serde_json::to_value(&state.config.read().await.mcps["remote"]).unwrap()["headers"]["Authorization"],
        "original-header"
    );

    let before = state.config.read().await.clone();
    let saved = std::fs::read_to_string(&path).unwrap();
    for (name, body) in [
        ("brand-new", edited),
        (
            "local",
            json!({"type":"stdio","command":"mcp","env":{"API_KEY":"***","NEW_KEY":"***"}}),
        ),
        (
            "local",
            json!({"type":"http","url":"https://example.invalid","headers":{"API_KEY":"***"}}),
        ),
    ] {
        let (status, error) =
            request(&app, "PUT", &format!("/admin/mcps/{name}"), body, true).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            error
                .to_string()
                .contains("masked placeholder '***' has no existing value to preserve")
        );
    }
    assert_eq!(
        request(
            &app,
            "PUT",
            "/admin/mcps/local",
            json!({"type":"stdio","command":" ","env":{"API_KEY":"***"}}),
            true
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(*state.config.read().await, before);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    let persisted = ConfigV2::from_yaml_str(&saved).unwrap();
    assert_eq!(
        serde_json::to_value(&persisted.mcps["local"]).unwrap(),
        expected
    );
}

#[tokio::test]
async fn migrated_claude_subscription_uses_existing_secret_without_reentry() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = SecretStore::new(dir.path().join("secrets.json"), [7; 32]);
    secrets
        .set("v1-oauth", "existing-v1-token", Some("subscription"))
        .unwrap();
    let mut config = ConfigV2::default();
    config.connections.insert(
        "migrated".into(),
        conn("claude", json!({"kind":"subscription"})),
    );
    config.settings.insert(
        "migration_v1_subscription_secrets".into(),
        serde_yaml_ng::from_str("migrated: secret:v1-oauth").unwrap(),
    );
    let state = AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        Some(secrets),
    );
    let app = build_router(state);
    let (status, value) = request(&app, "GET", "/admin/connections", json!({}), false).await;
    assert_eq!(status, StatusCode::OK);
    let row = value["connections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "migrated")
        .unwrap();
    assert_eq!(row["state"]["auth"], "ok");
    assert_eq!(row["state"]["quota"], json!([]));
    assert!(!value.to_string().contains("existing-v1-token"));
}

#[tokio::test]
async fn interactive_child_login_enforces_csrf_conflicts_validation_and_stream_lifecycle() {
    use kotoyose_protocol::Frame;
    let mut config = ConfigV2::default();
    let mut connection = conn("anthropic", json!({"kind":"subscription"}));
    connection.on = Placement::Child("desktop".into());
    config.connections.insert("interactive".into(), connection);
    let state = AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    let app = build_router(state.clone());
    let (outbox, mut received) = tokio::sync::mpsc::channel(16);
    state.child_hub.register_child("desktop", outbox);
    let path = "/admin/connections/interactive/login";
    assert_eq!(
        request(&app, "POST", path, json!({}), false).await.0,
        StatusCode::FORBIDDEN
    );
    let child_state = state.clone();
    let child = tokio::spawn(async move {
        let start = received.recv().await.unwrap();
        assert_eq!(start.kind, "login");
        assert_eq!(
            start.payload["command"],
            json!(["auth", "login", "--claudeai"])
        );
        child_state
            .child_hub
            .handle_incoming_frame(
                "desktop",
                Frame {
                    stream: start.stream,
                    kind: "login_output".into(),
                    payload: json!({"url":"https://claude.ai/oauth/authorize","user_code":null}),
                },
            )
            .await
            .unwrap();
        let input = received.recv().await.unwrap();
        assert_eq!(input.stream, start.stream);
        assert_eq!(input.kind, "login_input");
        assert_eq!(input.payload["code"], "accepted-code");
        child_state
            .child_hub
            .handle_incoming_frame(
                "desktop",
                Frame {
                    stream: start.stream,
                    kind: "login_exit".into(),
                    payload: json!({"returncode":0,"success":true}),
                },
            )
            .await
            .unwrap();
        received
    });
    let (status, started) = request(&app, "POST", path, json!({}), true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(started["status"], "awaiting_code");
    assert_eq!(started["flow"], "paste_code");
    assert_eq!(started["url"], "https://claude.ai/oauth/authorize");
    let (status, conflict) = request(&app, "POST", path, json!({}), true).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict["session"], started);
    assert_eq!(conflict["detail"], "login already in progress");
    let session_path = format!("{path}/{}", started["session_id"].as_str().unwrap());
    let code_path = format!("{session_path}/code");
    assert_eq!(
        request(
            &app,
            "POST",
            &code_path,
            json!({"code":"accepted-code"}),
            false
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    for invalid in ["", "has space", "line\ninjection"] {
        assert_eq!(
            request(&app, "POST", &code_path, json!({"code":invalid}), true)
                .await
                .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        request(&app, "DELETE", &session_path, json!({}), false)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(
            &app,
            "POST",
            &code_path,
            json!({"code":"accepted-code"}),
            true
        )
        .await
        .0,
        StatusCode::OK
    );
    let mut received = child.await.unwrap();
    for _ in 0..20 {
        let (_, snapshot) = request(&app, "GET", &session_path, json!({}), false).await;
        if snapshot["status"] == "succeeded" {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        request(&app, "GET", &session_path, json!({}), false)
            .await
            .1["status"],
        "succeeded"
    );
    assert_eq!(
        request(&app, "GET", &format!("{path}/unknown"), json!({}), false)
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    let cancel_state = state.clone();
    let cancel_child = tokio::spawn(async move {
        let start = received.recv().await.unwrap();
        assert_eq!(start.kind, "login");
        cancel_state
            .child_hub
            .handle_incoming_frame(
                "desktop",
                Frame {
                    stream: start.stream,
                    kind: "login_output".into(),
                    payload: json!({"url":"https://claude.com/oauth"}),
                },
            )
            .await
            .unwrap();
        let cancel = received.recv().await.unwrap();
        assert_eq!(cancel.stream, start.stream);
        assert_eq!(cancel.kind, "login_cancel");
    });
    let (status, next) = request(&app, "POST", path, json!({}), true).await;
    assert_eq!(status, StatusCode::OK);
    let next_path = format!("{path}/{}", next["session_id"].as_str().unwrap());
    assert_eq!(
        request(&app, "DELETE", &next_path, json!({}), true).await.1["status"],
        "cancelled"
    );
    cancel_child.await.unwrap();
    assert_eq!(
        request(&app, "GET", &next_path, json!({}), false).await.1["status"],
        "cancelled"
    );
}

/// 応答を `release` まで保留する API。probe を待たないことと、起動回数を確かめる。
struct HeldApi {
    base_url: String,
    hits: Arc<AtomicUsize>,
    status: Arc<AtomicU16>,
    release: Arc<Semaphore>,
}

async fn held_api() -> HeldApi {
    let hits = Arc::new(AtomicUsize::new(0));
    let status = Arc::new(AtomicU16::new(200));
    let release = Arc::new(Semaphore::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let handler = {
        let (hits, status, release) = (hits.clone(), status.clone(), release.clone());
        move || async move {
            hits.fetch_add(1, Ordering::SeqCst);
            release.acquire().await.unwrap().forget();
            StatusCode::from_u16(status.load(Ordering::SeqCst)).unwrap()
        }
    };
    tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(handler))
            .await
            .unwrap();
    });
    HeldApi {
        base_url,
        hits,
        status,
        release,
    }
}

fn held_state(api: &HeldApi) -> (Arc<AppState>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let secrets = SecretStore::new(dir.path().join("secrets.json"), [7; 32]);
    secrets.set("present", "hidden-value", None).unwrap();
    let mut config = ConfigV2::default();
    let mut api_key = conn(
        "openai",
        json!({"kind":"api_key","secret":"present","base_url":api.base_url}),
    );
    api_key.driver = kotoyose_domain::Driver::Openai;
    config.connections.insert("held".into(), api_key);
    let state = AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        Some(secrets),
    );
    (state, dir)
}

/// probe を待つ実装なら、保留中の応答でタイムアウトする。
async fn immediately(app: &Router, method: &str, path: &str) -> Value {
    let (status, body) = tokio::time::timeout(
        Duration::from_secs(2),
        request(app, method, path, json!({}), method == "POST"),
    )
    .await
    .expect("handler must not wait for a probe");
    assert_eq!(status, StatusCode::OK);
    body
}

async fn converged(app: &Router, id: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let body = immediately(app, "GET", "/admin/connections?cached=1").await;
            let row = connection(&body, id);
            if row["state"]["checking"] == false {
                return row.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("background probe must complete")
}

fn connection<'a>(body: &'a Value, id: &str) -> &'a Value {
    body["connections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap()
}

async fn wait_for_hits(api: &HeldApi, expected: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while api.hits.load(Ordering::SeqCst) < expected {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("probe must start");
}

#[tokio::test]
async fn cached_connections_return_before_probing_and_converge_in_the_background() {
    let api = held_api().await;
    let (state, _dir) = held_state(&api);
    let app = build_router(state);
    for _ in 0..3 {
        let body = immediately(&app, "GET", "/admin/connections?cached=1").await;
        let row = connection(&body, "held");
        assert_eq!(row["provider"], "openai");
        assert_eq!(row["state"]["checking"], true);
        assert_eq!(row["state"]["auth"], "unknown");
        assert_eq!(row["state"]["quota"], json!([]));
        assert!(row["state"]["cli_version"].is_null());
        assert!(row["state"]["checked_at"].is_null());
    }
    wait_for_hits(&api, 1).await;
    api.release.add_permits(1);
    let row = converged(&app, "held").await;
    assert_eq!(row["state"]["auth"], "ok");
    assert!(row["state"]["checked_at"].is_string());
    // 同時の要求は 1 回の probe にまとめ、新しい値がある間は再実行しない。
    assert_eq!(api.hits.load(Ordering::SeqCst), 1);
    let synchronous = immediately(&app, "GET", "/admin/connections").await;
    assert_eq!(connection(&synchronous, "held")["state"]["checking"], false);
    assert_eq!(api.hits.load(Ordering::SeqCst), 1);
    let invalid = Request::get("/admin/connections?cached=maybe")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.oneshot(invalid).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn async_refresh_keeps_the_previous_status_while_probing_again() {
    let api = held_api().await;
    let (state, _dir) = held_state(&api);
    let app = build_router(state);
    api.release.add_permits(1);
    let (_, body) = request(&app, "GET", "/admin/connections", json!({}), false).await;
    assert_eq!(connection(&body, "held")["state"]["auth"], "ok");
    assert_eq!(
        request(
            &app,
            "POST",
            "/admin/connections/refresh?async=1",
            json!({}),
            false
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(api.hits.load(Ordering::SeqCst), 1);
    api.status.store(401, Ordering::SeqCst);
    for _ in 0..2 {
        let body = immediately(&app, "POST", "/admin/connections/refresh?async=1").await;
        let row = connection(&body, "held");
        assert_eq!(row["state"]["checking"], true);
        assert_eq!(row["state"]["auth"], "ok");
    }
    wait_for_hits(&api, 2).await;
    api.release.add_permits(1);
    let row = converged(&app, "held").await;
    assert_eq!(row["state"]["auth"], "logged_out");
    assert_eq!(api.hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn warmup_fills_the_cache_before_the_first_console_request() {
    let api = held_api().await;
    let (state, _dir) = held_state(&api);
    tokio::time::timeout(
        Duration::from_secs(2),
        kotoyose_server::warm_provider_cache(state.clone()),
    )
    .await
    .expect("warmup must not wait for a probe");
    wait_for_hits(&api, 1).await;
    api.release.add_permits(1);
    let app = build_router(state);
    assert_eq!(converged(&app, "held").await["state"]["auth"], "ok");
    assert_eq!(api.hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cached_child_connections_report_presence_without_waiting_for_the_child() {
    use kotoyose_protocol::Frame;
    let mut config = ConfigV2::default();
    let mut remote = conn("codex", json!({"kind":"subscription"}));
    remote.on = Placement::Child("desktop".into());
    config.connections.insert("remote".into(), remote);
    let state = AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    let app = build_router(state.clone());
    let body = immediately(&app, "GET", "/admin/connections?cached=1").await;
    let offline = &connection(&body, "remote")["state"];
    assert_eq!(offline["child"], "desktop");
    assert_eq!(offline["child_state"], "waiting");
    assert_eq!(offline["auth"], "unknown");
    assert_eq!(offline["checking"], false);
    assert_eq!(offline["quota"], json!([]));
    assert!(offline.get("last_heartbeat").is_some());

    let (tx, mut frames) = tokio::sync::mpsc::channel(4);
    let session = state.child_hub.register_child("desktop", tx);
    let body = immediately(&app, "GET", "/admin/connections?cached=1").await;
    let online = &connection(&body, "remote")["state"];
    assert_eq!(online["child_state"], "online");
    assert_eq!(online["checking"], true);
    assert_eq!(online["auth"], "unknown");
    let frame = tokio::time::timeout(Duration::from_secs(5), frames.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(frame.kind, "quota");
    state
        .child_hub
        .handle_incoming_frame(
            "desktop",
            Frame {
                stream: frame.stream,
                kind: "quota_result".into(),
                payload: json!({"auth":"ok","quota":[]}),
            },
        )
        .await
        .unwrap();
    let row = converged(&app, "remote").await;
    assert_eq!(row["state"]["auth"], "ok");
    assert_eq!(row["state"]["child_state"], "online");
    assert!(frames.try_recv().is_err(), "only one probe per connection");

    state.child_hub.disconnect("desktop", &session);
    let body = immediately(&app, "POST", "/admin/connections/refresh?async=1").await;
    let state = &connection(&body, "remote")["state"];
    assert_eq!(state["child_state"], "waiting");
    assert_eq!(state["checking"], false);
}
