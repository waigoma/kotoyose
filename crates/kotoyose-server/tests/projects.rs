//! プロジェクト API と Place のフォルダ API。作業フォルダは Place の roots の内側だけを扱うことを確かめる。
use std::{sync::Arc, time::Duration};

use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use kotoyose_domain::{ConfigV2, Isolation, Machine, Place};
use kotoyose_protocol::{FOLDERS_FEATURE, Frame};
use kotoyose_server::{AdminAuthConfig, AppState, build_router, child_hub::ChildHelloInfo};
use kotoyose_storage::{InteractionRecord, StoragePool};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tower::ServiceExt;

const USER: &str = "kotoyose-service";
const PASS: &str = "test-token";

fn app_state(places: Vec<(&str, Place)>) -> Arc<AppState> {
    let mut config = ConfigV2::default();
    for (name, place) in places {
        config.places.insert(name.into(), place);
    }
    AppState::new(
        config,
        None,
        StoragePool::memory(),
        AdminAuthConfig::new(USER, Some(PASS.into())),
        None,
    )
}

fn host_place(roots: &[&std::path::Path]) -> Place {
    Place {
        on: Machine::Host,
        isolation: Isolation::default(),
        cwd: None,
        roots: roots.iter().map(|r| r.display().to_string()).collect(),
        description: None,
    }
}

fn child_place(child: &str, roots: Vec<String>) -> Place {
    Place {
        on: Machine::Child(child.into()),
        isolation: Isolation::default(),
        cwd: None,
        roots,
        description: None,
    }
}

fn basic() -> String {
    format!("Basic {}", STANDARD.encode(format!("{USER}:{PASS}")))
}

fn admin(method: &str, path: &str, body: Option<Value>) -> Request<Body> {
    let builder = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("authorization", basic())
        .header("origin", "http://localhost")
        .header("x-kotoyose-admin", "1");
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("request"),
        None => builder.body(Body::empty()).expect("request"),
    }
}

async fn send(app: &axum::Router, request: Request<Body>) -> Response<Body> {
    app.clone().oneshot(request).await.expect("router")
}

async fn body_json(response: Response<Body>) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("json body")
}

