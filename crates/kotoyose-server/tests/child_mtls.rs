use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use kotoyose_domain::{ConfigV2, TurnEvent};
use kotoyose_protocol::{Frame, decode_frame, encode_frame};
use kotoyose_server::{AdminAuthConfig, AppState, child_mtls};
use kotoyose_storage::StoragePool;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpStream, sync::oneshot, time::timeout};
use tokio_rustls::TlsConnector;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

type Socket = WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>;
const WAIT: Duration = Duration::from_secs(5);

struct TestHost {
    home: tempfile::TempDir,
    state: Arc<AppState>,
    port: u16,
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
}
impl TestHost {
    async fn start(initial: Option<Value>) -> Self {
        let home = tempfile::tempdir().unwrap();
        if let Some(initial) = initial {
            std::fs::write(
                home.path().join("children.json"),
                serde_json::to_vec(&initial).unwrap(),
            )
            .unwrap();
        }
        let mut state = AppState::new(
            ConfigV2::default(),
            None,
            StoragePool::memory(),
            AdminAuthConfig::new("admin", Some("test-secret".into())),
            None,
        );
        Arc::get_mut(&mut state).unwrap().update_dir = home.path().join("updates");
        child_mtls::initialize(home.path(), &state).unwrap();
        let reservation = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = reservation.local_addr().unwrap().port();
        drop(reservation);
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(child_mtls::serve(
            "127.0.0.1",
            port,
            home.path().to_path_buf(),
            state.clone(),
            async {
                let _ = stopped.await;
            },
        ));
        Self {
            home,
            state,
            port,
            stop,
            task,
        }
    }
    async fn connect(&self, identity: Option<&rcgen::CertifiedKey<rcgen::KeyPair>>) -> Socket {
        let certs = CertificateDer::pem_file_iter(self.home.path().join("host-cert.pem"))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(certs[0].clone()).unwrap();
        let builder = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots);
        let config = if let Some(identity) = identity {
            builder
                .with_client_auth_cert(
                    vec![identity.cert.der().clone()],
                    PrivateKeyDer::try_from(identity.signing_key.serialize_der()).unwrap(),
                )
                .unwrap()
        } else {
            builder.with_no_client_auth()
        };
        let tcp = timeout(WAIT, async {
            loop {
                if let Ok(tcp) = TcpStream::connect(("127.0.0.1", self.port)).await {
                    break tcp;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let tls = timeout(
            WAIT,
            TlsConnector::from(Arc::new(config))
                .connect(ServerName::try_from("localhost").unwrap(), tcp),
        )
        .await
        .unwrap()
        .unwrap();
        timeout(
            WAIT,
            tokio_tungstenite::client_async(format!("wss://localhost:{}/", self.port), tls),
        )
        .await
        .unwrap()
        .unwrap()
        .0
    }
    fn registry(&self) -> Arc<kotoyose_server::child_registry::ChildRegistry> {
        self.state
            .child_registry
            .read()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone()
    }
    async fn finish(self) {
        self.stop.send(()).unwrap();
        timeout(WAIT, self.task).await.unwrap().unwrap().unwrap();
        assert!(self.state.child_hub.names().is_empty());
    }
}
fn identity() -> rcgen::CertifiedKey<rcgen::KeyPair> {
    rcgen::generate_simple_self_signed(vec!["child".into()]).unwrap()
}
fn record(identity: &rcgen::CertifiedKey<rcgen::KeyPair>, revoked: bool) -> Value {
    json!({"name":"win","fingerprint":hex::encode(Sha256::digest(identity.cert.der())),"cert_pem":identity.cert.pem(),"generation":7,"revoked":revoked,"last_heartbeat":null,"custom_field":"preserved"})
}
async fn send(ws: &mut Socket, stream: u64, kind: &str, payload: Value) {
    let bytes = encode_frame(stream, kind, &payload).unwrap();
    let text = std::str::from_utf8(&bytes[4..]).unwrap().to_owned();
    timeout(WAIT, ws.send(Message::Text(text.into())))
        .await
        .unwrap()
        .unwrap();
}
async fn recv(ws: &mut Socket) -> Frame {
    let message = timeout(WAIT, ws.next()).await.unwrap().unwrap().unwrap();
    let Message::Text(text) = message else {
        panic!("expected text frame");
    };
    let mut bytes = (text.len() as u32).to_be_bytes().to_vec();
    bytes.extend_from_slice(text.as_bytes());
    decode_frame(&bytes).unwrap()
}
async fn hello(ws: &mut Socket) -> Frame {
    send(
        ws,
        0,
        "hello",
        json!({"protocol":2,"version":"1.5.1","features":[],"adapters":["codex"],"mcp":[]}),
    )
    .await;
    recv(ws).await
}

#[tokio::test]
async fn enrolled_child_dispatches_turn_over_mtls_and_preserves_registry() {
    let child = identity();
    let host = TestHost::start(Some(
        json!({"children":[record(&child, false)],"codes":[],"extra":"keep"}),
    ))
    .await;
    let mut ws = host.connect(Some(&child)).await;
    let welcome = hello(&mut ws).await;
    assert_eq!(welcome.kind, "hello_ok");
    assert_eq!(welcome.payload["generation"], 7);
    assert_eq!(host.state.child_hub.names(), ["win"]);
    let request = serde_json::from_value(json!({"alias":"remote","prompt":"hi"})).unwrap();
    let mut events = host
        .state
        .child_hub
        .dispatch_turn("win", request)
        .await
        .unwrap();
    let turn = recv(&mut ws).await;
    assert_eq!(turn.kind, "turn");
    send(
        &mut ws,
        turn.stream,
        "delta",
        json!({"text":"hello","block":"m:0"}),
    )
    .await;
    send(
        &mut ws,
        turn.stream,
        "done",
        json!({"runtime_session_id":"native","finish_reason":"stop"}),
    )
    .await;
    assert!(
        matches!(timeout(WAIT, events.next()).await.unwrap(), Some(TurnEvent::TextDelta {text, block: Some(block)}) if text == "hello" && block == "m:0")
    );
    assert!(
        matches!(timeout(WAIT, events.next()).await.unwrap(), Some(TurnEvent::Done {runtime_session_id:Some(id),..}) if id == "native")
    );
    let saved: Value =
        serde_json::from_slice(&std::fs::read(host.home.path().join("children.json")).unwrap())
            .unwrap();
    assert_eq!(saved["extra"], "keep");
    assert_eq!(saved["children"][0]["custom_field"], "preserved");
    assert!(saved["children"][0]["last_heartbeat"].is_string());
    drop(events);
    host.finish().await;
}

#[tokio::test]
async fn unknown_revoked_and_missing_client_certificates_are_rejected() {
    let child = identity();
    let unknown = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, true)],"codes":[]}))).await;
    for (cert, reason) in [
        (Some(&child), "child revoked"),
        (Some(&unknown), "unknown child"),
        (None, "client certificate required"),
    ] {
        let mut ws = host.connect(cert).await;
        let rejection = hello(&mut ws).await;
        assert_eq!(rejection.kind, "reject");
        assert_eq!(rejection.payload["reason"], reason);
        assert!(host.state.child_hub.names().is_empty());
    }
    host.finish().await;
}

