use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use kotoyose_domain::{
    Alias, AuthConfig, ConfigV2, Connection, DataPolicy, Driver, Placement, Pool,
};
use kotoyose_server::{AdminAuthConfig, AppState, build_router, console_version};
use kotoyose_storage::{InteractionRecord, SecretStore, StoragePool};
use serde_json::{Value, json};
use tower::ServiceExt;

const USER: &str = "kotoyose-service";
const PASS: &str = "test-token";

fn app_state(config: ConfigV2, secrets: Option<SecretStore>) -> Arc<AppState> {
    AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new(USER, Some(PASS.into())),
        secrets,
    )
}

fn router(state: Arc<AppState>) -> axum::Router {
    build_router(state)
}

fn basic(user: &str, password: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{user}:{password}")))
}

fn admin(method: &str, path: &str, body: Option<Value>, csrf: bool) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("authorization", basic(USER, PASS))
        .header("origin", "http://localhost");
    if csrf {
        builder = builder.header("x-kotoyose-admin", "1");
    }
    match body {
        Some(body) => {
            let bytes = serde_json::to_vec(&body).expect("json");
            builder
                .header("content-type", "application/json")
                .header("content-length", bytes.len())
                .body(Body::from(bytes))
                .expect("request")
        }
        None => builder.body(Body::empty()).expect("request"),
    }
}

fn bearer(token: &str, path: &str) -> Request<Body> {
    Request::builder()
        .uri(format!("http://localhost{path}"))
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("request")
}

async fn send(app: &axum::Router, request: Request<Body>) -> Response<Body> {
    app.clone()
        .oneshot(request)
        .await
        .expect("router accepted the request")
}

async fn body_bytes(response: Response<Body>) -> Vec<u8> {
    response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec()
}

async fn body_text(response: Response<Body>) -> String {
    String::from_utf8(body_bytes(response).await).expect("utf-8 body")
}

async fn body_json(response: Response<Body>) -> Value {
    serde_json::from_slice(&body_bytes(response).await).expect("json body")
}

fn fixture() -> ConfigV2 {
    let mut config = ConfigV2::default();
    config.connections.insert(
        "demo".into(),
        Connection {
            driver: Driver::Openai,
            auth: AuthConfig::LocalLlm {
                base_url: "http://127.0.0.1:9".into(),
            },
            on: Placement::Local,
            provider: None,
            data_policy: DataPolicy::NoTraining,
            show_quota: true,
        },
    );
    config.aliases.insert(
        "fast".into(),
        Alias {
            connection: "demo".into(),
            model: "fast-model".into(),
            ..Alias::default()
        },
    );
    config.aliases.insert(
        "slow".into(),
        Alias {
            connection: "demo".into(),
            model: "slow-model".into(),
            ..Alias::default()
        },
    );
    // combo は client の aliases に書けず、alias 経由でだけ呼べる。
    for model in ["openai/fast-model", "openai/slow-model"] {
        config
            .models
            .insert(model.into(), kotoyose_domain::ModelOverride::default());
    }
    config.places.insert(
        "host".into(),
        kotoyose_domain::Place {
            on: kotoyose_domain::Machine::Host,
            isolation: Default::default(),
            cwd: None,
            roots: Vec::new(),
            description: None,
        },
    );
    config.pools.insert(
        "bundle-combo".into(),
        Pool {
            candidates: ["openai/fast-model", "openai/slow-model"]
                .map(|model| kotoyose_domain::ComboCandidate {
                    model: model.into(),
                    effort: None,
                })
                .into(),
            ..Pool::default()
        },
    );
    config.aliases.insert(
        "bundle".into(),
        Alias {
            compose: Some(kotoyose_domain::Compose {
                model: "bundle-combo".into(),
                effort: None,
                toolset: None,
                place: "host".into(),
                // client の上限は Read。既定の編集系 preset では一覧に出ない。
                approval: Some(kotoyose_domain::approval::PresetId::ReadOnly),
            }),
            ..Alias::default()
        },
    );
    config.validate().expect("fixture config");
    config
}

fn client_body(aliases: &[&str], scopes: &[&str]) -> Value {
    json!({
        "aliases": aliases,
        "places": ["local"],
        "max_surface": "read",
        "allow_full": false,
        "scopes": scopes,
        "workspace_roots": ["/tmp"],
    })
}