/// 失敗応答の本文から detail を取り出す。
async fn detail_of(response: Response<Body>) -> String {
    body_json(response).await["detail"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn project_body(place: &str, folder: &str) -> Value {
    json!({"label": "Alpha", "place": place, "folder": folder})
}

#[tokio::test]
async fn put_project_creates_missing_folder_under_roots() {
    let root = tempfile::tempdir().unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state);
    let folder = root.path().join("new/nested");
    assert!(!folder.exists());

    let response = send(
        &app,
        admin(
            "PUT",
            "/admin/projects/alpha",
            Some(project_body("work", &folder.display().to_string())),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["created"], true);
    assert!(folder.is_dir());
    let canonical = folder.canonicalize().unwrap().display().to_string();
    assert_eq!(body["project"]["name"], "alpha");
    assert_eq!(body["project"]["folder"], canonical);
    assert_eq!(body["project"]["pinned"], false);

    let listed = body_json(send(&app, admin("GET", "/admin/projects", None)).await).await;
    assert_eq!(listed["projects"][0]["name"], "alpha");
    assert_eq!(listed["projects"][0]["place"], "work");
}

#[tokio::test]
async fn put_project_folder_outside_roots_403() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state);
    let outside = other.path().join("escape");

    let response = send(
        &app,
        admin(
            "PUT",
            "/admin/projects/alpha",
            Some(project_body("work", &outside.display().to_string())),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(!outside.exists());
    let listed = body_json(send(&app, admin("GET", "/admin/projects", None)).await).await;
    assert_eq!(listed["projects"], json!([]));
}

#[tokio::test]
async fn put_project_unknown_place_422() {
    let root = tempfile::tempdir().unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state);
    let folder = root.path().join("x");

    let response = send(
        &app,
        admin(
            "PUT",
            "/admin/projects/alpha",
            Some(project_body("nowhere", &folder.display().to_string())),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!folder.exists());
}

#[tokio::test]
async fn put_project_unknown_model_toolset_or_preset_422() {
    let root = tempfile::tempdir().unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state);
    let folder = root.path().join("x").display().to_string();
    for extra in [
        json!({"model": "ghost"}),
        json!({"effort": "low"}),
        json!({"toolset": "ghost"}),
        json!({"approval": "ghost-preset"}),
    ] {
        let mut body = project_body("work", &folder);
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let response = send(&app, admin("PUT", "/admin/projects/alpha", Some(body))).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
}

#[tokio::test]
async fn projects_list_pinned_first_then_delete() {
    let root = tempfile::tempdir().unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state);
    let folder = root.path().display().to_string();
    let mut plain = project_body("work", &folder);
    plain["position"] = json!(0);
    let mut pinned = project_body("work", &folder);
    pinned["pinned"] = json!(true);
    pinned["position"] = json!(5);
    send(&app, admin("PUT", "/admin/projects/zeta", Some(plain))).await;
    send(&app, admin("PUT", "/admin/projects/beta", Some(pinned))).await;

    let listed = body_json(send(&app, admin("GET", "/admin/projects", None)).await).await;
    let names: Vec<_> = listed["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["beta", "zeta"]);

    let deleted = send(&app, admin("DELETE", "/admin/projects/beta", None)).await;
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let listed = body_json(send(&app, admin("GET", "/admin/projects", None)).await).await;
    assert_eq!(listed["projects"][0]["name"], "zeta");
}

#[tokio::test]
async fn host_folder_list_stays_in_roots() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("a")).unwrap();
    std::fs::create_dir(root.path().join("b")).unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state);
    let base = "/admin/places/work/folders";

    // path 省略は root 自体の一覧。
    let roots = body_json(send(&app, admin("GET", base, None)).await).await;
    let names: Vec<_> = roots["directories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, [root.path().file_name().unwrap().to_string_lossy()]);

    // root の内側は一覧できる。
    let inside = root.path().join("a").display().to_string();
    let listed = send(&app, adminq("GET", base, &inside)).await;
    assert_eq!(listed.status(), StatusCode::OK);
    let listed = body_json(listed).await;
    assert_eq!(
        listed["path"],
        root.path()
            .join("a")
            .canonicalize()
            .unwrap()
            .display()
            .to_string()
    );

    // root の外、`..` を含む指定はどちらも拒否する。
    let outside = other.path().display().to_string();
    assert_eq!(
        send(&app, adminq("GET", base, &outside)).await.status(),
        StatusCode::FORBIDDEN
    );
    let dotdot = root.path().join("..").display().to_string();
    assert_eq!(
        send(&app, adminq("GET", base, &dotdot)).await.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // 作成も root の外では行わない。
    let escaped = other.path().join("made");
    let response = send(
        &app,
        admin(
            "POST",
            base,
            Some(json!({"path": escaped.display().to_string()})),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(!escaped.exists());

    let made = root.path().join("c");
    let response = send(
        &app,
        admin(
            "POST",
            base,
            Some(json!({"path": made.display().to_string()})),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["created"], true);
    assert!(made.is_dir());
}

/// クエリの `path` を付けた GET を作る。tempdir 由来のパスは URL 安全な文字だけを含む。
fn adminq(method: &str, base: &str, path: &str) -> Request<Body> {
    admin(method, &format!("{base}?path={path}"), None)
}

#[tokio::test]
async fn place_without_roots_409() {
    let state = app_state(vec![("bare", host_place(&[]))]);
    let app = build_router(state);

    let listed = send(&app, admin("GET", "/admin/places/bare/folders", None)).await;
    assert_eq!(listed.status(), StatusCode::CONFLICT);
    assert_eq!(detail_of(listed).await, "Place 'bare' has no folder roots");

    let put = send(
        &app,
        admin(
            "PUT",
            "/admin/projects/alpha",
            Some(project_body("bare", "/tmp/anything")),
        ),
    )
    .await;
    assert_eq!(put.status(), StatusCode::CONFLICT);
    assert_eq!(detail_of(put).await, "Place 'bare' has no folder roots");
}

#[tokio::test]
async fn child_folder_list_unsupported_409() {
    let state = app_state(vec![(
        "remote",
        child_place("desktop", vec!["/work".into()]),
    )]);
    let (tx, _child) = mpsc::channel(4);
    state.child_hub.register_child_with_info(
        "desktop",
        tx,
        Some(ChildHelloInfo {
            features: vec!["codex-turns".into()],
            ..ChildHelloInfo::default()
        }),
    );
    let app = build_router(state);

    let response = send(&app, admin("GET", "/admin/places/remote/folders", None)).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        detail_of(response).await,
        "Child 'desktop' must be updated to browse folders"
    );
}

#[tokio::test]
async fn child_offline_503() {
    let state = app_state(vec![(
        "remote",
        child_place("desktop", vec!["/work".into()]),
    )]);
    let app = build_router(state);

    let response = send(&app, admin("GET", "/admin/places/remote/folders", None)).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(detail_of(response).await, "Child 'desktop' is offline");
}

#[tokio::test]
async fn child_folder_list_roundtrip_sends_place_roots() {
    let state = app_state(vec![(
        "remote",
        child_place("desktop", vec!["/work".into()]),
    )]);
    let (tx, mut child) = mpsc::channel(4);
    state.child_hub.register_child_with_info(
        "desktop",
        tx,
        Some(ChildHelloInfo {
            features: vec![FOLDERS_FEATURE.into()],
            ..ChildHelloInfo::default()
        }),
    );
    let hub = state.child_hub.clone();
    let app = build_router(state);

    let call = {
        let app = app.clone();
        tokio::spawn(async move {
            send(
                &app,
                adminq("GET", "/admin/places/remote/folders", "/work/a"),
            )
            .await
        })
    };
    // 経路が未実装なら Child へ何も届かないため、待ちは有限にして失敗させる。
    let sent = tokio::time::timeout(Duration::from_secs(5), child.recv())
        .await
        .expect("child frame within 5s")
        .expect("child channel open");
    assert_eq!(sent.kind, "folder_list");
    assert_eq!(sent.payload["roots"], json!(["/work"]));
    assert_eq!(sent.payload["path"], "/work/a");
    hub.handle_incoming_frame(
        "desktop",
        Frame {
            stream: sent.stream,
            kind: "folder_list_result".into(),
            payload: json!({"path":"/work/a","parent":"/work","directories":[],"truncated":false}),
        },
    )
    .await
    .unwrap();
    let response = call.await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["parent"], "/work");
}

#[tokio::test]
async fn recent_folders_distinct_latest_first_limit_8() {
    let root = tempfile::tempdir().unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state.clone());

    // 同じ path を二度使い、最新の使用だけを残す。
    let mut last = String::new();
    for i in 0..10 {
        let key = format!("conv-{i}");
        state
            .sessions
            .record_received(InteractionRecord {
                conversation_key: Some(key.clone()),
                prompt: "prompt".into(),
                model: "m".into(),
                ..InteractionRecord::default()
            })
            .await
            .expect("record");
        last = if i == 9 {
            root.path().join("f0").display().to_string()
        } else {
            root.path().join(format!("f{i}")).display().to_string()
        };
        let response = send(
            &app,
            admin(
                "PUT",
                "/admin/sessions/settings",
                Some(json!({"conversation_key": key, "place": "work", "cwd": last})),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }

    let response = send(
        &app,
        admin("GET", "/admin/places/work/folders/recent", None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    let folders = body["folders"].as_array().unwrap();
    assert_eq!(folders.len(), 8);
    let paths: Vec<_> = folders
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths[0], last);
    let mut unique = paths.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 8);
}

#[tokio::test]
async fn recent_folders_unknown_place_422() {
    let state = app_state(vec![]);
    let app = build_router(state);
    let response = send(
        &app,
        admin("GET", "/admin/places/ghost/folders/recent", None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

/// 同じ位置のパラメータ名は一つに揃える (`{name}`)。ルータの構築とフォルダ経路の到達を確かめる。
#[tokio::test]
async fn router_places_folder_route_shares_one_parameter() {
    let root = tempfile::tempdir().unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state);
    assert_eq!(
        send(&app, admin("GET", "/admin/places/work/folders", None))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        send(&app, admin("GET", "/admin/places/ghost/folders", None))
            .await
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

/// 同じ Child の一覧要求に、Child が返す error frame を流して応答を得る。
async fn child_folder_list_error(payload: Value) -> Response<Body> {
    let state = app_state(vec![(
        "remote",
        child_place("desktop", vec!["/work".into()]),
    )]);
    let (tx, mut child) = mpsc::channel(4);
    state.child_hub.register_child_with_info(
        "desktop",
        tx,
        Some(ChildHelloInfo {
            features: vec![FOLDERS_FEATURE.into()],
            ..ChildHelloInfo::default()
        }),
    );
    let hub = state.child_hub.clone();
    let app = build_router(state);
    let call = {
        let app = app.clone();
        tokio::spawn(
            async move { send(&app, admin("GET", "/admin/places/remote/folders", None)).await },
        )
    };
    let sent = tokio::time::timeout(Duration::from_secs(5), child.recv())
        .await
        .expect("child frame within 5s")
        .expect("child channel open");
    hub.handle_incoming_frame(
        "desktop",
        Frame {
            stream: sent.stream,
            kind: "folder_list_error".into(),
            payload,
        },
    )
    .await
    .unwrap();
    call.await.unwrap()
}

#[tokio::test]
async fn child_outside_roots_reason_is_403_with_sentence() {
    // 文面に頼らず reason で 403 にする。Child の文面が変わっても範囲外は範囲外。
    let response = child_folder_list_error(
        json!({"message": "child wording that changed", "reason": "outside_roots"}),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        detail_of(response).await,
        "path is outside the allowed roots"
    );
}

#[tokio::test]
async fn child_error_without_reason_is_422_fixed_sentence() {
    let response =
        child_folder_list_error(json!({"message": "some runtime text from an older child"})).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        detail_of(response).await,
        "Child 'desktop' rejected the folder request"
    );
}

#[tokio::test]
async fn put_project_on_offline_child_503_says_save_needs_it_online() {
    let state = app_state(vec![(
        "remote",
        child_place("desktop", vec!["/work".into()]),
    )]);
    let app = build_router(state);

    let response = send(
        &app,
        admin(
            "PUT",
            "/admin/projects/alpha",
            Some(project_body("remote", "/work/alpha")),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        detail_of(response).await,
        "Child 'desktop' is offline, so the project cannot be saved; save it again when the Child is online"
    );
}

#[tokio::test]
async fn put_project_name_must_be_a_slug_422() {
    let root = tempfile::tempdir().unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state);
    let folder = root.path().join("x");

    let response = send(
        &app,
        admin(
            "PUT",
            "/admin/projects/bad%20name",
            Some(project_body("work", &folder.display().to_string())),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        detail_of(response).await,
        "project name must be a non-empty slug without traversal"
    );
    assert!(!folder.exists());
}

#[tokio::test]
async fn recent_folders_only_inside_current_roots_before_limit() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state.clone());

    // 古い 10 件は root の内側、新しい 10 件は root の外 (roots 変更後の記録を想定)。
    for i in 0..20 {
        let key = format!("conv-{i}");
        state
            .sessions
            .record_received(InteractionRecord {
                conversation_key: Some(key.clone()),
                prompt: "prompt".into(),
                model: "m".into(),
                ..InteractionRecord::default()
            })
            .await
            .expect("record");
        let cwd = if i < 10 {
            root.path().join(format!("in{i}"))
        } else {
            other.path().join(format!("out{i}"))
        };
        let response = send(
            &app,
            admin(
                "PUT",
                "/admin/sessions/settings",
                Some(json!({"conversation_key": key, "place": "work", "cwd": cwd.display().to_string()})),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }

    let body = body_json(
        send(
            &app,
            admin("GET", "/admin/places/work/folders/recent", None),
        )
        .await,
    )
    .await;
    let paths: Vec<_> = body["folders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_owned())
        .collect();
    // 外側の 10 件を読み飛ばしても、内側の記録で上限 8 件を埋める。
    assert_eq!(paths.len(), 8);
    let root_shown = root.path().display().to_string();
    assert!(
        paths.iter().all(|p| p.starts_with(&root_shown)),
        "{paths:?}"
    );
}

fn with_headers(
    method: &str,
    path: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("request"),
        None => builder.body(Body::empty()).expect("request"),
    }
}

/// 六つの経路すべてに認証と CSRF の検査が掛かることを一度に確かめる。
#[tokio::test]
async fn project_and_folder_routes_need_auth_and_csrf() {
    let root = tempfile::tempdir().unwrap();
    let state = app_state(vec![("work", host_place(&[root.path()]))]);
    let app = build_router(state);
    let folder = root.path().join("x").display().to_string();
    let auth = basic();
    let origin = [("origin", "http://localhost"), ("x-kotoyose-admin", "1")];
    let with_auth = [
        ("authorization", auth.as_str()),
        ("origin", "http://localhost"),
    ];
    let routes: [(&str, &str, Option<Value>, bool); 7] = [
        ("GET", "/admin/projects", None, false),
        (
            "PUT",
            "/admin/projects/alpha",
            Some(project_body("work", &folder)),
            true,
        ),
        ("DELETE", "/admin/projects/alpha", None, true),
        ("GET", "/admin/places/work/folders", None, false),
        (
            "POST",
            "/admin/places/work/folders",
            Some(json!({"path": folder})),
            true,
        ),
        ("GET", "/admin/places/work/folders/recent", None, false),
        ("GET", "/admin/children/desktop/home-folders", None, false),
    ];
    for (method, path, body, mutating) in routes {
        let anonymous = send(&app, with_headers(method, path, body.clone(), &origin)).await;
        assert_eq!(
            anonymous.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        if mutating {
            let no_csrf = send(&app, with_headers(method, path, body.clone(), &with_auth)).await;
            assert_eq!(no_csrf.status(), StatusCode::FORBIDDEN, "{method} {path}");
        } else {
            let no_csrf = send(&app, with_headers(method, path, body, &with_auth)).await;
            assert_ne!(no_csrf.status(), StatusCode::FORBIDDEN, "{method} {path}");
        }
    }
    assert!(!root.path().join("x").exists());
}

#[tokio::test]
async fn child_home_folder_route_handles_missing_feature_and_replies() {
    let path = "/admin/children/desktop/home-folders";
    let state = app_state(vec![]);
    let app = build_router(state.clone());
    assert_eq!(
        send(&app, admin("GET", path, None)).await.status(),
        StatusCode::NOT_FOUND
    );

    let (tx, mut child) = mpsc::channel(4);
    state.child_hub.register_child_with_info(
        "desktop",
        tx,
        Some(ChildHelloInfo {
            features: vec![FOLDERS_FEATURE.into()],
            ..ChildHelloInfo::default()
        }),
    );
    let response = send(&app, admin("GET", path, None)).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        detail_of(response).await,
        "Child 'desktop' must be updated to browse its folders"
    );
    assert!(child.try_recv().is_err());

    let (tx, mut child) = mpsc::channel(4);
    state.child_hub.register_child_with_info(
        "desktop",
        tx,
        Some(ChildHelloInfo {
            features: vec![kotoyose_protocol::HOME_FOLDERS_FEATURE.into()],
            ..ChildHelloInfo::default()
        }),
    );
    for (query, expected_path, kind, payload, status) in [
        (
            "?path=",
            None,
            "home_folder_list_result",
            json!({"path":"/users/desktop","directories":[],"truncated":false}),
            StatusCode::OK,
        ),
        (
            "?path=%2Foutside",
            Some("/outside"),
            "home_folder_list_error",
            json!({"reason":"outside_roots","message":"internal"}),
            StatusCode::FORBIDDEN,
        ),
        (
            "",
            None,
            "home_folder_list_error",
            json!({"reason":"disabled","message":"internal"}),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let request = admin("GET", &format!("{path}{query}"), None);
        let app = app.clone();
        let call = tokio::spawn(async move { send(&app, request).await });
        let sent = tokio::time::timeout(Duration::from_secs(5), child.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(sent.kind, "home_folder_list");
        assert_eq!(
            sent.payload,
            if let Some(path) = expected_path {
                json!({"path":path})
            } else {
                json!({})
            }
        );
        state
            .child_hub
            .handle_incoming_frame(
                "desktop",
                Frame {
                    stream: sent.stream,
                    kind: kind.into(),
                    payload: payload.clone(),
                },
            )
            .await
            .unwrap();
        let response = call.await.unwrap();
        assert_eq!(response.status(), status);
        if status == StatusCode::OK {
            assert_eq!(body_json(response).await, payload);
        } else if payload["reason"] == "disabled" {
            assert_eq!(
                detail_of(response).await,
                "Folder browsing is turned off on Child 'desktop'"
            );
        }
    }
}

#[tokio::test]
async fn child_home_folder_route_reports_enrolled_offline_child() {
    let state = app_state(vec![]);
    let registry_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        registry_dir.path().join("children.json"),
        json!({"children":[{"name":"desktop","revoked":false}],"codes":[]}).to_string(),
    )
    .unwrap();
    kotoyose_server::child_mtls::initialize(registry_dir.path(), &state).unwrap();
    let response = send(
        &build_router(state),
        admin("GET", "/admin/children/desktop/home-folders", None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(detail_of(response).await, "Child 'desktop' is offline");
}

#[tokio::test(start_paused = true)]
async fn child_home_folder_route_times_out_without_reply() {
    let state = app_state(vec![]);
    let (tx, mut child) = mpsc::channel(4);
    state.child_hub.register_child_with_info(
        "desktop",
        tx,
        Some(ChildHelloInfo {
            features: vec![kotoyose_protocol::HOME_FOLDERS_FEATURE.into()],
            ..ChildHelloInfo::default()
        }),
    );
    let response = send(
        &build_router(state),
        admin("GET", "/admin/children/desktop/home-folders", None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(
        detail_of(response).await,
        "Child 'desktop' did not answer in time"
    );
    assert_eq!(child.try_recv().unwrap().kind, "home_folder_list");
    assert_eq!(child.try_recv().unwrap().kind, "home_folder_list_cancel");
}
