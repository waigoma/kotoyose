//! 実際に委譲した子の終了から、親の自動起床までを検証する。
use super::*;
use kotoyose_server::turn_start::{TurnStart, start_turn};

pub(super) async fn start_parent(h: &Harness, key: &str, settings: Value) -> Arc<LiveTurn> {
    let mut body = json!({
        "model":"boss", "stream":true,
        "messages":[{"role":"user", "content":"hang"}],
    });
    body.as_object_mut()
        .unwrap()
        .extend(settings.as_object().unwrap().clone());
    start_turn(
        h.state.clone(),
        TurnStart {
            policy: None,
            owner: "admin".into(),
            conversation_key: key.into(),
            body: serde_json::from_value(body).unwrap(),
            approvals: true,
            origin: TurnOrigin::Direct,
            default_timeout_seconds: None,
        },
    )
    .await
    .unwrap()
}

pub(super) async fn end_parent(h: &Harness, parent: &LiveTurn) {
    assert!(h.state.turns.cancel(&parent.turn_id));
    parent.wait_end().await;
}

pub(super) async fn wake_request(h: &Harness) -> TurnRequest {
    until(|| {
        h.script
            .requests()
            .iter()
            .any(|req| task_of(req).starts_with("<agent-notification>"))
    })
    .await;
    h.script
        .requests()
        .into_iter()
        .find(|req| task_of(req).starts_with("<agent-notification>"))
        .unwrap()
}

pub(super) async fn finish_after_parent(h: &Harness, parent: &Arc<LiveTurn>, key: &str) {
    let grant = h
        .state
        .delegation
        .issue(GrantSpec {
            owner: "admin".into(),
            policy: None,
            parent_alias: "boss".into(),
            parent_conversation_key: key.into(),
            approvals: true,
            parent_compose: None,
            origin: TurnOrigin::Direct,
        })
        .unwrap();
    h.state.delegation.attach(&grant, parent.clone());
    h.start(&Caller::Grant(grant), named("reader", "finish-later"))
        .await
        .unwrap();
    end_parent(h, parent).await;
}

#[tokio::test(start_paused = true)]
async fn an_idle_parent_is_woken_when_an_agent_finishes() {
    let h = harness();
    let key = "idle-parent";
    let parent = start_parent(&h, key, json!({})).await;
    finish_after_parent(&h, &parent, key).await;
    let request = wake_request(&h).await;
    assert!(task_of(&request).contains("ok:finish-later"));
    let row = h
        .state
        .sessions
        .latest_parent_turn("admin", key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.metadata["turn_origin"], "wake");
    assert_eq!(row.metadata["wake_chain"], 1);
}

