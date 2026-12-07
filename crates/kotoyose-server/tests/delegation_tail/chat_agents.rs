//! Console の Agents API と子の表示を検証する。
use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use tower::ServiceExt;

async fn request(
    state: std::sync::Arc<kotoyose_server::AppState>,
    method: &str,
    path: &str,
    csrf: bool,
) -> (u16, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"));
    if csrf {
        req = req
            .header("origin", "http://localhost")
            .header("x-kotoyose-admin", "1");
    }
    let response = kotoyose_server::build_router(state)
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn conversation_agents_lists_this_conversations_children_with_a_delivered_flag() {
    let h = harness();
    let parent = h.parent("team:project/thread", false);
    let running = h
        .start(&parent.caller(), named("reader", "hang"))
        .await
        .unwrap();
    let done = h
        .start(&parent.caller(), named("reader", "finished"))
        .await
        .unwrap();
    let done_id = done["task_id"].as_str().unwrap();
    let read = h
        .state
        .delegation
        .status(&parent.caller(), done_id, Some(WAIT))
        .await
        .unwrap();
    assert_eq!(read["status"], "completed");
    let other = h.parent("team:other", false);
    h.start(&other.caller(), named("reader", "hang"))
        .await
        .unwrap();
    let policy = h.state.config.read().await.clients["caller"].clone();
    for name in ["admin", "caller"] {
        let key = Caller::ApiKey {
            name: name.into(),
            policy: policy.clone(),
        };
        let task = h.start(&key, named("worker", "hang")).await.unwrap();
        // 書き込みの排他を次の主体へ空けるため、台帳に残る形で止める。
        let id = task["task_id"].as_str().unwrap();
        h.state.delegation.cancel(&key, id).await.unwrap();
    }
    let (status, body) = request(
        h.state.clone(),
        "GET",
        "/admin/chat/conversation-agents/team:project/thread",
        false,
    )
    .await;
    assert_eq!(status, 200);
    let agents = body["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 2);
    // 親の設定が分からない会話でも、連続回数の上限は既定の 30 になる。
    assert_eq!(body["chain"]["limit"], 30);
    let find = |id: &Value| agents.iter().find(|agent| &agent["task_id"] == id).unwrap();
    assert_eq!(find(&running["task_id"])["status"], "running");
    assert_eq!(find(&running["task_id"])["delivered"], false);
    assert_eq!(find(&running["task_id"])["label"], "reader");
    assert_eq!(find(&done["task_id"])["status"], "completed");
    assert_eq!(find(&done["task_id"])["delivered"], true);
    let (status, _) = request(
        h.state.clone(),
        "POST",
        &format!(
            "/admin/chat/agents/{}/cancel",
            running["task_id"].as_str().unwrap()
        ),
        false,
    )
    .await;
    assert_eq!(status, 403);
}

async fn get(h: &Harness, path: &str) -> Value {
    let (status, body) = request(h.state.clone(), "GET", path, false).await;
    assert_eq!(status, 200);
    body
}

async fn approval(h: &Harness, key: &str) -> Value {
    tokio::time::timeout(WAIT, async {
        loop {
            let body = get(h, &format!("/admin/chat/conversation-agents/{key}")).await;
            let found = body["agents"].as_array().and_then(|agents| {
                agents
                    .iter()
                    .find_map(|agent| agent["approvals"].get(0).cloned())
            });
            if let Some(approval) = found {
                return approval;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

async fn answer(h: &Harness, id: &str) {
    let response = kotoyose_server::build_router(h.state.clone())
        .oneshot(
            Request::post(format!("http://localhost/admin/chat/approvals/{id}"))
                .header("origin", "http://localhost")
                .header("x-kotoyose-admin", "1")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"decision":"allow_once"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
}

#[tokio::test]
async fn turns_list_excludes_child_turns() {
    let h = harness();
    let parent = h.parent("parent", false);
    h.start(&parent.caller(), named("reader", "hang"))
        .await
        .unwrap();
    let body = get(&h, "/admin/chat/turns").await;
    assert_eq!(body["turns"].as_array().unwrap().len(), 1);
    assert_eq!(body["turns"][0]["turn_id"], parent.turn.turn_id);
}

#[tokio::test]
async fn owner_cancel_cannot_reach_api_key_tasks() {
    let h = harness();
    let caller = Caller::ApiKey {
        name: "admin".into(),
        policy: h.state.config.read().await.clients["caller"].clone(),
    };
    for input in ["hang", "finished"] {
        let task = h.start(&caller, named("worker", input)).await.unwrap();
        let id = task["task_id"].as_str().unwrap();
        let (status, _) = request(
            h.state.clone(),
            "POST",
            &format!("/admin/chat/agents/{id}/cancel"),
            true,
        )
        .await;
        assert_eq!(status, 404);
        h.state.delegation.cancel(&caller, id).await.unwrap();
    }
}

#[tokio::test]
async fn owner_cancel_requires_csrf() {
    let h = harness();
    let parent = h.parent("parent", false);
    let task = h
        .start(&parent.caller(), named("reader", "hang"))
        .await
        .unwrap();
    let id = task["task_id"].as_str().unwrap();
    let (status, _) = request(
        h.state.clone(),
        "POST",
        &format!("/admin/chat/agents/{id}/cancel"),
        false,
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(h.state.delegation.running(), 1);
}

#[tokio::test]
async fn other_owners_cannot_read_the_agents_api() {
    let h = harness_with_auth(str::to_owned, Some("test-admin-token".into()));
    let parent = h.parent("auth", false);
    let child = h
        .start(&parent.caller(), named("reader", "hang"))
        .await
        .unwrap();
    let cancel = format!(
        "/admin/chat/agents/{}/cancel",
        child["task_id"].as_str().unwrap()
    );
    for (method, path) in [
        ("GET", "/admin/chat/agents"),
        ("GET", "/admin/chat/conversation-agents/parent"),
        ("POST", cancel.as_str()),
    ] {
        for bearer in [None, Some("sk-not-the-admin-token")] {
            let mut req = Request::builder()
                .method(method)
                .uri(format!("http://localhost{path}"))
                .header("origin", "http://localhost")
                .header("x-kotoyose-admin", "1");
            if let Some(token) = bearer {
                req = req.header("authorization", format!("Bearer {token}"));
            }
            let response = kotoyose_server::build_router(h.state.clone())
                .oneshot(req.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert!(matches!(response.status().as_u16(), 401 | 403));
        }
    }
    assert_eq!(h.state.delegation.running(), 1);
}

#[tokio::test]
async fn an_idle_parents_child_approval_shows_in_the_agents_api_and_can_be_answered() {
    let h = harness();
    let parent = h.parent("idle", true);
    h.start(&parent.caller(), named("writer", "approve-later"))
        .await
        .unwrap();
    delegation_wake::end_parent(&h, &parent.turn).await;
    h.script.request_approval.notify_one();
    let card = approval(&h, "idle").await;
    assert_eq!(card["tool_kind"], "execute");
    assert_eq!(card["title"], "Run a command");
    answer(&h, card["request_id"].as_str().unwrap()).await;
    h.until_running(0).await;
    let body = get(&h, "/admin/chat/conversation-agents/idle").await;
    assert_eq!(body["agents"][0]["approvals"], json!([]));
}

#[tokio::test]
async fn an_unanswered_approval_moves_into_the_next_parent_turn() {
    let h = harness();
    let parent = h.parent("move", true);
    h.start(&parent.caller(), named("writer", "approve-later"))
        .await
        .unwrap();
    delegation_wake::end_parent(&h, &parent.turn).await;
    h.script.request_approval.notify_one();
    let card = approval(&h, "move").await;
    let next = delegation_wake::start_parent(&h, "move", json!({})).await;
    let id = card["request_id"].as_str().unwrap();
    assert!(next.pending_approval_ids().contains(&id.to_owned()));
    answer(&h, id).await;
    until(|| !next.pending_approval_ids().contains(&id.to_owned())).await;
}

#[tokio::test]
async fn an_approval_is_mirrored_into_whichever_parent_turn_is_running() {
    let h = harness();
    let parent = h.parent("mirror", true);
    h.start(&parent.caller(), named("writer", "approve-later"))
        .await
        .unwrap();
    delegation_wake::end_parent(&h, &parent.turn).await;
    let next = delegation_wake::start_parent(&h, "mirror", json!({})).await;
    h.script.request_approval.notify_one();
    let card = approval(&h, "mirror").await;
    let id = card["request_id"].as_str().unwrap();
    assert!(events_of(&next).await.iter().any(
        |event| matches!(event, TurnEvent::PermissionRequest { request_id, .. } if request_id == id)
    ));
    assert!(parent.turn.pending_approval_ids().is_empty());
}

#[tokio::test]
async fn progress_stays_with_the_launching_turn() {
    let h = harness();
    let parent = h.parent("progress", true);
    h.start(&parent.caller(), named("writer", "approve-later"))
        .await
        .unwrap();
    assert!(!progress(&events_of(&parent.turn).await).is_empty());
    delegation_wake::end_parent(&h, &parent.turn).await;
    let next = delegation_wake::start_parent(&h, "progress", json!({})).await;
    h.script.request_approval.notify_one();
    let card = approval(&h, "progress").await;
    answer(&h, card["request_id"].as_str().unwrap()).await;
    h.until_running(0).await;
    assert!(progress(&events_of(&next).await).is_empty());
}

#[tokio::test]
async fn summary_counts_running_agents_and_approvals() {
    let h = harness();
    let parent = h.parent("counts", true);
    h.start(&parent.caller(), named("writer", "approve"))
        .await
        .unwrap();
    h.start(&parent.caller(), named("reader", "hang"))
        .await
        .unwrap();
    approval(&h, "counts").await;
    let body = get(&h, "/admin/chat/agents").await;
    assert_eq!(
        body["conversations"]["counts"],
        json!({
            "running": 2, "approvals": 1, "pending_notices": 0,
            "parent_turn_id": parent.turn.turn_id, "last_wake": null
        })
    );
}

#[tokio::test(start_paused = true)]
async fn the_summary_keeps_a_conversation_after_its_wake_took_the_notices() {
    let h = harness();
    let key = "recent-wake";
    let parent = delegation_wake::start_parent(&h, key, json!({})).await;
    delegation_wake::finish_after_parent(&h, &parent, key).await;
    delegation_wake::wake_request(&h).await;
    h.until_running(0).await;
    // 再購読の期限が切れた後も自動起動の要約を返す。
    tokio::time::sleep(Duration::from_secs(61)).await;
    let body = get(&h, "/admin/chat/agents").await;
    let row = &body["conversations"][key];
    assert_eq!(row["pending_notices"], 0);
    assert_eq!(row["running"], 0);
    assert!(row["last_wake"]["turn_id"].is_string());
    assert!(row["last_wake"]["started_at"].is_string());
}

#[tokio::test(start_paused = true)]
async fn turn_summary_and_turn_started_carry_turn_origin() {
    let h = harness();
    let key = "wake-origin";
    let parent = delegation_wake::start_parent(&h, key, json!({})).await;
    delegation_wake::finish_after_parent(&h, &parent, key).await;
    delegation_wake::wake_request(&h).await;
    let body = get(&h, "/admin/chat/turns").await;
    let wake = body["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["turn_origin"] == "wake")
        .unwrap();
    assert_eq!(wake["wake_notices"][0]["agent"], "reader");
    let id = wake["turn_id"].as_str().unwrap();
    let response = kotoyose_server::build_router(h.state.clone())
        .oneshot(
            Request::get(format!("http://localhost/admin/chat/turns/{id}/events"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let started: Value = String::from_utf8(bytes.to_vec())
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.strip_prefix("data: ")?).ok())
        .find(|event| event["kind"] == "turn_started")
        .unwrap();
    assert_eq!(started["turn_origin"], "wake");
    let direct = body["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["turn_origin"] != "wake")
        .unwrap();
    assert!(direct["turn_origin"].is_null());
    assert!(direct["wake_notices"].is_null());
    assert_eq!(started["wake_notices"], wake["wake_notices"]);
}