#[tokio::test]
async fn enrollment_without_certificate_persists_and_reconnects_and_code_is_single_use() {
    let host = TestHost::start(None).await;
    let child = identity();
    let (code, _) = host
        .registry()
        .issue(
            &format!("localhost:{}", host.port),
            None,
            Duration::from_secs(60),
        )
        .unwrap();
    let claims: Value = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(code.split('.').nth(1).unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(claims["v"], 1);
    assert_eq!(claims["fp"], host.registry().host_fingerprint);
    let payload = json!({"name":"win","code":code,"cert_pem":child.cert.pem(),"fingerprint":hex::encode(Sha256::digest(child.cert.der()))});
    let mut ws = host.connect(None).await;
    send(&mut ws, 0, "enroll", payload.clone()).await;
    assert_eq!(recv(&mut ws).await.kind, "enroll_ok");
    let saved: Value =
        serde_json::from_slice(&std::fs::read(host.home.path().join("children.json")).unwrap())
            .unwrap();
    assert_eq!(saved["children"][0]["name"], "win");
    assert_eq!(saved["codes"][0]["used"], true);
    let mut authenticated = host.connect(Some(&child)).await;
    assert_eq!(hello(&mut authenticated).await.kind, "hello_ok");
    let mut reused = payload;
    reused["name"] = json!("another");
    let another = identity();
    reused["cert_pem"] = json!(another.cert.pem());
    reused["fingerprint"] = json!(hex::encode(Sha256::digest(another.cert.der())));
    let mut ws = host.connect(None).await;
    send(&mut ws, 0, "enroll", reused).await;
    assert_eq!(recv(&mut ws).await.kind, "reject");
    host.finish().await;
}

#[tokio::test]
async fn tampered_and_expired_codes_cannot_enroll_and_revocation_disconnects() {
    let child = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, false)],"codes":[]}))).await;
    let another = identity();
    let (code, _) = host
        .registry()
        .issue("localhost:8443", None, Duration::from_secs(60))
        .unwrap();
    let mut pieces: Vec<String> = code.split('.').map(str::to_owned).collect();
    let mut sig = URL_SAFE_NO_PAD.decode(&pieces[2]).unwrap();
    sig[0] ^= 1;
    pieces[2] = URL_SAFE_NO_PAD.encode(sig);
    let (expired, _) = host
        .registry()
        .issue("localhost:8443", None, Duration::ZERO)
        .unwrap();
    for code in [pieces.join("."), expired] {
        let mut ws = host.connect(None).await;
        send(&mut ws, 0, "enroll", json!({"name":"another","code":code,"cert_pem":another.cert.pem(),"fingerprint":hex::encode(Sha256::digest(another.cert.der()))})).await;
        assert_eq!(recv(&mut ws).await.kind, "reject");
    }
    let mut ws = host.connect(Some(&child)).await;
    assert_eq!(hello(&mut ws).await.kind, "hello_ok");
    host.registry().revoke("win").unwrap();
    host.state.child_hub.remove("win");
    send(&mut ws, 0, "heartbeat", json!({})).await;
    let closed = timeout(WAIT, ws.next()).await.unwrap();
    assert!(!matches!(closed, Some(Ok(Message::Text(_)))));
    host.finish().await;
}