async fn seed(state: &AppState, key: &str, conversation: &str, prompt: &str) {
    let id = state
        .sessions
        .record_received(InteractionRecord {
            conversation_key: Some(conversation.into()),
            api_key_name: Some(key.into()),
            prompt: prompt.into(),
            model: "fast-model".into(),
            ..InteractionRecord::default()
        })
        .await
        .expect("record");
    assert!(
        state
            .sessions
            .record_completed(id, "done", Some(3), Some(4))
            .await
            .expect("complete")
    );
}

fn model_ids(payload: &Value) -> BTreeSet<String> {
    payload["data"]
        .as_array()
        .expect("data")
        .iter()
        .map(|row| row["id"].as_str().expect("id").to_owned())
        .collect()
}

fn cookie_from(response: &Response<Body>) -> String {
    let raw = response
        .headers()
        .get("set-cookie")
        .expect("set-cookie")
        .to_str()
        .expect("cookie header");
    let pair = raw.split(';').next().expect("cookie pair");
    let (_, value) = pair.split_once('=').expect("cookie value");
    format!("kotoyose_admin_session={value}")
}

#[tokio::test]
async fn health_returns_ok() {
    let app = router(app_state(ConfigV2::default(), None));
    let response = send(
        &app,
        Request::builder()
            .uri("http://localhost/health")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let payload = body_json(response).await;
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn admin_auth_basic_cookie_and_csrf() {
    let app = router(app_state(ConfigV2::default(), None));

    let anonymous = send(
        &app,
        Request::builder()
            .uri("http://localhost/admin/session")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    let authed = send(&app, admin("GET", "/admin/session", None, false)).await;
    assert_eq!(authed.status(), StatusCode::OK);
    let payload = body_json(authed).await;
    assert_eq!(payload["user"], USER);
    assert!(payload["expires_at"].is_null());

    let csrf = send(
        &app,
        admin(
            "PUT",
            "/admin/clients/narrow",
            Some(client_body(&["fast"], &[])),
            false,
        ),
    )
    .await;
    assert_eq!(csrf.status(), StatusCode::FORBIDDEN);
    let detail = body_json(csrf).await;
    assert_eq!(detail["detail"], "CSRF verification failed");

    let login = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("http://localhost/admin/login")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({
                    "username": USER,
                    "password": PASS,
                    "next": "/admin/ui",
                }))
                .expect("json"),
            ))
            .expect("request"),
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = cookie_from(&login);
    let login_body = body_json(login).await;
    assert_eq!(login_body["user"], USER);
    assert_eq!(login_body["next"], "/admin/ui");

    let session = send(
        &app,
        Request::builder()
            .uri("http://localhost/admin/session")
            .header("cookie", cookie)
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(session.status(), StatusCode::OK);
    let session_body = body_json(session).await;
    assert_eq!(session_body["user"], USER);
    assert!(session_body["expires_at"].is_string());
}

#[tokio::test]
async fn login_page_has_the_mark_as_its_favicon_before_sign_in() {
    let app = router(app_state(ConfigV2::default(), None));
    let page = send(
        &app,
        Request::builder()
            .uri("http://localhost/admin/login")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    let html = body_text(page).await;
    assert!(html.contains("/admin/login/favicon.svg?v="), "{html}");
    assert!(html.contains("class=\"brand-mark\""), "{html}");

    let icon = send(
        &app,
        Request::builder()
            .uri("http://localhost/admin/login/favicon.svg")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(icon.status(), StatusCode::OK);
    assert_eq!(icon.headers()["content-type"], "image/svg+xml");
    assert!(body_text(icon).await.starts_with("<svg"));
}

#[tokio::test]
async fn console_assets_use_content_hash() {
    let app = router(app_state(ConfigV2::default(), None));
    let login = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("http://localhost/admin/login")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({"username": USER, "password": PASS})).expect("json"),
            ))
            .expect("request"),
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = cookie_from(&login);

    let ui = send(
        &app,
        Request::builder()
            .uri("http://localhost/admin/ui")
            .header("cookie", &cookie)
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(ui.status(), StatusCode::OK);
    let html = body_text(ui).await;
    let asset_base = format!("/admin/ui/console/{}", console_version());
    assert!(html.contains(&asset_base), "{html}");
    assert!(!html.contains("__ASSET_BASE__"));

    let script = send(
        &app,
        Request::builder()
            .uri(format!(
                "http://localhost{asset_base}/js/pages/chat/index.js"
            ))
            .header("cookie", &cookie)
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(script.status(), StatusCode::OK);
    assert_eq!(
        script
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/javascript")
    );
    let source = body_text(script).await;
    assert!(source.contains("import"));

    let stale = send(
        &app,
        Request::builder()
            .uri("http://localhost/admin/ui/console/deadbeefdead/js/pages/chat/index.js")
            .header("cookie", cookie)
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(stale.status(), StatusCode::NOT_FOUND);

    let redirected = send(
        &app,
        Request::builder()
            .uri("http://localhost/admin/ui")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(redirected.status(), StatusCode::FOUND);
    let location = redirected
        .headers()
        .get("location")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    assert!(location.starts_with("/admin/login?next="), "{location}");
}

#[tokio::test]
async fn client_api_key_scopes_models_and_sessions() {
    let state = app_state(fixture(), None);
    let app = router(state.clone());

    let narrow = send(
        &app,
        admin(
            "PUT",
            "/admin/clients/narrow",
            Some(client_body(&["fast"], &["sessions:export"])),
            true,
        ),
    )
    .await;
    let narrow_status = narrow.status();
    let narrow_text = body_text(narrow).await;
    assert_eq!(narrow_status, StatusCode::OK, "{narrow_text}");

    let wide = send(
        &app,
        admin(
            "PUT",
            "/admin/clients/wide",
            Some(client_body(&["bundle", "fast", "slow"], &[])),
            true,
        ),
    )
    .await;
    let wide_status = wide.status();
    let wide_text = body_text(wide).await;
    assert_eq!(wide_status, StatusCode::OK, "{wide_text}");

    let narrow_key = send(
        &app,
        admin(
            "POST",
            "/admin/api-keys",
            Some(json!({"name": "narrow-key", "client": "narrow"})),
            true,
        ),
    )
    .await;
    assert_eq!(narrow_key.status(), StatusCode::OK);
    let narrow_body = body_json(narrow_key).await;
    let narrow_token = narrow_body["key"].as_str().expect("token").to_owned();
    assert_eq!(narrow_body["client"], "narrow");
    assert!(!narrow_body["prefix"].as_str().unwrap_or("").is_empty());

    let wide_key = send(
        &app,
        admin(
            "POST",
            "/admin/api-keys",
            Some(json!({"name": "wide-key", "client": "wide"})),
            true,
        ),
    )
    .await;
    assert_eq!(wide_key.status(), StatusCode::OK);
    let wide_token = body_json(wide_key).await["key"]
        .as_str()
        .expect("token")
        .to_owned();

    let narrow_models = body_json(send(&app, bearer(&narrow_token, "/v1/models")).await).await;
    assert_eq!(model_ids(&narrow_models), BTreeSet::from(["fast".into()]));
    let wide_models = body_json(send(&app, bearer(&wide_token, "/v1/models")).await).await;
    assert_eq!(
        model_ids(&wide_models),
        BTreeSet::from(["bundle".into(), "fast".into(), "slow".into()])
    );
    // combo の名前そのものは呼べず、client の aliases にも書けない。
    let direct = Request::builder()
        .method("POST")
        .uri("http://localhost/v1/chat/completions")
        .header("authorization", format!("Bearer {wide_token}"))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"model": "bundle-combo", "messages": [{"role": "user", "content": "hi"}]})
                .to_string(),
        ))
        .expect("request");
    assert_eq!(send(&app, direct).await.status(), StatusCode::NOT_FOUND);
    let listed = send(
        &app,
        admin(
            "PUT",
            "/admin/clients/combo",
            Some(client_body(&["bundle-combo"], &[])),
            true,
        ),
    )
    .await;
    assert_eq!(listed.status(), StatusCode::UNPROCESSABLE_ENTITY);

    seed(&state, "narrow-key", "conv-narrow", "only-narrow").await;
    seed(&state, "wide-key", "conv-wide", "only-wide").await;
    let titled = send(
        &app,
        admin(
            "PUT",
            "/admin/sessions/title",
            Some(json!({"conversation_key": "conv-narrow", "title": "Named chat"})),
            true,
        ),
    )
    .await;
    assert_eq!(titled.status(), StatusCode::OK);

    let listed = body_json(send(&app, bearer(&narrow_token, "/v1/sessions")).await).await;
    let keys: Vec<&str> = listed["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|row| row["conversation_key"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(keys, vec!["conv-narrow"]);
    assert!(!listed.to_string().contains("only-wide"));

    let own = body_json(send(&app, bearer(&narrow_token, "/v1/sessions/conv-narrow")).await).await;
    assert_eq!(own["title"], "Named chat");
    assert_eq!(own["custom_title"], "Named chat");
    assert_eq!(own["turns"][0]["prompt"], "only-narrow");

    let foreign =
        body_json(send(&app, bearer(&narrow_token, "/v1/sessions/conv-wide")).await).await;
    assert!(foreign["title"].is_null());
    assert!(foreign["custom_title"].is_null());
    assert_eq!(foreign["turns"].as_array().map(Vec::len), Some(0));
    assert!(!foreign.to_string().contains("only-wide"));

    let exported = body_json(send(&app, bearer(&narrow_token, "/v1/sessions/export")).await).await;
    assert_eq!(exported["schema_version"], "1");
    assert_eq!(exported["items"][0]["prompt"], "only-narrow");
    assert!(!exported.to_string().contains("only-wide"));
    let denied = send(&app, bearer(&wide_token, "/v1/sessions/export")).await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    let blocked = send(&app, admin("DELETE", "/admin/clients/narrow", None, true)).await;
    assert_eq!(blocked.status(), StatusCode::CONFLICT);
    assert!(body_text(blocked).await.contains("narrow-key"));

    let revoked = send(
        &app,
        admin(
            "POST",
            "/admin/api-keys/narrow-key/revoke",
            Some(json!({})),
            true,
        ),
    )
    .await;
    assert_eq!(revoked.status(), StatusCode::OK);
    let after_revoke = send(&app, bearer(&narrow_token, "/v1/models")).await;
    assert_eq!(after_revoke.status(), StatusCode::UNAUTHORIZED);

    let removed = send(
        &app,
        admin("DELETE", "/admin/api-keys/narrow-key", None, true),
    )
    .await;
    assert_eq!(removed.status(), StatusCode::OK);
    let deleted = send(&app, admin("DELETE", "/admin/clients/narrow", None, true)).await;
    assert_eq!(deleted.status(), StatusCode::OK);
}

#[tokio::test]
async fn secrets_round_trip_hides_plaintext() {
    let missing = router(app_state(ConfigV2::default(), None));
    let unavailable = send(&missing, admin("GET", "/admin/secrets", None, false)).await;
    assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);

    let dir = tempfile::tempdir().expect("tempdir");
    let store = SecretStore::new(dir.path().join("secrets.json"), [9u8; 32]);
    let app = router(app_state(ConfigV2::default(), Some(store)));
    let secret = "plaintext-secret-value";
    let created = send(
        &app,
        admin(
            "PUT",
            "/admin/secrets/db-password",
            Some(json!({"value": secret, "purpose": "database"})),
            true,
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::OK);
    let created_body = body_text(created).await;
    assert!(!created_body.contains(secret));
    assert!(created_body.contains("db-password"));

    let listed = send(&app, admin("GET", "/admin/secrets", None, false)).await;
    assert_eq!(listed.status(), StatusCode::OK);
    let listed_body = body_text(listed).await;
    assert!(!listed_body.contains(secret));
    let payload: Value = serde_json::from_str(&listed_body).expect("json");
    assert_eq!(payload["secrets"][0]["name"], "db-password");
    assert_eq!(payload["secrets"][0]["set"], true);
    assert_eq!(payload["secrets"][0]["purpose"], "database");
    assert_eq!(payload["secrets"][0]["last4"], "alue");
    assert!(payload["unmanaged"].as_array().is_some());

    let deleted = send(
        &app,
        admin("DELETE", "/admin/secrets/db-password", None, true),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);
    let after = body_json(send(&app, admin("GET", "/admin/secrets", None, false)).await).await;
    assert_eq!(after["secrets"].as_array().map(Vec::len), Some(0));
}

async fn provider_declaration_startup_warnings(config_dir: Option<String>) -> Value {
    let mut config = fixture();
    let connection = config.connections.get_mut("demo").unwrap();
    connection.driver = Driver::Codex;
    connection.on = Placement::Isolated;
    connection.auth = AuthConfig::Subscription {
        config_dir,
        home: None,
    };
    let app = router(app_state(config, None));
    let response = send(
        &app,
        admin("GET", "/admin/provider-declarations", None, false),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    body_json(response).await["startup_warnings"].clone()
}

#[tokio::test]
async fn provider_declarations_warn_about_isolated_subscription_without_config_dir() {
    assert_eq!(
        provider_declaration_startup_warnings(None).await,
        json!([
            "connection 'demo' runs isolated with subscription auth but has no config_dir; log in with the official CLI into a Kotoyose-only config_dir (see the usage guide)"
        ])
    );
}

#[tokio::test]
async fn provider_declarations_have_no_warning_when_isolated_subscription_has_config_dir() {
    assert_eq!(
        provider_declaration_startup_warnings(Some("~/.local/share/kotoyose/auth/demo".into()))
            .await,
        json!([])
    );
}

#[tokio::test]
async fn provider_declarations_offer_upload_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = app_state(ConfigV2::default(), None);
    Arc::get_mut(&mut state).unwrap().declarations_dir = dir.path().join("provider-declarations");
    // CRUD の初期状態は、実機に保存されている Host 宣言から独立させる。
    state.declarations.write().await.clear();
    let app = router(state);
    let initial = body_json(
        send(
            &app,
            admin("GET", "/admin/provider-declarations", None, false),
        )
        .await,
    )
    .await;
    let bundled_ids: Vec<_> = initial["bundled"]
        .as_array()
        .expect("bundled")
        .iter()
        .map(|row| row["id"].as_str().expect("bundled ID"))
        .collect();
    assert_eq!(
        bundled_ids,
        [
            "claude-cli",
            "codex-cli",
            "grok-build",
            "agy-cli",
            "cursor-cli"
        ]
    );
    assert_eq!(initial["declarations"].as_array().map(Vec::len), Some(0));
    for row in initial["bundled"].as_array().expect("bundled") {
        let platforms = row["platforms"].as_array().expect("platforms");
        let installers = row["official_installers"].as_array().expect("installers");
        assert_eq!(installers.len(), platforms.len());
        for platform in platforms {
            assert_eq!(platform["has_official"], true);
            assert_eq!(platform["has_pinned"], row["version"] != "official");
            assert_eq!(platform["version"], row["version"]);
        }
    }
    assert_eq!(
        initial["bundled"][1]["official_installers"]
            .as_array()
            .expect("Codex installers")
            .iter()
            .find(|installer| installer["platform"] == "windows-x64")
            .expect("Windows installer"),
        &json!({
            "platform": "windows-x64",
            "shell": "powershell",
            "url": "https://chatgpt.com/codex/install.ps1",
            "command": "powershell -ExecutionPolicy ByPass -c \"irm 'https://chatgpt.com/codex/install.ps1' | iex\"",
            "binary_name": "codex.exe",
            "binary_paths": [
                "%LOCALAPPDATA%/Programs/OpenAI/Codex/bin/codex.exe",
                "%USERPROFILE%/.codex/packages/standalone/current/bin/codex.exe",
                "%USERPROFILE%/.local/bin/codex.exe",
                "%APPDATA%/npm/codex.cmd",
            ],
            "update_mode": "reinstall",
            "update_command": "powershell -ExecutionPolicy ByPass -c \"irm 'https://chatgpt.com/codex/install.ps1' | iex\"",
        })
    );
    let claude_linux = initial["bundled"][0]["official_installers"]
        .as_array()
        .expect("Claude installers")
        .iter()
        .find(|installer| installer["platform"] == "linux-x64")
        .expect("Linux installer");
    assert_eq!(
        claude_linux["command"],
        "curl -fsSL 'https://claude.ai/install.sh' | bash"
    );
    assert_eq!(claude_linux["update_mode"], "command");
    assert_eq!(claude_linux["update_command"], "claude update");
    let no_pin = send(
        &app,
        admin(
            "POST",
            "/admin/provider-declarations/claude-cli/bump-version",
            Some(json!({"version": "1.2.3"})),
            true,
        ),
    )
    .await;
    assert_eq!(no_pin.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let cursor = initial["bundled"]
        .as_array()
        .expect("bundled")
        .iter()
        .find(|row| row["id"] == "cursor-cli")
        .expect("cursor-cli");
    assert_eq!(cursor["installed"], false);
    let document = cursor["document"].as_str().expect("document").to_owned();

    let missing = send(
        &app,
        admin(
            "POST",
            "/admin/provider-declarations/bundled/missing",
            Some(json!({})),
            true,
        ),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    let offered = send(
        &app,
        admin(
            "POST",
            "/admin/provider-declarations/bundled/cursor-cli",
            Some(json!({})),
            true,
        ),
    )
    .await;
    assert_eq!(offered.status(), StatusCode::OK);
    let offered_body = body_json(offered).await;
    assert_eq!(offered_body["declarations"][0]["id"], "cursor-cli");
    assert_eq!(
        offered_body["bundled"]
            .as_array()
            .expect("bundled")
            .iter()
            .find(|row| row["id"] == "cursor-cli")
            .expect("cursor")["installed"],
        true
    );
    assert!(offered_body["declarations"][0]["commands"].is_array());
    assert!(offered_body["declarations"][0]["artifacts"].is_array());

    let removed = send(
        &app,
        admin(
            "DELETE",
            "/admin/provider-declarations/cursor-cli",
            None,
            true,
        ),
    )
    .await;
    assert_eq!(removed.status(), StatusCode::OK);
    assert_eq!(
        body_json(removed).await["declarations"]
            .as_array()
            .map(Vec::len),
        Some(0)
    );

    let raw = document.into_bytes();
    let uploaded = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("http://localhost/admin/provider-declarations")
            .header("authorization", basic(USER, PASS))
            .header("origin", "http://localhost")
            .header("x-kotoyose-admin", "1")
            .header("content-type", "application/json")
            .header("content-length", raw.len())
            .body(Body::from(raw))
            .expect("request"),
    )
    .await;
    let uploaded_status = uploaded.status();
    let uploaded_text = body_text(uploaded).await;
    assert_eq!(uploaded_status, StatusCode::OK, "{uploaded_text}");
    let uploaded_body = body_json(
        send(
            &app,
            admin("GET", "/admin/provider-declarations", None, false),
        )
        .await,
    )
    .await;
    assert_eq!(uploaded_body["declarations"][0]["id"], "cursor-cli");
    assert_eq!(uploaded_body["declarations"][0]["display_name"], "Cursor");
    assert_eq!(
        uploaded_body["declarations"][0]["official_installers"],
        cursor["official_installers"]
    );
    assert_eq!(
        uploaded_body["declarations"][0]["platforms"],
        cursor["platforms"]
    );
}

async fn live_session(state: &AppState, key: &str) -> Arc<kotoyose_server::turns::LiveTurn> {
    seed(state, "admin", key, "prompt").await;
    let lease = state.turns.reserve("admin", key).unwrap();
    state.turns.start_reserved(
        kotoyose_server::turns::TurnMeta {
            owner: "admin".into(),
            conversation_key: key.into(),
            interaction_id: 1,
            model: "fast".into(),
            request_id: "request".into(),
            context_breakdown: Default::default(),
            requested_pool: None,
            origin_child: false,
            turn_origin: None,
            wake_notices: None,
        },
        lease,
        |_, _| Box::pin(futures_util::stream::pending()),
    )
}

#[tokio::test]
async fn turn_with_invalid_console_effort_is_unprocessable() {
    let app = router(app_state(fixture(), None));
    let response = send(
        &app,
        admin(
            "POST",
            "/admin/chat/completions",
            Some(json!({
                "model": "fast",
                "reasoning_effort": "invalid",
                "messages": [{"role": "user", "content": "hi"}],
            })),
            true,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn delete_live_session_conflicts() {
    let state = app_state(fixture(), None);
    live_session(&state, "nested/key").await;
    let app = router(state);
    let response = send(
        &app,
        admin("DELETE", "/admin/sessions/nested%2Fkey", None, true),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        body_json(response).await["error"]["code"],
        "turn_in_progress"
    );
}

#[tokio::test]
async fn session_list_reports_live_status() {
    let state = app_state(fixture(), None);
    for runtime in ["old", "new"] {
        let id = state
            .sessions
            .record_received(InteractionRecord {
                conversation_key: Some("live".into()),
                api_key_name: Some("admin".into()),
                model: "fast-model".into(),
                ..InteractionRecord::default()
            })
            .await
            .unwrap();
        assert!(
            state
                .sessions
                .record_completed_with_runtime(id, "done", None, None, Some(runtime))
                .await
                .unwrap()
        );
    }
    live_session(&state, "live").await;
    seed(&state, "admin", "idle", "prompt").await;
    let app = router(state);
    let response = send(&app, admin("GET", "/admin/sessions", None, false)).await;
    let body = body_json(response).await;
    for (key, runtime, active, status) in [
        ("live", json!("new"), true, json!("running")),
        ("live", json!("old"), false, Value::Null),
        ("idle", Value::Null, false, Value::Null),
    ] {
        let row = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["conversation_key"] == key && row["runtime_session_id"] == runtime)
            .unwrap();
        assert_eq!(row["is_active"], active);
        assert_eq!(row["live_status"], status);
        assert!(row.get("live_status").is_some());
    }
}

#[tokio::test]
async fn session_settings_put_validates_and_delete_clears_settings() {
    let state = app_state(fixture(), None);
    let app = router(state.clone());
    for (key, path) in [("nested/key", "nested%2Fkey"), ("settings", "settings")] {
        seed(&state, "admin", key, "prompt").await;
        let put = |effort| {
            admin(
                "PUT",
                "/admin/sessions/settings",
                Some(json!({
                    "conversation_key": key, "cwd": "/unchecked/../cwd", "reasoning_effort": effort
                })),
                true,
            )
        };
        let saved = body_json(send(&app, put("max")).await).await;
        assert_eq!(saved["settings"]["reasoning_effort"], "max");
        assert_eq!(
            send(&app, put("invalid")).await.status(),
            StatusCode::BAD_REQUEST
        );
        let path = format!("/admin/sessions/{path}");
        let before = body_json(send(&app, admin("GET", &path, None, false)).await).await;
        assert_eq!(
            before["settings"],
            json!({
                "cwd":"/unchecked/../cwd","reasoning_effort":"max",
                "project":null,"alias":null,"model":null,"toolset":null,"connection":null,
                "place":null,"approval":null,"approval_grants":[]
            })
        );
        assert_eq!(
            send(&app, admin("DELETE", &path, None, true))
                .await
                .status(),
            StatusCode::NO_CONTENT
        );
        let after = body_json(send(&app, admin("GET", &path, None, false)).await).await;
        assert_eq!(
            after["settings"],
            json!({
                "cwd":null,"reasoning_effort":null,
                "project":null,"alias":null,"model":null,"toolset":null,"connection":null,
                "place":null,"approval":null,"approval_grants":[]
            })
        );
        assert_eq!(after["turns"], json!([]));
    }
}

#[tokio::test]
async fn runtime_filtered_session_detail_and_delete_match_the_admin_list() {
    let state = app_state(fixture(), None);
    let start = chrono::Utc::now();
    for (offset, owner, runtime) in [
        (0, None, None),
        (1, Some("admin"), None),
        (2, Some("admin"), Some("older")),
        (3, Some("admin"), Some("latest")),
    ] {
        state
            .sessions
            .record_received(InteractionRecord {
                conversation_key: Some("folded".into()),
                api_key_name: owner.map(str::to_owned),
                runtime_session_id: runtime.map(str::to_owned),
                received_at: start + chrono::Duration::seconds(offset),
                ..Default::default()
            })
            .await
            .unwrap();
    }
    let app = router(state);
    let list = body_json(send(&app, admin("GET", "/admin/sessions", None, false)).await).await;
    let latest = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["runtime_session_id"] == "latest")
        .unwrap();
    assert_eq!(latest["turn_count"], 3);
    let path = "/admin/sessions/folded?runtime_session_id=latest&provider=claude";
    let detail = body_json(send(&app, admin("GET", path, None, false)).await).await;
    assert_eq!(detail["turns"].as_array().unwrap().len(), 3);
    assert_eq!(detail["turns"][0]["runtime_session_id"], Value::Null);
    assert_eq!(detail["turns"][2]["runtime_session_id"], "latest");
    assert_eq!(
        send(&app, admin("DELETE", path, None, true)).await.status(),
        StatusCode::NO_CONTENT
    );
    let list = body_json(send(&app, admin("GET", "/admin/sessions", None, false)).await).await;
    let rows = list["items"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["runtime_session_id"], "older");
    assert_eq!(rows[0]["turn_count"], 1);
}
