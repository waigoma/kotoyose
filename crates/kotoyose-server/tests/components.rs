use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::ConfigV2;
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};
use tower::ServiceExt;

const LEGACY: &str = "
version: 2
connections:
  cli: {driver: claude, on: local, auth: {kind: subscription}}
";
const COMPONENTS: &str = "
models:
  claude/original: {}
places:
  host: {on: host}
aliases:
  dev: {compose: {model: claude/original, place: host}}
clients:
  test: {aliases: [dev], places: [local], max_surface: write}
";

fn compose_yaml() -> String {
    format!("{LEGACY}{COMPONENTS}")
}

fn setup(yaml: &str, path: Option<PathBuf>) -> (Arc<AppState>, Router) {
    let state = AppState::new(
        ConfigV2::from_yaml_str(yaml).unwrap(),
        path,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", Some("test-token".into())),
        None,
    );
    (state.clone(), build_router(state))
}

/// catalog の `models[]` から、このテストが使うモデル `claude/original` の行を返す。
fn model_row(body: &Value) -> &Value {
    body["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["model_ref"] == "claude/original")
        .expect("claude/original is listed")
}

async fn request(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    send(app, method, path, "Basic YWRtaW46dGVzdC10b2tlbg==", body).await
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    auth: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(format!("http://localhost{path}"))
                .header("authorization", auth)
                .header("origin", "http://localhost")
                .header("x-kotoyose-admin", "1")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn put_model_keeps_compose_aliases_materialized() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    std::fs::write(&path, compose_yaml()).unwrap();
    let (state, app) = setup(&compose_yaml(), Some(path.clone()));
    let (status, body) = request(
        &app,
        "PUT",
        "/admin/models/claude%2Foriginal",
        json!({"description":"updated"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["model_ref"], "claude/original");
    assert_eq!(state.config.read().await.aliases["dev"].model, "original");
    assert_eq!(
        state.config.read().await.models["claude/original"]
            .description
            .as_deref(),
        Some("updated")
    );
    let yaml: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        yaml["aliases"]["dev"]["compose"]["model"].as_str(),
        Some("claude/original")
    );
    assert!(yaml["aliases"]["dev"].get("model").is_none());
    assert!(!dir.path().join("config.yml.v2.1.bak").exists());
}

#[tokio::test]
async fn model_overrides_round_trip_by_encoded_reference() {
    let (_, app) = setup(&compose_yaml(), None);
    let route = "/admin/models/openrouter%2Fopenai%2Fgpt-x";
    let body = json!({"description":"routed","cost":1,"context_window":1000,"price":{"input":0.5,"output":2.5}});
    let (status, put) = request(&app, "PUT", route, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{put}");
    let (status, got) = request(&app, "GET", route, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["model_ref"], "openrouter/openai/gpt-x");
    assert_eq!(got["override"], body);
    let (_, listed) = request(&app, "GET", "/admin/models", Value::Null).await;
    assert!(listed["models"]["openrouter/openai/gpt-x"].is_object());
    let (status, _) = request(&app, "PUT", "/admin/models/noslash", json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        request(&app, "DELETE", route, Value::Null).await.0,
        StatusCode::OK
    );
    assert_eq!(
        request(&app, "DELETE", route, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    // 旧 engine の経路は無い。
    let (status, _) = request(&app, "GET", "/admin/engines", Value::Null).await;
    assert!(status == StatusCode::NOT_FOUND || status == StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn first_component_write_backs_up_v21_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    let backup = dir.path().join("config.yml.v2.1.bak");
    std::fs::write(&path, LEGACY).unwrap();
    let (_, app) = setup(LEGACY, Some(path.clone()));
    for model in ["first", "second"] {
        let (status, body) = request(
            &app,
            "PUT",
            "/admin/models/claude%2Fopus",
            json!({"description":model}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(std::fs::read(&backup).unwrap(), LEGACY.as_bytes());
        // 次回保存でも、既存の退避先が優先される。
        std::fs::write(&path, LEGACY.replace("version:", "# edited\nversion:")).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[tokio::test]
async fn reload_materializes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    std::fs::write(&path, compose_yaml()).unwrap();
    let (state, app) = setup(LEGACY, Some(path));
    assert_eq!(
        request(&app, "POST", "/admin/reload", Value::Null).await.0,
        StatusCode::OK
    );
    assert_eq!(state.config.read().await.aliases["dev"].model, "original");
}

#[tokio::test]
async fn v1_models_lists_compose_alias() {
    let (_, app) = setup(&compose_yaml(), None);
    let (status, key) = request(
        &app,
        "POST",
        "/admin/api-keys",
        json!({"name":"test-key","client":"test"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{key}");
    let auth = format!("Bearer {}", key["key"].as_str().unwrap());
    let (status, models) = send(&app, "GET", "/v1/models", &auth, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(models["data"][0]["id"], "dev");
    let (status, _) = send(
        &app,
        "POST",
        "/v1/chat/approvals/test",
        &auth,
        json!({"decision":"allow_for_session"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn admin_config_exposes_read_only_expansion() {
    let (_, app) = setup(&compose_yaml(), None);
    let (status, body) = request(&app, "GET", "/admin/config", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let alias = &body["aliases"]["dev"];
    assert_eq!(alias["compose"]["model"], "claude/original");
    assert_eq!(alias["expanded"]["model"], "original");
    assert_eq!(alias["expanded"]["connection"], "cli");
    assert!(alias["expanded"].get("compose").is_none());
    assert_eq!(
        request(&app, "PUT", "/admin/aliases/dev", alias.clone())
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[tokio::test]
async fn component_routes_build_and_list() {
    let (_, app) = setup(&compose_yaml(), None);
    for (field, expected) in [
        ("models", "claude/original"),
        ("places", "host"),
        ("toolsets", ""),
    ] {
        let (status, body) = request(&app, "GET", &format!("/admin/{field}"), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let map = body[field].as_object().unwrap();
        if expected.is_empty() {
            assert!(map.is_empty());
        } else {
            assert!(map.contains_key(expected));
        }
    }
}

#[tokio::test]
async fn put_connection_rematerializes_compose_alias_and_expanded_view() {
    let yaml = compose_yaml()
        .replace(
            "models:",
            "  fallback: {driver: claude, on: local, auth: {kind: subscription}}\nmodels:",
        )
        .replace(
            "claude/original: {}",
            "claude/original: {connections: [cli, fallback]}",
        );
    let (state, app) = setup(&yaml, None);
    assert_eq!(state.config.read().await.aliases["dev"].connection, "cli");
    let (status, body) = request(
        &app,
        "PUT",
        "/admin/connections/cli",
        json!({
            "driver":"claude", "on":"isolated", "auth":{"kind":"subscription"}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        state.config.read().await.aliases["dev"].connection,
        "fallback"
    );
    let (status, body) = request(&app, "GET", "/admin/config", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["aliases"]["dev"]["expanded"]["connection"], "fallback");
}

#[tokio::test]
async fn first_component_write_backs_up_unparseable_original() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    let original = b"version: [\n";
    std::fs::write(&path, original).unwrap();
    let (_, app) = setup(LEGACY, Some(path.clone()));
    let (status, body) = request(
        &app,
        "PUT",
        "/admin/models/claude%2Fopus",
        json!({"description":"first"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let backup = dir.path().join("config.yml.v2.1.bak");
    assert_eq!(std::fs::read(&backup).unwrap(), original);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(
        ConfigV2::from_yaml_str(&std::fs::read_to_string(&path).unwrap())
            .unwrap()
            .uses_components()
    );
}

#[tokio::test]
async fn toolset_and_place_writes_preserve_compose_references() {
    let (state, app) = setup(&compose_yaml(), None);
    for (field, name, entry) in [
        ("toolsets", "coding", json!({"description":"Coding"})),
        ("places", "alternate", json!({"on":"host","cwd":"/work"})),
    ] {
        let route = format!("/admin/{field}/{name}");
        assert_eq!(
            request(&app, "PUT", &route, entry.clone()).await.0,
            StatusCode::OK
        );
        let (_, listed) = request(&app, "GET", &format!("/admin/{field}"), Value::Null).await;
        for (key, value) in entry.as_object().unwrap() {
            assert_eq!(listed[field][name][key], *value);
        }
        assert_eq!(
            request(&app, "DELETE", &route, Value::Null).await.0,
            StatusCode::OK
        );
        assert_eq!(
            request(&app, "DELETE", &route, Value::Null).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(request(&app, "PUT", &route, entry).await.0, StatusCode::OK);
    }
    assert_eq!(
        request(
            &app,
            "PUT",
            "/admin/aliases/dev",
            json!({
                "compose":{"model":"claude/original","toolset":"coding","place":"alternate"}
            })
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        state.config.read().await.aliases["dev"].cwd.as_deref(),
        Some("/work")
    );
    for (route, detail) in [
        ("/admin/toolsets/coding", "unknown toolset reference"),
        ("/admin/places/alternate", "unknown place reference"),
    ] {
        let (status, body) = request(&app, "DELETE", route, Value::Null).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(body["detail"].as_str().unwrap().contains(detail), "{body}");
    }
    let config = state.config.read().await;
    assert!(config.toolsets.contains_key("coding"));
    assert!(config.places.contains_key("alternate"));
}

#[tokio::test]
async fn catalog_lists_the_surface_and_approval_choices() {
    let (_, app) = setup(&compose_yaml(), None);
    let (status, body) = request(&app, "GET", "/admin/components/catalog", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["surfaces"], json!(["read", "write", "full"]));
    assert_eq!(body["approval_modes"], json!(["auto", "client"]));
}

#[tokio::test]
async fn catalog_lists_costs_model_cost_and_toolset_team() {
    let yaml = compose_yaml()
        .replace("claude/original: {}", "claude/original: {cost: medium}")
        .replace(
            "\naliases:",
            "\ntoolsets:\n  coding: {team: {models: [claude/original], toolsets: [], places: [host], max_approval: ask-all}}\naliases:",
        );
    let (_, app) = setup(&yaml, None);
    let (status, body) = request(&app, "GET", "/admin/components/catalog", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["costs"], json!([1, 2, 3, 4, 5]));
    // 旧表記 (medium) の設定は 3 として読む。
    assert_eq!(model_row(&body)["cost"], 3);
    assert_eq!(
        body["toolsets"][0]["team"],
        json!({"models": ["claude/original"], "toolsets": [], "places": ["host"], "max_approval": "ask-all"})
    );
}

#[tokio::test]
async fn catalog_lists_presets_effort_steps_and_matrix() {
    let yaml = compose_yaml().replace(
        "host: {on: host}",
        "host: {on: host}\n  remote: {on: 'child:remote', roots: [/work]}",
    );
    let (_, app) = setup(&yaml, None);
    let (status, body) = request(&app, "GET", "/admin/components/catalog", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<_> = body["presets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["id"])
        .collect();
    assert_eq!(
        json!(ids),
        json!(["read-only", "ask-all", "edit-auto", "edit-auto-ask", "full"])
    );
    assert_eq!(body["presets"][0]["ceiling"], "read");
    assert_eq!(
        body["presets"][0]["rules"],
        json!({"read": "allow", "edit": "deny", "execute": "deny", "other": "deny"})
    );
    assert_eq!(body["default_preset"], "edit-auto-ask");
    assert_eq!(
        body["tool_classes"],
        json!(["read", "edit", "execute", "other"])
    );
    assert_eq!(
        body["effort_steps"]["codex"],
        json!(["none", "minimal", "low", "medium", "high", "xhigh"])
    );
    assert_eq!(body["effort_steps"]["acp"], json!([]));
    assert_eq!(model_row(&body)["efforts"], body["effort_steps"]["claude"]);
    assert_eq!(
        model_row(&body)["effort_options"],
        body["effort_steps"]["claude"]
    );
    assert_eq!(model_row(&body)["connection_options"], json!(["cli"]));
    assert_eq!(
        model_row(&body)["places"],
        json!({
            "host": {"connection": "cli"},
            "remote": {"error": "no connection for model 'claude/original' on place 'remote'"}
        })
    );
    assert_eq!(body["places"][0]["browse"], "none");
    assert_eq!(body["places"][1]["browse"], "child_offline");
    assert_eq!(body["aliases"][0]["form"], "compose");
    assert_eq!(body["aliases"][0]["compose"]["place"], "host");
    assert_eq!(body["aliases"][0]["place"], "host");
    assert_eq!(body["aliases"][0]["placement"], "local");
}

#[tokio::test]
async fn catalog_browse_reflects_child_hello_and_place_roots() {
    use kotoyose_server::child_hub::ChildHelloInfo;

    let yaml = compose_yaml().replace(
        "host: {on: host}",
        "host: {on: host, roots: [/work]}\n  remote: {on: 'child:remote', roots: [/work]}\n  rootless: {on: 'child:remote'}",
    );
    let (state, app) = setup(&yaml, None);
    for (features, browse) in [
        (vec![], "child_unsupported"),
        (vec!["folders/1".into()], "child"),
    ] {
        let (outbox, _receiver) = tokio::sync::mpsc::channel(1);
        state.child_hub.register_child_with_info(
            "remote",
            outbox,
            Some(ChildHelloInfo {
                features,
                ..Default::default()
            }),
        );
        let (status, body) = request(&app, "GET", "/admin/components/catalog", Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["places"][0]["browse"], "host");
        assert_eq!(body["places"][1]["browse"], browse);
        assert_eq!(body["places"][2]["browse"], "none");
    }
}

#[tokio::test]
async fn catalog_lists_explicit_efforts_toolsets_flat_aliases_and_pools() {
    let yaml = compose_yaml()
        .replace("claude/original: {}", "claude/original: {effort: high, efforts: [high, low], context_window: 1000, description: Engine}")
        .replace("host: {on: host}", "host: {on: host, description: Workstation}")
        .replace("\naliases:", "\ntoolsets:\n  coding: {description: Coding, approval: ask-all, skills_mode: inline}\naliases:\n  flat: {connection: cli, model: original}")
        + "pools:\n  default: {candidates: [{model: claude/original}]}\n";
    let (_, app) = setup(&yaml, None);
    let (status, body) = request(&app, "GET", "/admin/components/catalog", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let engine = model_row(&body);
    assert_eq!(engine["driver"], "claude");
    assert_eq!(engine["description"], "Engine");
    assert_eq!(body["places"][0]["description"], "Workstation");
    assert_eq!(engine["effort"], "high");
    assert_eq!(engine["efforts"], json!(["high", "low"]));
    assert_eq!(engine["context_window"], 1000);
    assert_eq!(engine["cost"], Value::Null);
    assert_eq!(
        body["toolsets"],
        json!([{
            "name": "coding", "description": "Coding", "approval": "ask-all",
            "prompts": [], "mcps": [], "skills": [], "delegates": [], "skills_mode": "inline",
            "team": null,
        }])
    );
    assert_eq!(
        body["aliases"][1],
        json!({
            "name": "flat", "form": "flat", "compose": null, "driver": "claude",
            "model": "original", "model_ref": "claude/original", "combo": null, "place": null, "placement": "local", "approval_preset": null, "description": null,
        })
    );
    assert_eq!(
        body["combos"],
        json!([{
            "name": "default", "description": null, "cooldown_seconds": null,
            "candidates": [{"model": "claude/original"}]
        }])
    );
}

#[tokio::test]
async fn admin_rejects_session_grant_for_legacy_turn_approval() {
    let (state, app) = setup(&compose_yaml(), None);
    let legacy = kotoyose_runtime::TurnApprovals::new(state.approvals.clone(), "admin")
        .without_session_grants();
    let (_, legacy_pending) = legacy.request("tool", "Permission", "execute").unwrap();
    let preset = kotoyose_runtime::TurnApprovals::new(state.approvals.clone(), "admin");
    let (_, preset_pending) = preset.request("tool", "Permission", "execute").unwrap();
    let path = |id: &str| format!("/admin/chat/approvals/{id}");
    let (status, _) = request(
        &app,
        "POST",
        &path(&legacy_pending.id),
        json!({"decision":"allow_for_session"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // 拒否しても要求は回答待ちのまま、1 回限りなら通る。
    let (status, _) = request(
        &app,
        "POST",
        &path(&legacy_pending.id),
        json!({"decision":"allow_once"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(
        &app,
        "POST",
        &path(&preset_pending.id),
        json!({"decision":"allow_for_session"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn legacy_cost_words_are_accepted_and_saved_as_numbers() {
    let (_, app) = setup(&compose_yaml(), None);
    let route = "/admin/models/openrouter%2Fopenai%2Fgpt-x";
    let (status, put) = request(&app, "PUT", route, json!({"cost":"high"})).await;
    assert_eq!(status, StatusCode::OK, "{put}");
    let (_, got) = request(&app, "GET", route, Value::Null).await;
    assert_eq!(got["override"], json!({"cost": 5}));
    let (status, _) = request(&app, "PUT", route, json!({"cost": 6})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn catalog_models_carry_price_family_order_and_connections() {
    let yaml = compose_yaml();
    let (_, app) = setup(&yaml, None);
    let (status, body) = request(&app, "GET", "/admin/components/catalog", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let claude: Vec<_> = body["models"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["provider"] == "claude")
        .collect();
    let ids: Vec<_> = claude
        .iter()
        .map(|row| row["model"].as_str().unwrap())
        .collect();
    let fable = ids.iter().position(|id| *id == "claude-fable-5-2").unwrap();
    let opus = ids.iter().position(|id| *id == "claude-opus-5-5").unwrap();
    let haiku = ids.iter().position(|id| *id == "claude-haiku-5-5").unwrap();
    assert!(fable < opus && opus < haiku, "{ids:?}");
    let opus = claude[opus];
    assert_eq!(opus["cost"], 4);
    assert_eq!(opus["price"], json!({"input": 4.0, "output": 20.0}));
    assert_eq!(opus["family"], "claude-opus");
    assert_eq!(opus["latest_in_family"], true);
    assert_eq!(opus["released"], Value::Null);
    let connections = opus["connections"].as_array().unwrap();
    assert!(!connections.is_empty());
    for connection in connections {
        assert!(connection["name"].is_string() && connection["places"].is_array());
        assert!(
            ["subscription", "api_key", "other"].contains(&connection["auth"].as_str().unwrap())
        );
        assert_eq!(
            connection.as_object().unwrap().len(),
            3,
            "no secrets or paths"
        );
    }
}

/// client や他の alias・toolset から参照されている alias も削除でき、参照は同じ書き込みで外れる。
#[tokio::test]
async fn alias_delete_detaches_client_and_delegate_references() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    let yaml = format!(
        "{LEGACY}
models:
  claude/original: {{}}
places:
  host: {{on: host}}
toolsets:
  kit: {{delegates: [gone, kept]}}
aliases:
  gone: {{compose: {{model: claude/original, place: host}}}}
  kept: {{compose: {{model: claude/original, place: host}}}}
  lead: {{connection: cli, model: m, delegates: [gone, kept]}}
clients:
  test: {{aliases: [gone, kept, lead], places: [local], max_surface: write}}
  all: {{aliases: ['*'], places: [local], max_surface: write}}
"
    );
    std::fs::write(&path, &yaml).unwrap();
    let (state, app) = setup(&yaml, Some(path.clone()));

    let (status, body) = request(&app, "DELETE", "/admin/aliases/gone", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let config = state.config.read().await;
    assert!(!config.aliases.contains_key("gone"));
    assert_eq!(config.clients["test"].aliases, ["kept", "lead"]);
    assert_eq!(config.clients["all"].aliases, ["*"]);
    assert_eq!(config.aliases["lead"].delegates, ["kept"]);
    assert_eq!(config.toolsets["kit"].delegates, ["kept"]);
    let saved = ConfigV2::from_yaml_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(saved == *config);
}
