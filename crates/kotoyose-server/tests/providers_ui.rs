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
    let secret_dir = tempfile::tempdir().unwrap();
    let secrets = SecretStore::new(secret_dir.path().join("secrets.json"), [7; 32]);
    secrets.set("present", "hidden-value", None).unwrap();
    for (id, secret) in [("key-ok", "present"), ("key-missing", "absent")] {
        let mut c = conn("claude", json!({"kind":"api_key","secret":secret}));
        c.driver = kotoyose_domain::Driver::Openai;
        config.connections.insert(id.into(), c);
    }
    config.connections.insert(
        "env-key".into(),
        conn("openai", json!({"kind":"api_key","env":"PATH"})),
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
    assert_eq!(row("codex")["state"]["auth"], "logged_in");
    assert_eq!(row("key-ok")["state"]["auth"], "ok");
    assert_eq!(row("key-missing")["state"]["auth"], "missing");
    assert_eq!(row("env-key")["state"]["auth"], "ok");
    assert_eq!(row("endpoint")["state"]["auth"], "ok");
    assert_eq!(row("endpoint")["endpoint"], "http://localhost:9");
    assert!(!body.to_string().contains("hidden-value"));
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let session = state.child_hub.register_child("win", tx);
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
        assert_eq!(body["connection"]["state"]["auth"], "logged_in");
    }
    std::fs::remove_file(dir.path().join("auth.json")).unwrap();
    assert_eq!(
        request(
            &app,
            "POST",
            "/admin/connections/codex/refresh",
            json!({}),
            true
        )
        .await
        .1["state"]["auth"],
        "logged_out"
    );
    let (_, body) = request(&app, "GET", "/admin/config", json!({}), false).await;
    assert_eq!(body["connections"]["agy-cli"]["on"], "child:win");
    assert_eq!(body["routes"]["win-route"]["driver"], "cli.acp");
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
        request(&app, "PUT", "/admin/connections/new", body, true)
            .await
            .0,
        StatusCode::OK
    );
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
}