#[test]
fn generated_secrets_have_private_permissions() {
    let home = tempfile::tempdir().unwrap();
    let state = AppState::new(
        ConfigV2::default(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", Some("test-secret".into())),
        None,
    );
    child_mtls::initialize(home.path(), &state).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for file in ["host-key.pem", "host.secret"] {
            assert_eq!(
                std::fs::metadata(home.path().join(file))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
}

async fn admin(host: &TestHost, method: &str, path: &str, body: Value) -> Value {
    let (status, response) = admin_with_status(host, method, path, body).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    response
}

async fn admin_with_status(
    host: &TestHost,
    method: &str,
    path: &str,
    body: Value,
) -> (axum::http::StatusCode, Value) {
    use axum::{body::Body, http::Request};
    use base64::engine::general_purpose::STANDARD;
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(
            "authorization",
            format!("Basic {}", STANDARD.encode("admin:test-secret")),
        )
        .header("host", "host.example:8000")
        .header("origin", "http://host.example:8000")
        .header("x-kotoyose-admin", "1")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = kotoyose_server::build_router(host.state.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let body =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    (status, body)
}

#[tokio::test]
async fn admin_purges_only_revoked_children_and_old_certificates_stay_rejected() {
    use axum::http::StatusCode;

    let child = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, false)],"codes":[]}))).await;
    let child_path = "/admin/children/win";
    let (status, body) = admin_with_status(
        &host,
        "DELETE",
        &format!("{child_path}?purge=true"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["detail"], "revoke child before deleting");
    let listed = admin(&host, "GET", "/admin/children", json!({})).await;
    assert_eq!(listed["children"][0]["name"], "win");
    assert_eq!(listed["children"][0]["revoked"], false);
    let mut ws = host.connect(Some(&child)).await;
    assert_eq!(hello(&mut ws).await.kind, "hello_ok");

    let revoked = admin(&host, "DELETE", child_path, json!({})).await;
    assert_eq!(revoked["status"], "ok");
    let path = format!("{child_path}?purge=1");
    let deleted = admin(&host, "DELETE", &path, json!({})).await;
    assert_eq!(deleted["status"], "deleted");
    let listed = admin(&host, "GET", "/admin/children", json!({})).await;
    assert_eq!(listed["children"], json!([]));
    let saved: Value =
        serde_json::from_slice(&std::fs::read(host.home.path().join("children.json")).unwrap())
            .unwrap();
    assert_eq!(saved["children"], json!([]));

    let mut reconnect = host.connect(Some(&child)).await;
    let rejection = hello(&mut reconnect).await;
    assert_eq!(rejection.kind, "reject");
    assert_eq!(rejection.payload["reason"], "unknown child");
    let (status, body) = admin_with_status(&host, "DELETE", &path, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "child not found");
    host.finish().await;
}

