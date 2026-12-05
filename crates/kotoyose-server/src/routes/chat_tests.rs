use super::*;
use crate::routes::{
    chat_context::fallback_conversation,
    chat_guard::guarded_stream,
    chat_start::{child_skills, expand_host_auth_paths},
};
use futures_util::StreamExt;
use kotoyose_domain::TurnEvent;
use kotoyose_domain::{Driver, SkillsMode};
use kotoyose_protocol::{ChatMessage, MessageContent};
use kotoyose_runtime::skills::SkillTree;
use serde_json::json;
fn message(role: &str, text: &str) -> ChatMessage {
    ChatMessage {
        role: role.into(),
        content: MessageContent::Text(text.into()),
    }
}
#[test]
fn history_keys_are_stable_and_scoped() {
    let mut messages = vec![
        message("user", "first"),
        message("assistant", "answer"),
        message("user", "next"),
    ];
    let key = fallback_conversation("client", "alias", &messages);
    messages.push(message("assistant", "another"));
    assert_eq!(key, fallback_conversation("client", "alias", &messages));
    assert_ne!(key, fallback_conversation("other", "alias", &messages));
    assert_ne!(key, fallback_conversation("client", "other", &messages));
    messages[0] = message("user", "different");
    assert_ne!(key, fallback_conversation("client", "alias", &messages));
    assert_ne!(
        fallback_conversation("client", "alias", &messages[..1]),
        fallback_conversation("client", "alias", &messages[..1])
    );
}
#[tokio::test]
async fn guards_split_output_and_error_before_persistence() {
    let events = vec![
        TurnEvent::TextDelta {
            text: "a private-".into(),
            block: None,
        },
        TurnEvent::TextDelta {
            text: "value sk-ant-token".into(),
            block: None,
        },
        TurnEvent::Error {
            code: "failure".into(),
            message: "private-value".into(),
            retryable: false,
        },
    ];
    let result: Vec<_> = guarded_stream(
        Box::pin(futures_util::stream::iter(events)),
        vec!["private-value".into()],
    )
    .collect()
    .await;
    let encoded = serde_json::to_string(&result).unwrap();
    assert!(!encoded.contains("private-value"));
    assert!(!encoded.contains("sk-ant-token"));
    assert!(encoded.contains("[REDACTED]"));
}
#[test]
fn child_skill_payload_respects_feature_mode_and_transfer_limit() {
    let tree = |content: &str| SkillTree {
        name: "demo".into(),
        description: Some("desc".into()),
        files: [("SKILL.md".to_owned(), content.into())].into(),
    };
    let trees = [tree("body")];
    let (skills, folders, extra) = child_skills(&trees, false, SkillsMode::Index);
    assert_eq!(skills, Some(json!([{"name":"demo","text":"body"}])));
    assert!(folders.is_none() && extra.is_empty());
    let (skills, folders, extra) = child_skills(
        &trees,
        true,
        effective_skills_mode(Driver::Openai, SkillsMode::Index),
    );
    assert!(skills.is_none());
    assert_eq!(
        folders,
        Some(vec![
            json!({"name":"demo","description":"desc","files":{"SKILL.md":"body"}})
        ])
    );
    assert_eq!(extra["skills_mode"], "inline");
    assert_eq!(
        effective_skills_mode(Driver::Claude, SkillsMode::Index),
        SkillsMode::Index
    );
    // 転送上限を超えるツリーは本文だけの従来形式に戻す。
    let big = "x".repeat(400 * 1024);
    let mut large = tree("body");
    for index in 0..3 {
        large
            .files
            .insert(format!("f{index}.md"), big.clone().into());
    }
    let (skills, folders, _) = child_skills(&[large], true, SkillsMode::Index);
    assert_eq!(skills, Some(json!([{"name":"demo","text":"body"}])));
    assert!(folders.is_none());
    // skill が無ければ従来どおり空の配列。
    let (skills, folders, _) = child_skills(&[], true, SkillsMode::Index);
    assert_eq!(skills, Some(json!([])));
    assert!(folders.is_none());
}
#[cfg(target_os = "linux")]
#[tokio::test]
async fn host_auth_tilde_reaches_cli_environment_and_isolation_bind() {
    use kotoyose_domain::AuthConfig;
    use kotoyose_runtime::{AgentDriver, ClaudeDriver, isolation};
    use std::os::unix::fs::PermissionsExt;

    const FIXTURE: &str = "KOTOYOSE_TEST_TILDE_AUTH";
    if std::env::var_os(FIXTURE).is_none() {
        let home = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "routes::chat_prepare::tests::host_auth_tilde_reaches_cli_environment_and_isolation_bind",
            ])
            .env("HOME", home.path())
            .env(FIXTURE, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let home = std::env::var("HOME").unwrap();
    let dir = format!("{home}/x");
    std::fs::create_dir(&dir).unwrap();
    let mut auth = AuthConfig::Subscription {
        config_dir: Some("~/x".into()),
        home: Some("~".into()),
    };
    expand_host_auth_paths(&mut auth);
    let AuthConfig::Subscription {
        config_dir,
        home: auth_home,
    } = &auth
    else {
        unreachable!();
    };
    assert_eq!(config_dir.as_deref(), Some(dir.as_str()));
    assert_eq!(auth_home.as_deref(), Some(home.as_str()));

    let bin_dir = format!("{home}/.local/bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let binary = format!("{bin_dir}/claude-test");
    std::fs::write(
        &binary,
        r#"#!/bin/sh
printf '%s' "$CLAUDE_CONFIG_DIR" > "$CLAUDE_CONFIG_DIR/observed"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let req = TurnRequest {
        conversation_key: "test".into(),
        alias_name: "test".into(),
        model: "test".into(),
        messages: vec![message("user", "hello")],
        cwd: None,
        reasoning_effort: None,
        approval: kotoyose_domain::approval::TurnApproval::Legacy {
            surface: Surface::Read,
            approval: Default::default(),
        },
        timeout_seconds: 5,
        fork_from: None,
        turn_reference: Default::default(),
        resume_session_id: None,
        system_prompt: None,
        mcps: Default::default(),
        resolved_secret: None,
        approvals: None,
        isolated: false,
        read_only_mounts: Vec::new(),
    };
    let driver = ClaudeDriver {
        binary,
        auth: auth.clone(),
    };
    let verify_env = |req, observed: String| {
        let driver = &driver;
        let dir = &dir;
        async move {
            let mut stream = driver.run_turn(req).await.unwrap();
            while stream.next().await.is_some() {}
            assert_eq!(std::fs::read_to_string(&observed).unwrap(), *dir);
            std::fs::remove_file(observed).unwrap();
        }
    };
    let observed = format!("{dir}/observed");
    verify_env(req.clone(), observed.clone()).await;

    // 名前空間を作れない環境でも bwrap に渡す引数は検証できる。
    if std::path::Path::new("/usr/bin/bwrap").is_file() || isolation::bwrap_available() {
        let mut cmd = isolation::isolated_command(
            "/bin/true",
            &[],
            None,
            Surface::Read,
            config_dir.as_deref(),
        )
        .unwrap();
        let source = std::fs::canonicalize(&dir).unwrap();
        let args: Vec<_> = cmd.as_std().get_args().collect();
        assert!(args.windows(3).any(|args| args
            == [
                std::ffi::OsStr::new("--bind"),
                source.as_os_str(),
                std::ffi::OsStr::new(&dir),
            ]));
        if cmd.output().await.unwrap().status.success() {
            verify_env(
                TurnRequest {
                    isolated: true,
                    ..req
                },
                observed,
            )
            .await;
        }
    }
}

#[test]
fn tilde_expansion_leaves_child_paths_untouched() {
    let mut config = kotoyose_domain::ConfigV2::default();
    for (name, place) in [
        ("host", Placement::Local),
        ("remote", Placement::Child("win".into())),
    ] {
        config.aliases.insert(
            name.into(),
            kotoyose_domain::Alias {
                place,
                cwd: Some("~/ws".into()),
                cwd_allowed_roots: vec!["~".into(), "~other/ws".into()],
                ..Default::default()
            },
        );
    }
    expand_host_alias_paths(&mut config);
    let home = std::env::var("HOME").unwrap();
    let host = &config.aliases["host"];
    assert_eq!(host.cwd, Some(format!("{}/ws", home.trim_end_matches('/'))));
    assert_eq!(host.cwd_allowed_roots[1], "~other/ws");
    assert_ne!(host.cwd_allowed_roots[0], "~");
    let remote = &config.aliases["remote"];
    assert_eq!(remote.cwd.as_deref(), Some("~/ws"));
    assert_eq!(remote.cwd_allowed_roots[0], "~");
}

#[test]
fn child_skill_folders_leave_out_binary_files_for_older_children() {
    let mut tree = SkillTree {
        name: "demo".into(),
        description: None,
        files: [("SKILL.md".to_owned(), "body".into())].into(),
    };
    tree.files.insert(
        "logo.png".into(),
        kotoyose_domain::SkillContent::Binary(vec![0x89, 0xff]),
    );
    let (_, folders, _) = child_skills(&[tree], true, SkillsMode::Index);
    assert_eq!(
        folders.unwrap(),
        [json!({"name": "demo", "files": {"SKILL.md": "body"}})]
    );
}

#[test]
fn the_binary_file_warning_is_reported_once_per_skill_and_content() {
    use crate::routes::chat_start::first_report;
    assert!(first_report("warn-once-demo", "digest-a"));
    assert!(!first_report("warn-once-demo", "digest-a"));
    // 内容が変わった、または別の skill なら、もう一度だけ報告する。
    assert!(first_report("warn-once-demo", "digest-b"));
    assert!(first_report("warn-once-other", "digest-a"));
    assert!(!first_report("warn-once-other", "digest-a"));
}

/// 接続中の偽の Child。`skill_have` に `answer` を返し、`skill_put` には `put_ok` に応じて答える。
async fn fake_child(
    hub: &std::sync::Arc<crate::child_hub::ChildHub>,
    features: &[&str],
    put_ok: bool,
) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    use kotoyose_protocol::Frame;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Frame>(16);
    hub.register_child_with_info(
        "desk",
        tx,
        Some(crate::child_hub::ChildHelloInfo {
            features: features.iter().map(|f| (*f).into()).collect(),
            ..Default::default()
        }),
    );
    let puts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = puts.clone();
    let hub = hub.clone();
    tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            let (kind, payload) = match frame.kind.as_str() {
                "skill_have" => (
                    "skill_have_result",
                    json!({"missing": frame.payload["digests"]}),
                ),
                _ => {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let digest = frame.payload["digest"].clone();
                    if put_ok {
                        (
                            "skill_put_result",
                            json!({"digest":digest,"ok":true,"seq":frame.payload["seq"],"complete":frame.payload["last"]}),
                        )
                    } else {
                        ("skill_put_error", json!({"message":"cache is full"}))
                    }
                }
            };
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
    puts
}

fn demo_tree(text: &str) -> SkillTree {
    SkillTree {
        name: "demo".into(),
        description: None,
        files: [("SKILL.md".to_owned(), text.into())].into(),
    }
}

#[tokio::test]
async fn skill_cache_children_get_refs_and_everything_else_gets_the_old_payload() {
    use crate::routes::chat_start::child_skill_payload;
    use kotoyose_protocol::{SKILL_CACHE_FEATURE, SKILL_FOLDERS_FEATURE};
    let hub = std::sync::Arc::new(crate::child_hub::ChildHub::default());
    let tree = demo_tree("body");
    // skill_cache を広告した Child: skill_refs と skills_mode だけで、ツリーも本文も載せない。
    fake_child(&hub, &[SKILL_CACHE_FEATURE, SKILL_FOLDERS_FEATURE], true).await;
    let (skills, folders, extra) = child_skill_payload(
        &hub,
        "desk",
        Driver::Claude,
        std::slice::from_ref(&tree),
        SkillsMode::Index,
    )
    .await;
    assert!(skills.is_none() && folders.is_none());
    assert_eq!(extra["skills_mode"], "index");
    assert_eq!(
        extra["skill_refs"],
        json!([{"name":"demo","digest":tree.content_hash()}])
    );
    // ファイルを読まない openai driver は従来の経路 (ここでは skill_folders)。
    let (_, folders, extra) = child_skill_payload(
        &hub,
        "desk",
        Driver::Openai,
        std::slice::from_ref(&tree),
        SkillsMode::Inline,
    )
    .await;
    assert!(folders.is_some() && !extra.contains_key("skill_refs"));
    // skill が無ければ何も送らない。
    let (skills, _, extra) =
        child_skill_payload(&hub, "desk", Driver::Claude, &[], SkillsMode::Index).await;
    assert_eq!(skills, Some(json!([])));
    assert!(extra.is_empty());

    // 旧 Child (skill_cache 無し): skill_folders と、広告が無ければ SKILL.md 本文。
    let hub = std::sync::Arc::new(crate::child_hub::ChildHub::default());
    let puts = fake_child(&hub, &[SKILL_FOLDERS_FEATURE], true).await;
    let (skills, folders, extra) = child_skill_payload(
        &hub,
        "desk",
        Driver::Claude,
        std::slice::from_ref(&tree),
        SkillsMode::Index,
    )
    .await;
    assert!(skills.is_none() && folders.is_some());
    assert!(!extra.contains_key("skill_refs"));
    fake_child(&hub, &[], true).await;
    let (skills, folders, _) = child_skill_payload(
        &hub,
        "desk",
        Driver::Claude,
        std::slice::from_ref(&tree),
        SkillsMode::Index,
    )
    .await;
    assert_eq!(skills, Some(json!([{"name":"demo","text":"body"}])));
    assert!(folders.is_none());
    assert_eq!(puts.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_failed_cache_transfer_falls_back_to_the_old_payload_for_that_turn() {
    use crate::routes::chat_start::child_skill_payload;
    use kotoyose_protocol::{SKILL_CACHE_FEATURE, SKILL_FOLDERS_FEATURE};
    let hub = std::sync::Arc::new(crate::child_hub::ChildHub::default());
    let puts = fake_child(&hub, &[SKILL_CACHE_FEATURE, SKILL_FOLDERS_FEATURE], false).await;
    let tree = demo_tree("body");
    let (skills, folders, extra) =
        child_skill_payload(&hub, "desk", Driver::Claude, &[tree], SkillsMode::Index).await;
    assert_eq!(puts.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(skills.is_none() && !extra.contains_key("skill_refs"));
    assert_eq!(folders.unwrap()[0]["name"], "demo");
    assert_eq!(extra["skills_mode"], "index");

    // 大きすぎて skill_folders にも載らないときは、従来どおり SKILL.md の本文だけになる。
    let mut large = demo_tree("body");
    for index in 0..3 {
        large
            .files
            .insert(format!("f{index}.md"), "x".repeat(400 * 1024).into());
    }
    let (skills, folders, _) =
        child_skill_payload(&hub, "desk", Driver::Claude, &[large], SkillsMode::Index).await;
    assert_eq!(skills, Some(json!([{"name":"demo","text":"body"}])));
    assert!(folders.is_none());
}
