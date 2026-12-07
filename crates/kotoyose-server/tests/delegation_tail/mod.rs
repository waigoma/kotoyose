use super::*;

#[tokio::test]
async fn mirror_caps_tool_updates_at_32_and_never_carries_text() {
    let h = harness();
    let parent = h.parent("parent", false);
    h.ask(&parent.caller(), named("worker", "tools:40"))
        .await
        .unwrap();
    let events = events_of(&parent.turn).await;
    let updates: Vec<_> = progress(&events)
        .into_iter()
        .filter_map(|(_, _, summary)| summary)
        .collect();
    assert_eq!(updates.len(), 32);
    assert_eq!(updates[0], "Tool 0 — completed");
    assert_eq!(updates[31], "Tool 31 — completed");
    // 進捗の状態: 開始 1 件 + 道具 32 件 + 終了 1 件。
    assert_eq!(progress(&events).len(), 34);
    let wire = serde_json::to_string(&events).unwrap();
    assert!(!wire.contains("secret child text"), "{wire}");
    assert!(!wire.contains("secret child input"), "{wire}");
}

#[tokio::test]
async fn child_approval_mirrors_and_clears_in_parent() {
    let h = harness();
    let parent = h.parent("parent", true);
    let started = h
        .start(&parent.caller(), named("worker", "approve"))
        .await
        .unwrap();
    until(|| !parent.turn.pending_approval_ids().is_empty()).await;
    let ids = parent.turn.pending_approval_ids();
    assert_eq!(ids.len(), 1);
    let listed = serde_json::to_value(h.state.turns.list("admin")).unwrap();
    let summary = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|turn| turn["turn_id"] == parent.turn.turn_id.as_str())
        .unwrap();
    assert_eq!(summary["status"], "awaiting_approval");
    assert_eq!(
        summary["pending_approvals"][0]["request_id"],
        ids[0].as_str()
    );
    // 親自身の要求と見分けられるよう、題は子の名前で始まる。
    assert_eq!(
        summary["pending_approvals"][0]["title"],
        "worker: Run a command"
    );
    // 親のチャットから ID で答えると、子が続きを進める。
    assert!(
        h.state
            .approvals
            .decide("admin", &ids[0], ApprovalDecision::AllowOnce)
    );
    let id = started["task_id"].as_str().unwrap().to_owned();
    assert_eq!(
        h.state
            .delegation
            .status(&parent.caller(), &id, Some(WAIT))
            .await
            .unwrap()["text"],
        "decided:AllowOnce"
    );
    assert!(parent.turn.pending_approval_ids().is_empty());
    // 答えないまま子が終わった場合も、親の一覧から外れる。
    let hung = h
        .start(&parent.caller(), named("worker", "approve"))
        .await
        .unwrap();
    until(|| !parent.turn.pending_approval_ids().is_empty()).await;
    h.state
        .delegation
        .cancel(&parent.caller(), hung["task_id"].as_str().unwrap())
        .await
        .unwrap();
    until(|| parent.turn.pending_approval_ids().is_empty()).await;
}

#[tokio::test]
async fn child_turn_gets_no_grant() {
    let h = harness();
    let spec = |origin| GrantSpec {
        owner: "admin".into(),
        policy: None,
        parent_alias: "boss".into(),
        parent_conversation_key: "p".into(),
        approvals: false,
        parent_compose: None,
        origin,
    };
    let from = kotoyose_server::turn_start::DelegatedFrom {
        task_id: "task".into(),
        mode: "async",
        scope: "grant",
        parent_conversation_key: "p".into(),
        parent_turn_id: "t".into(),
        parent_alias: "boss".into(),
    };
    assert!(
        h.state
            .delegation
            .issue(spec(TurnOrigin::Delegated(from)))
            .is_none()
    );
    let grant = h.state.delegation.issue(spec(TurnOrigin::Direct)).unwrap();
    assert!(grant.token.starts_with("kyd_") && grant.token.len() == 4 + 32);
    assert!(h.state.delegation.caller_for_token(&grant.token).is_some());
    h.state.delegation.revoke(&grant.token);
    assert!(h.state.delegation.caller_for_token(&grant.token).is_none());
    assert!(Path::new(&h.dir("a")).exists());
    let _ = (Placement::Local, Surface::Read, ClientPolicy::default());
}