#[tokio::test]
async fn admin_lists_persisted_offline_children_issues_real_codes_and_revokes() {
    let child = identity();
    let mut offline = record(&child, false);
    offline["name"] = json!("offline");
    offline["last_heartbeat"] = json!("2026-11-01T00:00:00Z");
    let mut revoked = record(&child, true);
    revoked["name"] = json!("revoked");
    let host = TestHost::start(Some(
        json!({"children":[record(&child, false),offline,revoked],"codes":[]}),
    ))
    .await;
    let listed = admin(&host, "GET", "/admin/children", json!({})).await;
    assert_eq!(listed["children"][0]["state"], "waiting");
    assert_eq!(listed["children"][1]["state"], "disconnected");
    assert_eq!(listed["children"][2]["state"], "revoked");
    assert!(listed["children"][0].get("cert_pem").is_none());
    let enrollment = admin(
        &host,
        "POST",
        "/admin/children/enroll",
        json!({"name":"win-lut","address":format!("localhost:{}",host.port)}),
    )
    .await;
    let new_child = identity();
    let mut ws = host.connect(None).await;
    send(&mut ws, 0, "enroll", json!({"name":"win-lut","code":enrollment["code"],"cert_pem":new_child.cert.pem(),"fingerprint":hex::encode(Sha256::digest(new_child.cert.der()))})).await;
    assert_eq!(recv(&mut ws).await.kind, "enroll_ok");
    let mut ws = host.connect(Some(&new_child)).await;
    assert_eq!(hello(&mut ws).await.kind, "hello_ok");
    let listed = admin(&host, "GET", "/admin/children", json!({})).await;
    assert_eq!(listed["children"][3]["state"], "online");
    admin(&host, "DELETE", "/admin/children/win-lut", json!({})).await;
    assert!(!host.state.child_hub.names().contains(&"win-lut".into()));
    let mut ws = host.connect(Some(&new_child)).await;
    assert_eq!(hello(&mut ws).await.payload["reason"], "child revoked");
    let restarted = AppState::new(
        ConfigV2::default(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    );
    let loaded = child_mtls::initialize(host.home.path(), &restarted).unwrap();
    assert_eq!(loaded.children()[3]["generation"], 2);
    assert_eq!(loaded.children()[3]["revoked"], true);
    host.finish().await;
}

#[tokio::test]
async fn hello_requires_the_existing_windows_protocol_version() {
    let child = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, false)],"codes":[]}))).await;
    let mut ws = host.connect(Some(&child)).await;
    send(&mut ws, 0, "hello", json!({"protocol":1,"version":"1.5.1"})).await;
    assert_eq!(recv(&mut ws).await.payload["reason"], "protocol mismatch");
    assert!(host.state.child_hub.names().is_empty());
    let mut ws = host.connect(Some(&child)).await;
    assert_eq!(hello(&mut ws).await.kind, "hello_ok");
    host.finish().await;
}

