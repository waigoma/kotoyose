use super::*;
use std::process::Command;

#[tokio::test]
async fn list_and_compose_use_the_parent_place_when_frame_places_are_empty() {
    let h = harness_with(|yaml| yaml.replace("places: [host]", "places: []"));
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    let list = h.state.delegation.list(&h.state, &caller).await.unwrap();
    assert_eq!(list["hints"], json!(["compose.place defaults to host."]));
    assert_eq!(
        list["team"]["places"],
        json!([{"name":"host","on":"host","default":true,"usable":true,"note":null}])
    );
    let Target::Compose(mut request) = compose(None, None) else {
        unreachable!()
    };
    request.place = None;
    let call = AgentCall {
        target: Target::Compose(request),
        ..named("", "default")
    };
    assert_eq!(h.ask(&caller, call).await.unwrap()["text"], "ok:default");
    let api = Caller::ApiKey {
        name: "caller".into(),
        policy: h.state.config.read().await.clients["caller"].clone(),
    };
    let list = h.state.delegation.list(&h.state, &api).await.unwrap();
    assert_eq!(
        list["hints"],
        json!(["You have no team frame; delegate to the named agents above."])
    );
}

#[tokio::test]
async fn list_explains_why_a_child_place_is_unavailable() {
    let h = harness_with(|yaml| yaml.replace("places: [host]", "places: [cloud]"));
    let parent = h.parent("parent", false);
    let list = h
        .state
        .delegation
        .list(&h.state, &parent.caller())
        .await
        .unwrap();
    assert_eq!(list["team"]["places"][0]["usable"], false);
    assert_eq!(
        list["hints"],
        json!(["No place can run a composed agent right now: Child 'gpu' is not enrolled."])
    );
}

fn git(h: &Harness, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(h.root.path())
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_available() -> bool {
    if Command::new("git").arg("--version").output().is_err() {
        eprintln!("skipping worktree test: git is unavailable");
        return false;
    }
    true
}

fn init(h: &Harness) {
    git(h, &["init"]);
    std::fs::write(h.root.path().join("a/file"), "base").unwrap();
    git(h, &["add", "a"]);
    git(
        h,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "base",
        ],
    );
}

fn worktree(target: &str, task: &str) -> AgentCall {
    AgentCall {
        workspace: Workspace::Worktree,
        ..named(target, task)
    }
}

#[tokio::test]
async fn worktree_maps_cwd_and_keeps_a_different_write_lock_for_each_child() {
    if !git_available() {
        return;
    }
    let h = harness();
    init(&h);
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    let started = h.start(&caller, named("writer", "hang")).await.unwrap();
    let first = h.start(&caller, worktree("writer", "hang")).await.unwrap();
    let second = h.start(&caller, worktree("writer", "hang")).await.unwrap();
    until(|| h.script.requests().len() == 3).await;
    let id = |value: &Value| value["task_id"].as_str().unwrap().to_owned();
    let first_path = h
        .root
        .path()
        .join(format!(".worktrees/kotoyose-{}", id(&first)));
    let second_path = h
        .root
        .path()
        .join(format!(".worktrees/kotoyose-{}", id(&second)));
    let requests = h.script.requests();
    for path in [&first_path, &second_path] {
        let cwd = path.join("a").to_string_lossy().into_owned();
        assert!(
            requests
                .iter()
                .any(|request| request.cwd.as_deref() == Some(&cwd))
        );
    }
    let initial = h
        .state
        .sessions
        .find_delegation(&id(&first))
        .await
        .unwrap()
        .unwrap();
    let initial_worktree = &initial.metadata["worktree"];
    assert_eq!(
        initial_worktree["path"],
        first_path.to_string_lossy().as_ref()
    );
    assert!(initial_worktree["branch"].is_string());
    assert!(initial_worktree["base"].is_string());
    std::fs::write(second_path.join("a/file"), "edited").unwrap();
    let first = h
        .state
        .delegation
        .cancel(&caller, &id(&first))
        .await
        .unwrap();
    let second = h
        .state
        .delegation
        .cancel(&caller, &id(&second))
        .await
        .unwrap();
    let ended = h
        .state
        .sessions
        .find_delegation(&id(&first))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ended.metadata["worktree"], first["worktree"]);
    assert_eq!(ended.metadata["cancel_reason"], first["error"]);
    assert_eq!(first["worktree"]["removed"], true);
    assert_eq!(first["worktree"]["changed"], false);
    assert!(!first_path.exists());
    assert_eq!(second["worktree"]["removed"], false);
    assert_eq!(second["worktree"]["changed"], true);
    assert!(second_path.exists());
    h.state
        .delegation
        .cancel(&caller, &id(&started))
        .await
        .unwrap();
    let sync = h.ask(&caller, worktree("writer", "sync")).await.unwrap();
    assert_eq!(sync["worktree"]["removed"], true);
}

