use super::*;

#[tokio::test]
async fn child_probe_sends_runtime_status_command() {
    let conn: Connection = serde_json::from_value(json!({
        "driver": "acp", "provider": "agy-cli", "show_quota": false,
        "auth": {"kind": "subscription"}
    }))
    .unwrap();
    let state = AppState::new(
        Default::default(),
        None,
        kotoyose_storage::StoragePool::memory(),
        crate::AdminAuthConfig::new("admin", None),
        None,
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    state.child_hub.register_child("desktop", tx);
    let peer = async {
        let frame = rx.recv().await.unwrap();
        assert_eq!(frame.kind, "status");
        let check = kotoyose_runtime::login::status_check("antigravity").unwrap();
        assert_eq!(
            frame.payload,
            json!({
                "provider": "antigravity", "profile": "agy-cli", "command": check.argv
            })
        );
        state
            .child_hub
            .handle_incoming_frame(
                "desktop",
                kotoyose_protocol::Frame {
                    stream: frame.stream,
                    kind: "status_result".into(),
                    payload: json!({"state": kotoyose_protocol::LoginState::LoggedIn}),
                },
            )
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(child_probe(&state, &conn, "desktop"), peer);
    assert_eq!(result, json!({"auth":"ok","quota":[]}));
}

#[test]
fn canonical_auth_preserves_console_states() {
    for (input, expected) in [
        ("logged_in", "ok"),
        ("ok", "ok"),
        ("expiring", "expiring"),
        ("expired", "expired"),
        ("logged_out", "logged_out"),
        ("login_required", "login_required"),
        ("unknown", "unknown"),
        ("unrecognized", "unknown"),
    ] {
        assert_eq!(canonical_auth(&json!(input)), expected);
    }
}