#[tokio::test]
async fn initial_and_manual_catalogs_follow_child_hello_features() {
    let child = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, false)],"codes":[]}))).await;
    let mut rows = kotoyose_protocol::bundled_declarations();
    let pinned = rows.iter_mut().find(|row| row.id == "cursor-cli").unwrap();
    let mut document: Value = serde_json::from_str(&pinned.document).unwrap();
    for platform in document["platforms"].as_object_mut().unwrap().values_mut() {
        platform
            .as_object_mut()
            .unwrap()
            .remove("official_installer");
    }
    *pinned = kotoyose_protocol::parse_declaration(document.to_string().as_bytes()).unwrap();
    let all_count = rows.len();
    *host.state.declarations.write().await = rows;

    for (features, count) in [
        (json!(["provider-data/1"]), 1),
        (
            json!(["provider-data/1", "provider-data-official/1"]),
            all_count,
        ),
    ] {
        let mut ws = host.connect(Some(&child)).await;
        send(
            &mut ws,
            0,
            "hello",
            json!({"protocol":2,"features":features}),
        )
        .await;
        assert_eq!(recv(&mut ws).await.kind, "hello_ok");
        let initial = recv(&mut ws).await;
        assert_eq!(initial.kind, "provider_catalog");
        let offers = initial.payload["offers"].as_array().unwrap();
        assert_eq!(offers.len(), count);
        if count == 1 {
            assert_eq!(offers[0]["id"], "cursor-cli");
        }
        admin(
            &host,
            "POST",
            "/admin/children/win/push-declarations",
            json!({}),
        )
        .await;
        let pushed = recv(&mut ws).await;
        assert_eq!(pushed.kind, initial.kind);
        assert_eq!(pushed.payload, initial.payload);
    }
    host.finish().await;
}

#[tokio::test]
async fn legacy_stream_payloads_preserve_mtls_connection() {
    let child = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, false)],"codes":[]}))).await;
    let mut ws = host.connect(Some(&child)).await;
    send(&mut ws, 0, "hello", json!({"protocol":2,"platform":"windows-x64","features":[],"providers":[{"provider":"grok-build","sha256":"abc","capability":"unrestricted"}],"workspace_policy":{"workspace_roots":["C:\\work"]}})).await;
    assert_eq!(recv(&mut ws).await.kind, "hello_ok");
    let info = host.state.child_hub.child_info("win").unwrap();
    assert_eq!(info.platform.as_deref(), Some("windows-x64"));
    assert_eq!(info.workspace_roots, ["C:\\work"]);
    assert_eq!(info.providers[0]["sha256"], "abc");
    let listed = admin(&host, "GET", "/admin/children", json!({})).await;
    let child = &listed["children"][0];
    assert_eq!(child["state"], "online");
    assert_eq!(child["child_state"], child["state"]);
    assert_eq!(child["platform"], "windows-x64");
    assert_eq!(child["workspace_roots"], json!(["C:\\work"]));
    let persisted: Value =
        serde_json::from_slice(&std::fs::read(host.home.path().join("children.json")).unwrap())
            .unwrap();
    assert_eq!(persisted["children"][0]["platform"], "windows-x64");
    assert_eq!(child["info"]["platform"], "windows-x64");
    assert_eq!(child["info"]["workspace_roots"], json!(["C:\\work"]));
    assert_eq!(child["info"]["providers"][0]["sha256"], "abc");
    assert_eq!(child["info"]["features"], json!([]));

    for (kind, payload) in [
        (
            "error",
            json!({"message":"legacy failure","retryable":false,"partial_result":{},"diagnostics":{}}),
        ),
        ("event", json!({"type":"thinking_delta","text":12})),
        ("delta", json!({"text":42})),
        ("result", json!({"text":false})),
        (
            "error",
            json!({"type":"error","code":"v2","message":"native failure","retryable":true}),
        ),
    ] {
        let request =
            serde_json::from_value(json!({"alias":"remote","prompt":{"text":"hi"}})).unwrap();
        let mut events = host
            .state
            .child_hub
            .dispatch_turn("win", request)
            .await
            .unwrap();
        let turn = loop {
            let frame = recv(&mut ws).await;
            if frame.kind == "turn" {
                break frame;
            }
        };
        send(&mut ws, turn.stream, "event", json!({"kind":"turn"})).await;
        send(
            &mut ws,
            turn.stream,
            "event",
            json!({"kind":"future_progress"}),
        )
        .await;
        for (progress, expected) in [
            (
                json!({"kind":"thinking","summary":"thinking"}),
                "thinking_delta",
            ),
            (
                json!({"kind":"tool_use","tool_name":"Read","summary":"read","payload":{"tool_use_id":"legacy-tool"}}),
                "tool_call",
            ),
            (
                json!({"kind":"tool_result","summary":"done","payload":{"tool_use_id":"legacy-tool","is_error":true}}),
                "tool_result",
            ),
        ] {
            send(&mut ws, turn.stream, "event", progress).await;
            let event = timeout(WAIT, events.next()).await.unwrap().unwrap();
            let value = serde_json::to_value(event).unwrap();
            assert_eq!(value["type"], expected);
            if expected.starts_with("tool_") {
                assert_eq!(value["id"], "legacy-tool");
            }
            if expected == "tool_result" {
                assert_eq!(value["is_error"], true);
            }
        }
        send(&mut ws, turn.stream, kind, payload.clone()).await;
        let event = timeout(WAIT, events.next()).await.unwrap().unwrap();
        let TurnEvent::Error { code, message, .. } = event else {
            panic!("expected stream error")
        };
        if payload["message"] == "legacy failure" {
            assert_eq!(code, "child_error");
            assert_eq!(message, "legacy failure");
        }
        assert!(host.state.child_hub.child_info("win").is_some());
        send(&mut ws, 0, "heartbeat", json!({})).await;
        assert_eq!(recv(&mut ws).await.kind, "heartbeat");
        drop(events);
    }
    host.finish().await;
}