#[tokio::test]
async fn worktree_rejects_read_only_non_repo_and_destination_outside_roots() {
    if !git_available() {
        return;
    }
    let h = harness_with(|yaml| yaml.replace("roots: [ROOT]", "roots: [ROOT/a]"));
    let parent = h.parent("parent", false);
    let caller = parent.caller();
    assert_eq!(
        error(h.ask(&caller, worktree("looker", "x")).await),
        "worktree needs an agent that can write"
    );
    assert_eq!(
        error(h.ask(&caller, worktree("writer", "x")).await),
        "cwd is not inside a git repository"
    );
    init(&h);
    assert_eq!(
        error(h.ask(&caller, worktree("writer", "x")).await),
        "worktree is outside the place roots"
    );
    assert!(!h.root.path().join(".worktrees").exists());
    assert!(h.script.requests().is_empty());
}

#[tokio::test]
async fn child_worktree_canonical_cwd_can_differ_from_the_configured_root_spelling() {
    use kotoyose_protocol::{Frame, WORKTREE_FEATURE, worktree_kinds};
    use kotoyose_server::child_hub::ChildHelloInfo;

    let h = harness_with(|yaml| {
        yaml.replace("roots: [/srv]", "cwd: /link/repo, roots: [/link]")
            .replace(
                "writer: {compose: {model: openai/m-fast, toolset: work, place: host}}",
                "writer: {compose: {model: openai/m-fast, toolset: work, place: cloud}}",
            )
    });
    let parent = h.parent("parent", false);
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let hub = h.state.child_hub.clone();
    hub.register_child_with_info(
        "gpu",
        tx,
        Some(ChildHelloInfo {
            features: vec![WORKTREE_FEATURE.into()],
            ..Default::default()
        }),
    );
    let child = async {
        let create = rx.recv().await.unwrap();
        assert_eq!(create.kind, worktree_kinds::CREATE);
        assert_eq!(create.payload["cwd"], "/link/repo");
        let task_id = create.payload["task_id"].as_str().unwrap();
        let path = format!("/real/repo/.worktrees/kotoyose-{task_id}");
        hub.handle_incoming_frame("gpu", Frame {
            stream: create.stream, kind: worktree_kinds::CREATE_RESULT.into(),
            payload: json!({"cwd":path,"path":path,"branch":format!("kotoyose/{task_id}"),"base":"base"}),
        }).await.unwrap();
        let turn = rx.recv().await.unwrap();
        assert_eq!(turn.kind, "turn");
        assert_eq!(turn.payload["cwd"], path);
        hub.handle_incoming_frame(
            "gpu",
            Frame {
                stream: turn.stream,
                kind: "result".into(),
                payload: json!({"text":"done","finish_reason":"stop"}),
            },
        )
        .await
        .unwrap();
        while let Some(frame) = rx.recv().await {
            if frame.kind == worktree_kinds::FINISH {
                hub.handle_incoming_frame(
                    "gpu",
                    Frame {
                        stream: frame.stream,
                        kind: worktree_kinds::FINISH_RESULT.into(),
                        payload: json!({"changed":false,"removed":true}),
                    },
                )
                .await
                .unwrap();
                return;
            }
        }
        panic!("no finish request");
    };
    let caller = parent.caller();
    let (result, ()) = tokio::time::timeout(WAIT, async {
        tokio::join!(h.ask(&caller, worktree("writer", "remote")), child)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap()["worktree"]["removed"], true);
}
