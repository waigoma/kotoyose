use kotoyose_domain::SkillContent;
use kotoyose_protocol::{Frame, SKILL_CACHE_FEATURE, SkillPutRequest};
use kotoyose_runtime::skills::SkillTree;
use kotoyose_server::{ChildHub, child_hub::ChildHelloInfo};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

#[derive(Clone, Copy)]
enum Behavior {
    Normal,
    /// 2 つ目のチャンクで拒否する (ダイジェスト不一致や上限超過を想定)。
    RejectSecondChunk,
    /// 別のチャンクを受け取ったと答える。
    WrongSeq,
    /// 最後のチャンクを保存するが、応答を返さない (検証と展開が長引く Child)。
    SilentAfterStoring,
    /// 最後のチャンクを保存せず、応答も返さない。
    SilentWithoutStoring,
}

#[derive(Default)]
struct Child {
    cached: HashSet<String>,
    partial: HashMap<String, Vec<u8>>,
    puts: usize,
    haves: usize,
    stored: Vec<SkillTree>,
}

fn connect(hub: &Arc<ChildHub>, features: &[&str], behavior: Behavior) -> Arc<Mutex<Child>> {
    let (tx, mut rx) = mpsc::channel::<Frame>(16);
    hub.register_child_with_info(
        "desk",
        tx,
        Some(ChildHelloInfo {
            features: features.iter().map(|f| (*f).into()).collect(),
            ..ChildHelloInfo::default()
        }),
    );
    let child = Arc::new(Mutex::new(Child::default()));
    let state = child.clone();
    let hub = hub.clone();
    tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            let (kind, payload) = {
                let mut child = state.lock().unwrap();
                match frame.kind.as_str() {
                    "skill_have" => {
                        child.haves += 1;
                        let missing: Vec<_> = frame.payload["digests"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|d| d.as_str().unwrap().to_owned())
                            .filter(|d| !child.cached.contains(d))
                            .collect();
                        ("skill_have_result", json!({"missing": missing}))
                    }
                    "skill_put" => {
                        child.puts += 1;
                        let request: SkillPutRequest =
                            serde_json::from_value(frame.payload).unwrap();
                        let bytes = request.decode().unwrap();
                        let digest = request.digest.clone();
                        let buffer = child.partial.entry(digest.clone()).or_default();
                        if request.seq == 0 {
                            buffer.clear();
                        }
                        buffer.extend(bytes);
                        let mut result = json!({"digest": digest, "ok": true, "seq": request.seq, "complete": request.last});
                        if matches!(behavior, Behavior::RejectSecondChunk) && request.seq == 1 {
                            result = json!({"digest": digest, "ok": false, "seq": 1, "error": "skill is too large"});
                        } else if matches!(behavior, Behavior::WrongSeq) {
                            result["seq"] = json!(request.seq + 1);
                        } else if request.last
                            && !matches!(behavior, Behavior::SilentWithoutStoring)
                        {
                            let buffer = child.partial.remove(&digest).unwrap();
                            let tree: SkillTree = serde_json::from_slice(&buffer).unwrap();
                            assert_eq!(tree.content_hash(), digest);
                            child.cached.insert(digest.clone());
                            child.stored.push(tree);
                        }
                        if request.last && matches!(behavior, Behavior::SilentWithoutStoring) {
                            child.partial.remove(&digest);
                            ("", result)
                        } else if request.last && matches!(behavior, Behavior::SilentAfterStoring) {
                            ("", result)
                        } else {
                            ("skill_put_result", result)
                        }
                    }
                    "skill_put_cancel" => ("", json!({})),
                    other => panic!("unexpected frame {other}"),
                }
            };
            if kind.is_empty() {
                continue;
            }
            hub.handle_incoming_frame(
                "desk",
                Frame {
                    stream: frame.stream,
                    kind: kind.into(),
                    payload,
                },
            )
            .await
            .unwrap();
        }
    });
    child
}

fn skill(name: &str, extra: &[(&str, SkillContent)]) -> SkillTree {
    let mut files: std::collections::BTreeMap<String, SkillContent> = [(
        "SKILL.md".to_owned(),
        SkillContent::from("---\ndescription: d\n---\nbody"),
    )]
    .into();
    for (path, content) in extra {
        files.insert((*path).to_owned(), content.clone());
    }
    SkillTree {
        name: name.into(),
        description: Some("Configured".into()),
        files,
    }
}

fn big_skill() -> SkillTree {
    // 約 2.3 MiB: 従来の skill_folders (1 MiB) には載らず、複数チャンクになる。
    let blob: Vec<u8> = (0..2_400_000u32).map(|i| (i % 251) as u8).collect();
    skill(
        "yomi",
        &[
            ("assets/logo.png", SkillContent::Binary(blob)),
            ("scripts/run.py", SkillContent::from("x".repeat(900_000))),
        ],
    )
}

#[tokio::test]
async fn missing_skills_are_streamed_in_chunks_and_referenced_by_digest() {
    let hub = Arc::new(ChildHub::default());
    let child = connect(&hub, &[SKILL_CACHE_FEATURE], Behavior::Normal);
    let big = big_skill();
    let small = skill("small", &[]);
    let refs = hub
        .cache_skills("desk", &[big.clone(), small.clone()])
        .await
        .unwrap();
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0].name, "yomi");
    assert_eq!(refs[0].digest, big.content_hash());
    assert_eq!(refs[0].description.as_deref(), Some("Configured"));
    let child = child.lock().unwrap();
    assert_eq!(
        child.haves, 3,
        "one up-front have plus one re-check per transfer"
    );
    // big は複数チャンク、small は 1 チャンク。
    assert!(child.puts >= 5, "puts = {}", child.puts);
    assert_eq!(child.stored.len(), 2);
    assert_eq!(child.stored[0].files, big.files);
    assert!(child.partial.is_empty());
}