#[cfg(unix)]
fn publish_update(host: &TestHost, version: &str, build: &str, bytes: &[u8]) -> Value {
    let root = host.state.update_dir.join("windows-x64");
    let snapshot = root.join(format!(".release-{version}"));
    std::fs::create_dir_all(&snapshot).unwrap();
    let offer = json!({"version":version,"build_id":build,"sha256":hex::encode(Sha256::digest(bytes)),"size":bytes.len()});
    std::fs::write(snapshot.join("offer.json"), offer.to_string()).unwrap();
    std::fs::write(
        snapshot.join(format!("KotoyoseChild-Setup-{version}.exe")),
        bytes,
    )
    .unwrap();
    std::os::unix::fs::symlink(format!(".release-{version}"), root.join("next")).unwrap();
    std::fs::rename(root.join("next"), root.join("current")).unwrap();
    offer
}

async fn update_hello(ws: &mut Socket, build: &str) {
    // v1.4.5 Windows omits platform.
    send(
        ws,
        0,
        "hello",
        json!({"protocol":2,"features":["app-update/1"],"build_id":build}),
    )
    .await;
    assert_eq!(recv(ws).await.kind, "hello_ok");
}

#[cfg(unix)]
#[tokio::test]
async fn legacy_windows_child_downloads_exact_published_package() {
    use base64::engine::general_purpose::STANDARD;
    let child = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, false)],"codes":[]}))).await;
    let bytes: Vec<u8> = (0..(2 * 65536 + 123)).map(|n| (n % 251) as u8).collect();
    let offer = publish_update(&host, "2.0.0", &"b".repeat(40), &bytes);
    let mut ws = host.connect(Some(&child)).await;
    update_hello(&mut ws, &"a".repeat(40)).await;
    let frame = recv(&mut ws).await;
    assert_eq!(frame.stream, 0);
    assert_eq!(frame.kind, "app_update_offer");
    assert_eq!(frame.payload, offer);
    send(
        &mut ws,
        0,
        "app_update_get",
        json!({"sha256":offer["sha256"]}),
    )
    .await;
    let mut received = Vec::new();
    let mut chunks = 0;
    loop {
        let frame = recv(&mut ws).await;
        assert_eq!(frame.stream, 0);
        match frame.kind.as_str() {
            "app_update_chunk" => {
                assert_eq!(frame.payload["offset"], received.len());
                let chunk = STANDARD
                    .decode(frame.payload["data"].as_str().unwrap())
                    .unwrap();
                assert_eq!(chunk.len(), (bytes.len() - received.len()).min(65536));
                received.extend(chunk);
                chunks += 1;
            }
            "app_update_end" => {
                assert_eq!(frame.payload, json!({}));
                break;
            }
            "heartbeat" => {}
            kind => panic!("unexpected {kind}"),
        }
    }
    assert_eq!(chunks, 3);
    assert_eq!(received, bytes);
    assert_eq!(hex::encode(Sha256::digest(received)), offer["sha256"]);
    send(&mut ws, 0, "heartbeat", json!({})).await;
    assert_eq!(recv(&mut ws).await.kind, "heartbeat");
    host.finish().await;
}