#[tokio::test(start_paused = true)]
async fn the_wake_uses_the_last_turn_settings() {
    let h = harness();
    let key = "last-settings";
    let first = start_parent(&h, key, json!({})).await;
    end_parent(&h, &first).await;
    let cwd = h.dir("b");
    let selection = json!({"model":"openai/m-fast","toolset":"coding","place":"host"});
    let last = start_parent(
        &h,
        key,
        json!({
            "cwd":cwd, "selection":selection, "reasoning_effort":"high"
        }),
    )
    .await;
    let before = h
        .state
        .sessions
        .latest_parent_turn("admin", key)
        .await
        .unwrap()
        .unwrap();
    finish_after_parent(&h, &last, key).await;
    let request = wake_request(&h).await;
    assert_eq!(
        request.alias_name,
        before.metadata["turn_settings"]["model"].as_str().unwrap()
    );
    assert_eq!(request.model, "m-fast");
    assert_eq!(request.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(request.cwd.as_deref(), Some(cwd.as_str()));
    assert!(request.approvals.is_some());
    let row = h
        .state
        .sessions
        .latest_parent_turn("admin", key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.metadata["turn_settings"]["selection"], selection);
    assert_eq!(
        row.metadata["turn_settings"],
        before.metadata["turn_settings"]
    );
}

#[tokio::test(start_paused = true)]
async fn api_key_children_never_wake_anyone() {
    let h = harness();
    let key = "key-child";
    let parent = start_parent(&h, key, json!({})).await;
    end_parent(&h, &parent).await;
    let caller = Caller::ApiKey {
        name: "caller".into(),
        policy: h.state.config.read().await.clients["caller"].clone(),
    };
    h.start(&caller, named("worker", "finish-later"))
        .await
        .unwrap();
    h.until_running(0).await;
    assert!(
        h.script
            .requests()
            .iter()
            .all(|req| !task_of(req).starts_with("<agent-notification>"))
    );
}

#[tokio::test(start_paused = true)]
async fn compose_parent_honours_its_toolset_background() {
    let h = harness_with(|yaml| {
        yaml.replace("  coding:\n", "  coding:\n    background: {auto_wake: 0}\n")
    });
    let key = "manual-compose";
    let parent = start_parent(
        &h,
        key,
        json!({
            "selection":{"model":"openai/m-fast","toolset":"coding","place":"host"}
        }),
    )
    .await;
    finish_after_parent(&h, &parent, key).await;
    h.until_running(0).await;
    assert_eq!(h.script.requests().len(), 2);
    assert_eq!(
        h.state.delegation.take_notices("admin", key).commit().len(),
        1
    );
}

async fn delete_session(h: &Harness, path: &str) -> axum::http::StatusCode {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    kotoyose_server::build_router(h.state.clone())
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("http://localhost/admin/sessions/{path}"))
                .header("authorization", "Basic YWRtaW46dGVzdA==")
                .header("origin", "http://localhost")
                .header("x-kotoyose-admin", "1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

async fn running_child(h: &Harness, key: &str) -> String {
    let parent = start_parent(h, key, json!({})).await;
    let grant = h
        .state
        .delegation
        .issue(GrantSpec {
            owner: "admin".into(),
            policy: None,
            parent_alias: "boss".into(),
            parent_conversation_key: key.into(),
            approvals: true,
            parent_compose: None,
            origin: TurnOrigin::Direct,
        })
        .unwrap();
    h.state.delegation.attach(&grant, parent.clone());
    let child = h
        .start(&Caller::Grant(grant), named("reader", "hang"))
        .await
        .unwrap();
    end_parent(h, &parent).await;
    until(|| h.state.turns.reserve("admin", key).is_ok()).await;
    child["task_id"].as_str().unwrap().into()
}

#[tokio::test(start_paused = true)]
async fn deleting_a_conversation_never_wakes_it_again() {
    let h = harness();
    let key = "deleted";
    let task = running_child(&h, key).await;
    assert_eq!(delete_session(&h, key).await, 204);
    h.until_running(0).await;
    let child = h
        .state
        .sessions
        .find_delegation(&task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        child.metadata["cancel_reason"],
        kotoyose_server::delegation::CancelReason::ConversationDeleted.text()
    );
    assert!(child.metadata.get("delivered_at").is_some());
    kotoyose_server::delegation::recover(h.state.clone()).await;
    assert!(
        h.state
            .delegation
            .take_notices("admin", key)
            .commit()
            .is_empty()
    );
    assert!(
        h.state
            .sessions
            .latest_parent_turn("admin", key)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(h.script.requests().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn partial_delete_keeps_the_agents_running() {
    let h = harness();
    let key = "partially-deleted";
    running_child(&h, key).await;
    assert_eq!(
        delete_session(
            &h,
            "partially-deleted?provider=other&runtime_session_id=other"
        )
        .await,
        204
    );
    assert_eq!(h.state.delegation.running(), 1);
    assert_eq!(delete_session(&h, key).await, 204);
    h.until_running(0).await;
}

#[tokio::test(start_paused = true)]
async fn a_deleted_key_can_delegate_again_after_its_last_child_ends() {
    let h = harness();
    let key = "reused";
    running_child(&h, key).await;
    assert_eq!(delete_session(&h, key).await, 204);
    h.until_running(0).await;

    let parent = start_parent(&h, key, json!({})).await;
    finish_after_parent(&h, &parent, key).await;
    assert!(task_of(&wake_request(&h).await).contains("ok:finish-later"));
}