#[tokio::test]
async fn a_cache_hit_sends_nothing_but_the_have_question() {
    let hub = Arc::new(ChildHub::default());
    let child = connect(&hub, &[SKILL_CACHE_FEATURE], Behavior::Normal);
    let tree = skill("demo", &[]);
    hub.cache_skills("desk", std::slice::from_ref(&tree))
        .await
        .unwrap();
    let puts = child.lock().unwrap().puts;
    let refs = hub
        .cache_skills("desk", std::slice::from_ref(&tree))
        .await
        .unwrap();
    assert_eq!(refs[0].digest, tree.content_hash());
    assert_eq!(child.lock().unwrap().puts, puts);
}

#[tokio::test]
async fn identical_content_under_two_names_is_transferred_once() {
    let hub = Arc::new(ChildHub::default());
    let child = connect(&hub, &[SKILL_CACHE_FEATURE], Behavior::Normal);
    let a = skill("a", &[]);
    let b = skill("b", &[]);
    assert_eq!(a.content_hash(), b.content_hash());
    let refs = hub.cache_skills("desk", &[a, b]).await.unwrap();
    assert_eq!(
        refs.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert_eq!(child.lock().unwrap().stored.len(), 1);
}

#[tokio::test]
async fn concurrent_turns_do_not_send_the_same_skill_twice() {
    let hub = Arc::new(ChildHub::default());
    let child = connect(&hub, &[SKILL_CACHE_FEATURE], Behavior::Normal);
    let tree = big_skill();
    let (a, b) = tokio::join!(
        hub.cache_skills("desk", std::slice::from_ref(&tree)),
        hub.cache_skills("desk", std::slice::from_ref(&tree)),
    );
    a.unwrap();
    b.unwrap();
    assert_eq!(child.lock().unwrap().stored.len(), 1);
    assert!(hub.skill_transfer_count() == 0, "locks are released");
}

#[tokio::test]
async fn a_child_rejection_or_a_confused_acknowledgement_fails_the_transfer() {
    let hub = Arc::new(ChildHub::default());
    let child = connect(&hub, &[SKILL_CACHE_FEATURE], Behavior::RejectSecondChunk);
    let error = hub.cache_skills("desk", &[big_skill()]).await.unwrap_err();
    assert!(error.0.contains("skill is too large"), "{error}");
    assert!(child.lock().unwrap().stored.is_empty());

    let hub = Arc::new(ChildHub::default());
    connect(&hub, &[SKILL_CACHE_FEATURE], Behavior::WrongSeq);
    let error = hub
        .cache_skills("desk", &[skill("demo", &[])])
        .await
        .unwrap_err();
    assert!(error.0.contains("different chunk"), "{error}");
}

#[tokio::test]
async fn children_without_the_feature_or_offline_are_refused() {
    let hub = Arc::new(ChildHub::default());
    connect(&hub, &["skill-folders/1"], Behavior::Normal);
    assert!(!hub.supports_skill_cache("desk"));
    assert!(
        hub.cache_skills("desk", &[skill("demo", &[])])
            .await
            .is_err()
    );
    assert!(!hub.supports_skill_cache("nobody"));
}

#[tokio::test(start_paused = true)]
async fn a_slow_final_step_is_confirmed_with_skill_have_instead_of_resending() {
    let hub = Arc::new(ChildHub::default());
    let child = connect(&hub, &[SKILL_CACHE_FEATURE], Behavior::SilentAfterStoring);
    let tree = big_skill();
    let refs = hub
        .cache_skills("desk", std::slice::from_ref(&tree))
        .await
        .unwrap();
    assert_eq!(refs[0].digest, tree.content_hash());
    assert_eq!(child.lock().unwrap().stored.len(), 1);
    // 保存されていたので、次の turn は have だけで済む。
    let puts = child.lock().unwrap().puts;
    hub.cache_skills("desk", std::slice::from_ref(&tree))
        .await
        .unwrap();
    assert_eq!(child.lock().unwrap().puts, puts);
}

#[tokio::test(start_paused = true)]
async fn a_final_step_that_never_finishes_still_fails_the_transfer() {
    let hub = Arc::new(ChildHub::default());
    let child = connect(&hub, &[SKILL_CACHE_FEATURE], Behavior::SilentWithoutStoring);
    let error = hub.cache_skills("desk", &[big_skill()]).await.unwrap_err();
    assert!(error.0.contains("skill_put failed"), "{error}");
    assert!(child.lock().unwrap().stored.is_empty());
}

#[tokio::test(start_paused = true)]
async fn dropping_a_transfer_midway_releases_its_lock_entry() {
    let hub = Arc::new(ChildHub::default());
    connect(&hub, &[SKILL_CACHE_FEATURE], Behavior::SilentWithoutStoring);
    let tree = big_skill();
    tokio::select! {
        _ = hub.cache_skills("desk", std::slice::from_ref(&tree)) => panic!("must still be waiting"),
        _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
    }
    assert_eq!(hub.skill_transfer_count(), 0);
}