fn here() -> String {
    std::fs::canonicalize(std::env::current_dir().unwrap())
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

#[tokio::test]
async fn writers_without_any_cwd_still_exclude_each_other_on_the_host() {
    let h = harness();
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    // 読み取りの子は cwd が無くても排他しない。
    for _ in 0..2 {
        h.start(&caller, named("reader", "hang")).await.unwrap();
    }
    let first = h.start(&caller, named("worker", "hang")).await.unwrap();
    assert_eq!(
        error(h.start(&caller, named("worker", "hang")).await),
        format!(
            "Another agent that can write is already working in {}.",
            here()
        )
    );
    h.state
        .delegation
        .cancel(&caller, first["task_id"].as_str().unwrap())
        .await
        .unwrap();
    h.start(&caller, named("worker", "hang")).await.unwrap();
}

#[tokio::test]
async fn writers_without_any_cwd_exclude_each_other_on_a_child() {
    let h = harness();
    let (outbox, _inbox) = tokio::sync::mpsc::channel(8);
    h.state.child_hub.register_child("gpu", outbox);
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    h.start(&caller, named("remote", "hang")).await.unwrap();
    assert_eq!(
        error(h.start(&caller, named("remote", "hang")).await),
        "Another agent that can write is already working in <child default>."
    );
}

#[tokio::test]
async fn the_lock_is_free_by_the_time_the_caller_gets_the_result() {
    let h = harness();
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    let cwd = h.dir("a");
    for index in 0..16 {
        let result = h
            .ask(&caller, at(named("writer", &format!("w{index}")), &cwd))
            .await
            .unwrap();
        assert_eq!(result["text"], format!("ok:w{index}"));
    }
}

#[tokio::test]
async fn a_dropped_ask_cancels_the_child_and_returns_the_slot() {
    let h = harness();
    let parent = h.parent("parent", false);
    let cwd = h.dir("a");
    // 起動前・起動中・起動後のどこで破棄しても、子は止まり枠と排他が戻る。
    for yields in [0usize, 1, 2, 4, 8, 16] {
        let waiting = {
            let (state, caller) = (h.state.clone(), parent.caller());
            let call = at(named("writer", "hang"), &cwd);
            tokio::spawn(async move { state.delegation.ask(&state, &caller, call).await })
        };
        for _ in 0..yields {
            tokio::task::yield_now().await;
        }
        waiting.abort();
        let _ = waiting.await;
        h.until_running(0).await;
    }
    // 起動済みの子を確かに破棄する。
    let waiting = {
        let (state, caller) = (h.state.clone(), parent.caller());
        let call = at(named("writer", "hang"), &cwd);
        tokio::spawn(async move { state.delegation.ask(&state, &caller, call).await })
    };
    h.until_running(1).await;
    until(|| !h.script.requests().is_empty()).await;
    waiting.abort();
    let _ = waiting.await;
    h.until_running(0).await;
    let result = h
        .ask(&parent.caller(), at(named("writer", "after"), &cwd))
        .await
        .unwrap();
    assert_eq!(result["text"], "ok:after");
}

/// 動かせる候補が無い combo の 503 は、API キーの呼び出し側に候補の理由を見せない。
#[tokio::test]
async fn an_unrunnable_combo_hides_its_reasons_from_api_key_callers() {
    let h = harness_with(|yaml| {
        yaml.replace(
            "  cloud: {on: 'child:gpu', roots: [/srv]}",
            "  cloud: {on: 'child:gpu', roots: [/srv]}\n  nowhere: {on: 'child:nowhere'}",
        )
        .replace(
            "  group: {compose",
            "  dead: {compose: {model: deadcombo, toolset: ro, place: nowhere}}\n  group: {compose",
        )
        .replace(
            "pools:\n",
            "pools:\n  deadcombo: {candidates: [{model: openai/m-fast}]}\n",
        )
        .replace(
            "caller: {aliases: [worker, idler]",
            "caller: {aliases: [worker, idler, dead]",
        )
        .replace(
            "delegates: [worker, reader,",
            "delegates: [dead, worker, reader,",
        )
    });
    let key = Caller::ApiKey {
        name: "caller".into(),
        policy: h.state.config.read().await.clients["caller"].clone(),
    };
    let message = error(h.ask(&key, named("dead", "hi")).await);
    assert_eq!(message, "no available combo members");
    // 管理者が起こした親には、理由が付く。
    let parent = h.parent("p", false);
    let message = error(h.ask(&parent.caller(), named("dead", "hi")).await);
    assert!(
        message.starts_with("no available combo members: "),
        "{message}"
    );
}
