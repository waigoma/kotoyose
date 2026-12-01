use kotoyose_protocol::Frame;
use kotoyose_server::ChildHub;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::mpsc;

#[tokio::test]
async fn login_relay_keeps_output_input_and_exit_on_the_same_stream() {
    let hub = Arc::new(ChildHub::default());
    let (tx, mut child) = mpsc::channel(16);
    hub.register_child("desktop", tx);
    let mut login = hub
        .start_login(
            "desktop",
            json!({"provider":"claude","command":["auth","login","--claudeai"]}),
        )
        .await
        .unwrap();
    let start = child.recv().await.unwrap();
    assert_eq!(start.kind, "login");
    assert_eq!(start.payload["provider"], "claude");
    let output = Frame {
        stream: start.stream,
        kind: "login_output".into(),
        payload: json!({"url":"https://claude.ai/oauth/authorize","user_code":null}),
    };
    hub.handle_incoming_frame("other-child", output.clone())
        .await
        .unwrap();
    hub.handle_incoming_frame("desktop", output).await.unwrap();
    let received = login.recv().await.unwrap();
    assert_eq!(received.kind, "login_output");
    assert_eq!(received.payload["url"], "https://claude.ai/oauth/authorize");
    login.submit_code("accepted-code").await.unwrap();
    let input = child.recv().await.unwrap();
    assert_eq!(input.kind, "login_input");
    assert_eq!(input.stream, start.stream);
    assert_eq!(input.payload, json!({"code":"accepted-code"}));
    hub.handle_incoming_frame(
        "desktop",
        Frame {
            stream: start.stream,
            kind: "login_exit".into(),
            payload: json!({"returncode":0,"success":true}),
        },
    )
    .await
    .unwrap();
    let exit = login.recv().await.unwrap();
    assert_eq!(exit.kind, "login_exit");
    assert_eq!(exit.payload["success"], true);
    assert!(login.recv().await.is_none());
    assert!(login.submit_code("late-code").await.is_err());
    drop(login);
    assert!(child.try_recv().is_err());
}

#[tokio::test]
async fn cancelling_and_dropping_login_send_login_cancel() {
    let hub = Arc::new(ChildHub::default());
    let (tx, mut child) = mpsc::channel(16);
    hub.register_child("desktop", tx);
    let mut login = hub.start_login("desktop", json!({})).await.unwrap();
    let start = child.recv().await.unwrap();
    login.cancel().await.unwrap();
    let cancel = child.recv().await.unwrap();
    assert_eq!(cancel.kind, "login_cancel");
    assert_eq!(cancel.stream, start.stream);
    assert!(login.recv().await.is_none());
    let login = hub.start_login("desktop", json!({})).await.unwrap();
    let start = child.recv().await.unwrap();
    drop(login);
    let cancel = child.recv().await.unwrap();
    assert_eq!(cancel.kind, "login_cancel");
    assert_eq!(cancel.stream, start.stream);
}

#[tokio::test]
async fn replacing_or_disconnecting_child_closes_login_without_targeting_a_new_generation() {
    let hub = Arc::new(ChildHub::default());
    let (old_tx, mut old_child) = mpsc::channel(16);
    let old_id = hub.register_child("desktop", old_tx);
    let mut old_login = hub.start_login("desktop", json!({})).await.unwrap();
    old_child.recv().await.unwrap();
    let (new_tx, mut new_child) = mpsc::channel(16);
    let new_id = hub.register_child("desktop", new_tx);
    assert!(old_login.recv().await.is_none());
    assert!(old_login.submit_code("stale-code").await.is_err());
    drop(old_login);
    assert!(new_child.try_recv().is_err());
    let mut login = hub.start_login("desktop", json!({})).await.unwrap();
    new_child.recv().await.unwrap();
    hub.disconnect("desktop", &old_id);
    login.submit_code("current-code").await.unwrap();
    assert_eq!(new_child.recv().await.unwrap().kind, "login_input");
    hub.disconnect("desktop", &new_id);
    assert!(login.recv().await.is_none());
    assert!(login.submit_code("disconnected-code").await.is_err());
}

#[tokio::test]
async fn login_errors_are_terminal_and_offline_children_cannot_start() {
    let hub = Arc::new(ChildHub::default());
    assert!(hub.start_login("offline", json!({})).await.is_err());
    let (tx, mut child) = mpsc::channel(16);
    hub.register_child("desktop", tx);
    let mut login = hub.start_login("desktop", json!({})).await.unwrap();
    let start = child.recv().await.unwrap();
    hub.handle_incoming_frame(
        "desktop",
        Frame {
            stream: start.stream,
            kind: "login_error".into(),
            payload: json!({"message":"login denied"}),
        },
    )
    .await
    .unwrap();
    assert_eq!(login.recv().await.unwrap().kind, "login_error");
    assert!(login.recv().await.is_none());
}
