use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use kotoyose_domain::{Alias, AuthConfig, ConfigV2, Connection, DataPolicy, Driver, Placement};
use kotoyose_protocol::{Frame, delegation_relay::FEATURE};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::json;
use tokio::{
    sync::mpsc,
    time::{Duration, timeout},
};
use tower::ServiceExt;

#[tokio::test]
async fn detached_child_chat_sends_a_grant_only_to_a_relay_child() {
    let place = Placement::Child("gpu".into());
    for (supported, policy, expected) in [
        (true, DataPolicy::NoTraining, true),
        (false, DataPolicy::NoTraining, false),
        (true, DataPolicy::TrainingAllowed, false),
    ] {
        let mut config = ConfigV2::default();
        config.connections.insert(
            "conn".into(),
            Connection {
                driver: Driver::Codex,
                auth: AuthConfig::Subscription {
                    config_dir: None,
                    home: None,
                },
                on: place.clone(),
                provider: None,
                data_policy: policy,
                show_quota: false,
            },
        );
        let worker = Alias {
            connection: "conn".into(),
            model: "example-model".into(),
            place: place.clone(),
            ..Default::default()
        };
        config.aliases.insert(
            "boss".into(),
            Alias {
                delegates: vec!["worker".into()],
                ..worker.clone()
            },
        );
        config.aliases.insert("worker".into(), worker);
        let state = AppState::new(
            config,
            None,
            StoragePool::memory(),
            AdminAuthConfig::new("admin", None),
            None,
        );
        let (tx, mut rx) = mpsc::channel(8);
        if supported {
            state.child_hub.register_child_with_info(
                "gpu",
                tx,
                Some(kotoyose_server::child_hub::ChildHelloInfo {
                    platform: None,
                    features: vec![FEATURE.into()],
                    providers: vec![],
                    workspace_roots: vec![],
                }),
            );
        } else {
            state.child_hub.register_child("gpu", tx);
        }
        let app = build_router(state.clone());
        let request = Request::builder()
            .method("POST")
            .uri("http://localhost/admin/chat/completions")
            .header("origin", "http://localhost")
            .header("x-kotoyose-admin", "1")
            .header("content-type", "application/json")
            .header("x-conversation-key", "conversation")
            .header("x-kotoyose-detach", "1")
            .body(Body::from(
                json!({"model":"boss","stream":true,"messages":[{"role":"user","content":"hi"}]})
                    .to_string(),
            ))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let turn = timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(turn.kind, "turn");
        if expected {
            let token = turn.payload["delegation"]["token"].as_str().unwrap();
            let grant = state.delegation.caller_for_token(token).unwrap();
            assert!(!grant.parent_turn_id().is_empty());
        } else {
            assert!(turn.payload.get("delegation").is_none());
        }
        state
            .child_hub
            .handle_incoming_frame(
                "gpu",
                Frame {
                    stream: turn.stream,
                    kind: "result".into(),
                    payload: json!({"text":"done","finish_reason":"stop"}),
                },
            )
            .await
            .unwrap();
    }
}
