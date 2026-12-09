use super::*;
use crate::{
    AdminAuthConfig, child_hub::ChildHelloInfo, delegation::GrantSpec, turn_start::TurnOrigin,
};
use kotoyose_domain::ConfigV2;
use kotoyose_protocol::TurnStartRequest;
use kotoyose_storage::StoragePool;
use serde_json::json;
use tokio::sync::mpsc;

fn state() -> Arc<AppState> {
    AppState::new(
        ConfigV2::from_yaml_str("version: 2\n").unwrap(),
        None,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", None),
        None,
    )
}

fn request(token: &str, message: serde_json::Value) -> Frame {
    Frame {
        stream: 0,
        kind: REQUEST.into(),
        payload: json!(RelayRequest {
            id: 1,
            token: token.into(),
            body: encode_body(message.to_string().as_bytes())
        }),
    }
}

#[tokio::test]
async fn grant_and_turn_binding_are_required_before_dispatch() {
    let state = state();
    let grant = state
        .delegation
        .issue_via(spec(), GrantChannel::ChildRelay)
        .unwrap();
    let loopback = state.delegation.issue(spec()).unwrap();
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let router = crate::build_router(state.clone());
    for (token, status) in [(&grant.token, 401), (&loopback.token, 200)] {
        let response = router
            .clone()
            .oneshot(
                Request::post("/v1/mcp")
                    .header("Authorization", format!("Bearer {token}"))
                    .body(Body::from(
                        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    let _loopback_binding =
        state
            .child_hub
            .delegation_relays
            .bind(&loopback.token, "gpu", "connection");
    let binding = state
        .child_hub
        .delegation_relays
        .bind(&grant.token, "gpu", "connection");
    let mut relay = Connection::default();
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    for (token, child, generation, method, status) in [
        ("unknown", "gpu", "connection", list.clone(), 401),
        (&loopback.token, "gpu", "connection", list.clone(), 401),
        (
            grant.token.as_str(),
            "other",
            "connection",
            list.clone(),
            403,
        ),
        (grant.token.as_str(), "gpu", "stale", list.clone(), 403),
        (grant.token.as_str(), "gpu", "connection", list.clone(), 200),
        (
            grant.token.as_str(),
            "gpu",
            "connection",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            202,
        ),
    ] {
        assert!(
            relay
                .accept(&state, child, generation, &request(token, method))
                .unwrap()
        );
        let response = relay.next().await.unwrap();
        assert_eq!(response.status, status);
        if status == 200 {
            let body: serde_json::Value =
                serde_json::from_slice(&decode_body(&response.body).unwrap()).unwrap();
            assert!(
                body["result"]["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|tool| tool["name"] == "ask_agent")
            );
            assert_eq!(response.content_type.as_deref(), Some("application/json"));
        }
        if status == 202 {
            assert!(response.body.is_empty());
        }
    }
    drop(binding);
    relay
        .accept(&state, "gpu", "connection", &request(&grant.token, list))
        .unwrap();
    assert_eq!(relay.next().await.unwrap().status, 403);
}

fn spec() -> GrantSpec {
    GrantSpec {
        owner: "admin".into(),
        policy: None,
        parent_alias: "boss".into(),
        parent_conversation_key: "conversation".into(),
        approvals: false,
        parent_compose: None,
        origin: TurnOrigin::Direct,
    }
}

#[tokio::test]
async fn accepted_ask_is_cancelled_by_frame_or_turn_end() {
    use crate::turns::TurnMeta;
    use std::time::Duration;
    const WAIT: Duration = Duration::from_secs(5);
    for ends_turn in [false, true] {
        let state = state();
        *state.config.write().await = ConfigV2::from_yaml_str(
            r#"
version: 2
connections:
  remote: {driver: codex, on: 'child:worker-machine', auth: {kind: subscription}}
aliases:
  boss: {connection: remote, model: test, place: 'child:worker-machine', delegates: [worker]}
  worker: {connection: remote, model: test, place: 'child:worker-machine'}
"#,
        )
        .unwrap();
        let (tx, mut worker) = mpsc::channel(4);
        state.child_hub.register_child("worker-machine", tx);
        let parent = state.turns.start_reserved(
            TurnMeta {
                owner: "admin".into(),
                conversation_key: "conversation".into(),
                interaction_id: 1,
                model: "boss".into(),
                request_id: "request".into(),
                context_breakdown: None,
                requested_pool: None,
                origin_child: false,
                turn_origin: None,
                wake_notices: None,
            },
            state.turns.reserve("admin", "conversation").unwrap(),
            |_, _| Box::pin(futures_util::stream::pending()),
        );
        let grant = state
            .delegation
            .issue_via(spec(), GrantChannel::ChildRelay)
            .unwrap();
        state.delegation.attach(&grant, parent.clone());
        let binding = state
            .child_hub
            .delegation_relays
            .bind(&grant.token, "gpu", "connection");
        let mut relay = Connection::default();
        relay
            .accept(
                &state,
                "gpu",
                "connection",
                &request(
                    &grant.token,
                    json!({
                        "jsonrpc":"2.0", "id":17, "method":"tools/call",
                        "params":{"name":"ask_agent", "arguments":{"alias":"worker","task":"wait"}}
                    }),
                ),
            )
            .unwrap();
        let turn = tokio::time::timeout(WAIT, async {
            tokio::select! {
                response = relay.next() => panic!("ask returned before launch: {}", response.unwrap().status),
                frame = worker.recv() => frame.unwrap(),
            }
        }).await.unwrap();
        assert_eq!(turn.kind, "turn");
        if ends_turn {
            drop(binding);
            let response = tokio::time::timeout(WAIT, relay.next())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(response.status, 410);
            let body: serde_json::Value =
                serde_json::from_slice(&decode_body(&response.body).unwrap()).unwrap();
            assert_eq!(body["id"], 17);
            assert_eq!(body["error"]["message"], "Delegation turn ended");
        } else {
            relay
                .accept(
                    &state,
                    "gpu",
                    "connection",
                    &Frame {
                        stream: 0,
                        kind: CANCEL.into(),
                        payload: json!({"id":1}),
                    },
                )
                .unwrap();
            assert!(futures_util::poll!(Box::pin(relay.next())).is_pending());
        }
        let cancel = tokio::time::timeout(WAIT, worker.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (cancel.kind.as_str(), cancel.stream),
            ("cancel", turn.stream)
        );
        state.turns.cancel(&parent.turn_id);
    }
}

#[tokio::test]
async fn turn_payload_and_binding_require_the_feature() {
    for features in [vec![FEATURE.into()], vec![]] {
        let state = state();
        let (tx, mut rx) = mpsc::channel(4);
        let capable = !features.is_empty();
        let generation = state.child_hub.register_child_with_info(
            "gpu",
            tx,
            Some(ChildHelloInfo {
                features,
                platform: None,
                providers: vec![],
                workspace_roots: vec![],
            }),
        );
        let request: TurnStartRequest = serde_json::from_value(json!({
            "alias":"boss", "prompt":"work", "delegation":{"token":"kyd_fixture"},
        }))
        .unwrap();
        let stream = state.child_hub.dispatch_turn("gpu", request).await.unwrap();
        let frame = rx.recv().await.unwrap();
        assert_eq!(
            frame.payload["delegation"]["token"].as_str(),
            capable.then_some("kyd_fixture")
        );
        assert_eq!(
            state
                .child_hub
                .delegation_relays
                .authorize("kyd_fixture", "gpu", &generation)
                .is_some(),
            capable
        );
        drop(stream);
        assert!(
            state
                .child_hub
                .delegation_relays
                .authorize("kyd_fixture", "gpu", &generation)
                .is_none()
        );
    }
}