#[cfg(unix)]
#[tokio::test]
async fn wrong_update_digest_returns_error_and_preserves_connection() {
    let child = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, false)],"codes":[]}))).await;
    publish_update(&host, "2.0.0", &"b".repeat(40), b"installer");
    let mut ws = host.connect(Some(&child)).await;
    update_hello(&mut ws, &"a".repeat(40)).await;
    assert_eq!(recv(&mut ws).await.kind, "app_update_offer");
    send(
        &mut ws,
        0,
        "app_update_get",
        json!({"sha256":"0".repeat(64)}),
    )
    .await;
    let error = recv(&mut ws).await;
    assert_eq!(error.stream, 0);
    assert_eq!(error.kind, "app_update_error");
    assert_eq!(error.payload, json!({}));
    send(&mut ws, 0, "heartbeat", json!({})).await;
    assert_eq!(recv(&mut ws).await.kind, "heartbeat");
    host.finish().await;
}

#[cfg(unix)]
#[tokio::test]
async fn matching_child_build_receives_no_update_offer() {
    let child = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, false)],"codes":[]}))).await;
    publish_update(&host, "2.0.0", &"b".repeat(40), b"installer");
    let mut ws = host.connect(Some(&child)).await;
    update_hello(&mut ws, &"b".repeat(40)).await;
    send(&mut ws, 0, "heartbeat", json!({})).await;
    assert_eq!(recv(&mut ws).await.kind, "heartbeat");
    assert!(
        timeout(Duration::from_millis(100), ws.next())
            .await
            .is_err()
    );
    host.finish().await;
}

#[cfg(unix)]
#[tokio::test]
async fn heartbeat_refreshes_and_withdraws_update_offer() {
    let child = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, false)],"codes":[]}))).await;
    let mut ws = host.connect(Some(&child)).await;
    update_hello(&mut ws, &"a".repeat(40)).await;
    let offer = publish_update(&host, "2.0.0", &"b".repeat(40), b"installer");
    async fn next_offer(ws: &mut Socket) -> Frame {
        timeout(Duration::from_secs(20), async {
            loop {
                let frame = recv(ws).await;
                if frame.kind == "app_update_offer" {
                    return frame;
                }
                assert_eq!(frame.kind, "heartbeat");
                send(ws, 0, "heartbeat", json!({})).await;
            }
        })
        .await
        .unwrap()
    }
    // Each recv normally uses a shorter timeout; await the heartbeat before reading.
    tokio::time::sleep(Duration::from_secs(15)).await;
    assert_eq!(next_offer(&mut ws).await.payload, offer);
    let offer = publish_update(&host, "2.1.0", &"c".repeat(40), b"new installer");
    tokio::time::sleep(Duration::from_secs(15)).await;
    assert_eq!(next_offer(&mut ws).await.payload, offer);
    std::fs::remove_file(host.state.update_dir.join("windows-x64/current")).unwrap();
    tokio::time::sleep(Duration::from_secs(15)).await;
    assert_eq!(next_offer(&mut ws).await.payload, json!({}));
    host.finish().await;
}

#[tokio::test]
async fn oversized_outbound_frame_does_not_disconnect_child() {
    let child = identity();
    let host = TestHost::start(Some(json!({"children":[record(&child, false)],"codes":[]}))).await;
    let mut ws = host.connect(Some(&child)).await;
    assert_eq!(hello(&mut ws).await.kind, "hello_ok");
    host.state
        .child_hub
        .send(
            "win",
            Frame {
                stream: 1,
                kind: "turn".into(),
                payload: json!({"prompt":"x".repeat(1024 * 1024)}),
            },
        )
        .await
        .unwrap();
    host.state
        .child_hub
        .send(
            "win",
            Frame {
                stream: 3,
                kind: "probe".into(),
                payload: json!({}),
            },
        )
        .await
        .unwrap();
    let next = recv(&mut ws).await;
    assert_eq!(next.stream, 3);
    assert_eq!(next.kind, "probe");
    assert_eq!(host.state.child_hub.names(), ["win"]);
    host.finish().await;
}
