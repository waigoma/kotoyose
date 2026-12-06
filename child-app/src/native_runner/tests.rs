use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn setup() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("host.json"),json!({"fingerprint":"ab".repeat(32),"address":"127.0.0.1:1","name":"host","host_cert_pem":""}).to_string()).unwrap();
    write_policy(home.path(), json!({}));
    home
}

fn write_policy(home: &Path, extra: Value) {
    let mut policy = json!({"workspace_roots":[home],"adapters":["claude","codex","fake-cli"],"mcp":{},"session_import_sources":["claude"]});
    policy
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    std::fs::write(home.join("policy.json"), policy.to_string()).unwrap();
}

fn turn(home: &Path) -> Value {
    json!({"route":{"driver":"claude","model":"m"},"cwd":home,"prompt":{"text":"hello"},"conversation_key":"c"})
}

#[test]
fn policy_refuses_provider_cwd_and_symlink_escape() {
    let home = setup();
    let outside = tempfile::tempdir().unwrap();
    let policy = policy(home.path()).unwrap();
    let mut payload = turn(home.path());
    payload["route"]["driver"] = json!("unknown");
    assert!(resolve_turn(home.path(), "host", &policy, &payload).is_err());
    payload["route"]["driver"] = json!("claude");
    payload["cwd"] = json!(outside.path());
    assert!(resolve_turn(home.path(), "host", &policy, &payload).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), home.path().join("escape")).unwrap();
        payload["cwd"] = json!(home.path().join("escape"));
        assert!(resolve_turn(home.path(), "host", &policy, &payload).is_err());
    }
    payload = turn(home.path());
    let mut denied = policy;
    denied.adapters.clear();
    assert!(resolve_turn(home.path(), "host", &denied, &payload).is_err());
}

fn cursor_status() -> StatusOperation {
    StatusOperation {
        argv: vec!["status".into(), "--format".into(), "json".into()],
        timeout_seconds: 2,
        signed_out_pattern: None,
        success_json_field: Some("isAuthenticated".into()),
        success_json_value: Some(json!(true)),
    }
}

#[test]
fn status_requires_exact_json_boolean_and_handles_signed_out() {
    let spec = cursor_status();
    for (value, expected) in [
        ("false", "logged_out"),
        ("true", "logged_in"),
        ("\"true\"", "logged_out"),
        ("null", "logged_out"),
    ] {
        assert_eq!(
            classify_status(
                true,
                format!("{{\"isAuthenticated\":{value}}}").as_bytes(),
                b"",
                &spec,
                StatusMode::Runner,
            )
            .unwrap(),
            expected
        );
    }
    assert_eq!(
        classify_status(
            false,
            b"{\"isAuthenticated\":true}",
            b"",
            &spec,
            StatusMode::Runner
        )
        .unwrap(),
        "logged_out"
    );
    assert!(classify_status(true, b"not json", b"", &spec, StatusMode::Runner).is_err());
    let spec = StatusOperation {
        success_json_field: None,
        success_json_value: None,
        signed_out_pattern: Some("(?i)\\bnot authenticated\\b".into()),
        ..spec
    };
    assert_eq!(
        classify_status(true, b"", b"Not authenticated", &spec, StatusMode::Runner).unwrap(),
        "logged_out"
    );
}

async fn next(events: &mut mpsc::Receiver<Event>) -> Frame {
    match tokio::time::timeout(Duration::from_secs(10), events.recv())
        .await
        .expect("frame timeout")
        .expect("runner closed")
    {
        Event::Read(Ok(Some(frame))) => frame,
        _ => panic!("unexpected runner event"),
    }
}

async fn start(home: &Path) -> (Outbox, mpsc::Receiver<Event>, tokio::task::JoinHandle<()>) {
    let pipe = Outbox::default();
    let (sender, mut events) = mpsc::channel(64);
    let task = tokio::task::spawn_local(serve(
        home.to_owned(),
        pipe.clone(),
        sender,
        "ab".repeat(32),
        None,
    ));
    assert_eq!(next(&mut events).await.envelope.kind, "runner_ready");
    pipe.enable_data(true);
    (pipe, events, task)
}

async fn stop(pipe: Outbox, mut events: mpsc::Receiver<Event>, task: tokio::task::JoinHandle<()>) {
    assert!(pipe.priority(Frame::new(0, "runner_shutdown", json!({}))));
    assert_eq!(next(&mut events).await.envelope.kind, "runner_stopped");
    task.await.unwrap();
}

async fn http_server(hang: bool) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = vec![];
        let mut buffer = [0; 4096];
        let end = loop {
            let n = socket.read(&mut buffer).await.unwrap();
            assert!(n > 0);
            request.extend_from_slice(&buffer[..n]);
            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                break end + 4;
            }
        };
        let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
        assert!(headers.starts_with("post /v1/chat/completions "));
        assert!(!headers.contains("authorization:"));
        let len: usize = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        while request.len() < end + len {
            let n = socket.read(&mut buffer).await.unwrap();
            assert!(n > 0);
            request.extend_from_slice(&buffer[..n]);
        }
        let body: Value = serde_json::from_slice(&request[end..end + len]).unwrap();
        assert_eq!(body["model"], "m");
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n").await.unwrap();
        if hang {
            let n = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut buffer))
                .await
                .expect("request cancelled")
                .unwrap();
            assert_eq!(n, 0);
        } else {
            socket.write_all(b"data: [DONE]\n\n").await.unwrap();
        }
    });
    (url, task)
}

#[tokio::test]
async fn openai_streams_frames_and_cancellation_closes_http() {
    tokio::task::LocalSet::new()
        .run_until(async {
            for hang in [false, true] {
                let home = setup();
                let (url, server) = http_server(hang).await;
                write_policy(
                    home.path(),
                    json!({"local_llm":{"local":{"url":url,"models":["m"]}}}),
                );
                let (pipe, mut events, task) = start(home.path()).await;
                let mut payload = turn(home.path());
                payload["route"]["driver"] = json!("openai.chat");
                payload["connection"] =
                    json!({"kind":"local_llm","local_llm":"local","provider":"openai_compat"});
                assert!(pipe.push(Frame::new(1, "turn_start", payload)));
                let delta = next(&mut events).await;
                assert_eq!(delta.envelope.kind, "delta");
                assert_eq!(delta.payload().unwrap()["text"], "hello");
                if hang {
                    assert!(pipe.priority(Frame::new(1, "turn_cancel", json!({}))));
                } else {
                    let result = next(&mut events).await;
                    assert_eq!(result.envelope.kind, "done");
                    assert_eq!(result.payload().unwrap()["text"], "hello");
                }
                assert_eq!(next(&mut events).await.envelope.kind, "runner_stream_done");
                server.await.unwrap();
                stop(pipe, events, task).await;
            }
        })
        .await;
}

#[tokio::test]
async fn rust_session_collection_redacts_every_string_and_rejects_source() {
    let home = setup();
    let user = tempfile::tempdir().unwrap();
    let root = user.path().join(".claude/projects/project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("session.jsonl"),concat!(
        "{\"type\":\"user\",\"sessionId\":\"sk-sessionsecret\",\"message\":{\"content\":\"hello sk-promptsecret\"}}\n",
        "{\"type\":\"assistant\",\"message\":{\"content\":\"Bearer responsesecret\",\"model\":\"sk-modelsecret\"}}\n"
    )).unwrap();
    let policy = policy(home.path()).unwrap();
    let (sender, mut events) = mpsc::channel(16);
    collect::run(
        &sender,
        3,
        &policy,
        &json!({"source_kind":"claude"}),
        user.path(),
    )
    .await
    .unwrap();
    let batch = next(&mut events).await;
    assert_eq!(batch.envelope.kind, "session_collect_batch");
    let raw = batch.payload().unwrap();
    assert_eq!(raw["turns"].as_array().unwrap().len(), 1);
    assert!(batch.body.contains("[REDACTED]"));
    for secret in [
        "sk-sessionsecret",
        "sk-promptsecret",
        "responsesecret",
        "sk-modelsecret",
    ] {
        assert!(!batch.body.contains(secret));
    }
    assert_eq!(
        next(&mut events).await.envelope.kind,
        "session_collect_done"
    );
    assert!(
        collect::run(
            &sender,
            4,
            &policy,
            &json!({"source_kind":"grok"}),
            user.path()
        )
        .await
        .is_err()
    );
    assert!(
        collect::run(&sender, 4, &policy, &json!({"max_files":-1}), user.path())
            .await
            .is_err()
    );
}

fn approved_cli(home: &Path, bytes: &[u8]) -> String {
    let capability = if cfg!(windows) {
        "unrestricted"
    } else {
        "read"
    };
    let mut document = json!({
        "schema":"kotoyose.provider-data/1",
        "identity":{"id":"fake-cli","profile_id":"fake-cli","display_name":"Fake CLI","publisher":"Test"},
        "driver":{"id":"cli.acp","contract_version":1},
        "platforms":{crate::declarations::platform_key():{
            "max_capability":capability,
            "install":{"version":"1.0.0","urls":["https://example.com/fake"],"sha256":hash(bytes),"format":"raw",
                "binary":if cfg!(windows) { "fake-cli.exe" } else { "fake-cli" }},
        }},
        "connection_kinds":["subscription"],
        "network":{"download_hosts":["example.com"],"login_hosts":[],"runtime_hosts":[]},
        "operations":{"login":{"argv":["login"],"timeout_seconds":30},"status":{"argv":["status","--format","json"],"timeout_seconds":15}},
        "acp":{"argv":["acp","--model","{model}"],"placeholders":["model"]},
    });
    if cfg!(windows) {
        document["acp"]["unrestricted_argv"] = document["acp"]["argv"].clone();
    }
    let document = document.to_string();
    let sha = hash(document.as_bytes());
    declarations::store(
        home,
        &json!({"offers":[{"id":"fake-cli","sha256":sha,"document":document}]}),
    )
    .unwrap();
    declarations::approve(home, "fake-cli", &sha, capability, cfg!(windows)).unwrap();
    install_artifact(home, &"ab".repeat(32), "fake-cli", &sha, bytes).unwrap();
    sha
}

#[cfg(unix)]
#[tokio::test]
async fn managed_acp_streams_and_sends_cancel_without_python() {
    tokio::task::LocalSet::new().run_until(async {
        for hang in [false,true] {
            let home=setup();
            let marker=home.path().join("cancelled");
            let ending=if hang {format!("IFS= read -r cancel\nprintf '%s' \"$cancel\" > '{}.tmp'\nmv '{}.tmp' '{}'\n",marker.display(),marker.display(),marker.display())} else {"printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":4,\"result\":{\"stopReason\":\"end_turn\"}}'\n".into()};
            let script=format!(r#"#!/bin/sh
IFS= read -r init
printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}'
IFS= read -r new
printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s","models":{{"availableModels":[{{"modelId":"m"}}]}}}}}}'
IFS= read -r model
printf '%s\n' '{{"jsonrpc":"2.0","id":3,"result":{{}}}}'
IFS= read -r prompt
printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"native"}}}}}}}}'
{ending}"#);
            let sha=approved_cli(home.path(),script.as_bytes());
            let (pipe,mut events,task)=start(home.path()).await;
            let mut payload=turn(home.path()); payload["route"]=json!({"driver":"cli.acp","profile":"fake-cli","model":"m"}); payload["declaration_sha256"]=json!(sha);
            assert!(pipe.push(Frame::new(2,"turn",payload)));
            let delta=next(&mut events).await; assert_eq!(delta.envelope.kind,"delta","{}",delta.body); assert_eq!(delta.payload().unwrap()["text"],"native");
            if hang {pipe.priority(Frame::new(2,"cancel",json!({})));} else {assert_eq!(next(&mut events).await.envelope.kind,"result");}
            assert_eq!(next(&mut events).await.envelope.kind,"runner_stream_done");
            if hang {
                tokio::time::timeout(Duration::from_secs(3),async {while !marker.exists() {tokio::time::sleep(Duration::from_millis(10)).await;}}).await.unwrap();
                assert!(std::fs::read_to_string(&marker).unwrap().contains("session/cancel"));
            }
            stop(pipe,events,task).await;
        }
    }).await;
}

#[cfg(unix)]
#[tokio::test]
async fn declared_cursor_status_runs_pinned_command_and_rejects_tampering() {
    let home = setup();
    let marker = home.path().join("logged-in");
    let script = format!(
        "#!/bin/sh\ntest \"$*\" = 'status --format json' || exit 2\nif test -e '{}'; then printf '%s' '{{\"isAuthenticated\":true}}'; else printf '%s' '{{\"isAuthenticated\":false}}'; fi\n",
        marker.display()
    );
    let sha = approved_cli(home.path(), script.as_bytes());
    let policy = policy(home.path()).unwrap();
    let payload = json!({"provider":"fake-cli","command":["status","--format","json"],"declaration_sha256":sha});
    let (command, spec) = resolve_status(home.path(), &"ab".repeat(32), &policy, &payload).unwrap();
    assert_eq!(status(&command, &spec).await.unwrap(), "logged_out");
    std::fs::write(marker, "").unwrap();
    assert_eq!(status(&command, &spec).await.unwrap(), "logged_in");
    let mut invalid = payload.clone();
    invalid["command"] = json!(["arbitrary"]);
    assert!(resolve_status(home.path(), &"ab".repeat(32), &policy, &invalid).is_err());
    invalid = payload;
    invalid["declaration_sha256"] = json!("00".repeat(32));
    assert!(resolve_status(home.path(), &"ab".repeat(32), &policy, &invalid).is_err());
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&command[0], std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(&command[0], "corrupt").unwrap();
    invalid["declaration_sha256"] = json!(sha);
    assert!(resolve_status(home.path(), &"ab".repeat(32), &policy, &invalid).is_err());
}

#[tokio::test]
async fn native_hello_and_runner_work_without_a_python_bundle() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let home = setup();
            let hello = crate::link::hello_frame(
                home.path(),
                &"ab".repeat(32),
                crate::delegation_relay::Availability::Available,
            )
            .await
            .unwrap();
            let payload = hello.payload().unwrap();
            assert_eq!(payload["version"], env!("CARGO_PKG_VERSION"));
            assert_eq!(payload["platform"], crate::declarations::platform_key());
            assert_eq!(payload["build_id"], crate::update::build_id());
            for feature in [
                "codex-turns",
                "login-status",
                "cli-login/1",
                "provider-data/1",
                "provider-data-official/1",
                "workspace-policy/1",
                "session-collect/1",
                "local-llm/1",
                "skill-folders/1",
                "skill-cache/1",
                "home-folders/1",
                kotoyose_protocol::delegation_relay::FEATURE,
            ] {
                assert!(
                    payload["features"]
                        .as_array()
                        .unwrap()
                        .contains(&json!(feature))
                );
            }
            assert_eq!(payload["session_import_sources"], json!(["claude"]));
            let unavailable = crate::link::hello_frame(
                home.path(),
                &"ab".repeat(32),
                crate::delegation_relay::Availability::Unavailable,
            )
            .await
            .unwrap()
            .payload()
            .unwrap();
            assert!(
                !unavailable["features"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(kotoyose_protocol::delegation_relay::FEATURE))
            );
            std::fs::write(
                home.path().join("app.json"),
                r#"{"delegation_relay":false}"#,
            )
            .unwrap();
            let disabled = crate::link::hello_frame(
                home.path(),
                &"ab".repeat(32),
                crate::delegation_relay::Availability::Available,
            )
            .await
            .unwrap()
            .payload()
            .unwrap();
            assert!(
                !disabled["features"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(kotoyose_protocol::delegation_relay::FEATURE))
            );
            let pipe = Outbox::default();
            let mut runner =
                crate::runner::Runner::start(home.path(), None, &pipe, false, &"ab".repeat(32))
                    .unwrap();
            let ready = next(&mut runner.events).await;
            runner.ready(&ready, &pipe).unwrap();
            let mut payload = turn(home.path());
            payload["route"]["driver"] = json!("disallowed");
            pipe.push(Frame::new(4, "turn", payload));
            assert_eq!(next(&mut runner.events).await.envelope.kind, "error");
            assert_eq!(
                next(&mut runner.events).await.envelope.kind,
                "runner_stream_done"
            );
            runner
                .shutdown(&pipe, tokio::time::Instant::now(), "idle")
                .unwrap();
            let stopped = next(&mut runner.events).await;
            runner.stopped(&stopped).unwrap();
            runner.close("idle").await.unwrap();
        })
        .await;
}

#[test]
fn local_llm_needs_no_filesystem_root_but_limits_models_and_cwd() {
    let home = setup();
    write_policy(
        home.path(),
        json!({"workspace_roots":[],"local_llm":{"local":{"url":"http://127.0.0.1:11434/v1","models":["m"]}}}),
    );
    let policy = policy(home.path()).unwrap();
    let payload = json!({"route":{"driver":"openai.chat","model":"m"},"connection":{"local_llm":"local"},"prompt":{"text":"hello"}});
    let (_, request) = resolve_turn(home.path(), "host", &policy, &payload).unwrap();
    assert!(request.cwd.is_none());
    let mut invalid = payload.clone();
    invalid["route"]["model"] = json!("unapproved");
    assert!(resolve_turn(home.path(), "host", &policy, &invalid).is_err());
    invalid = payload;
    invalid["cwd"] = json!(home.path());
    assert!(resolve_turn(home.path(), "host", &policy, &invalid).is_err());
}

#[test]
fn legacy_and_native_prompts_resolve_with_legacy_driver_names() {
    let home = setup();
    let policy = policy(home.path()).unwrap();
    for driver in ["claude.agent-sdk", "codex.app-server"] {
        for prompt in [
            json!({"text":"hello"}),
            json!({"messages":[{"role":"user","content":"hello"}]}),
            json!({"parts":[{"type":"text","text":"hello"},{"type":"image","url":"https://example.com/image.png"}]}),
        ] {
            let payload = json!({"route":{"driver":driver,"model":"m"},"prompt":prompt,"prompts":["system one","system two"],"cwd":home.path()});
            let (_, request) = resolve_turn(home.path(), "host", &policy, &payload).unwrap();
            assert_eq!(request.messages.len(), 1);
            assert_eq!(
                request.system_prompt.as_deref(),
                Some("system one\n\nsystem two")
            );
        }
    }
}

#[test]
fn skill_folders_turn_uses_child_local_skill_paths() {
    let home = setup();
    let policy = policy(home.path()).unwrap();
    let payload = json!({
        "route":{"driver":"claude.agent-sdk","model":"m"},
        "prompt":{"text":"hello"},
        "cwd":home.path(),
        "skills_mode":"index",
        "skill_folders":[{"name":"demo","description":"Demo skill","files":{"SKILL.md":"body"}}]
    });
    let result = resolve_turn(home.path(), "host", &policy, &payload);
    let cache = instructions::skill_cache_dir(home.path());
    let system = result.as_ref().map(|(_, r)| r.system_prompt.clone());
    // read_dir の順序は FS 依存で、GC 用の `.gc` 等の管理エントリも並ぶ。内容ハッシュの
    // ディレクトリだけを選ぶ。
    let dir = std::fs::read_dir(&cache)
        .ok()
        .and_then(|entries| {
            entries
                .map(|e| e.unwrap())
                .find(|e| !e.file_name().to_string_lossy().starts_with('.'))
        })
        .map(|e| e.path().join("demo"));
    let _ = kotoyose_runtime::skills::remove_cache(&cache);
    let dir = dir.unwrap();
    assert!(dir.starts_with(home.path()));
    assert_eq!(
        system.unwrap().as_deref(),
        Some(
            format!(
                "{}\n- demo: Demo skill — {}",
                kotoyose_runtime::skills::INDEX_HEADER,
                dir.join("SKILL.md").display()
            )
            .as_str()
        )
    );
}

#[test]
fn turn_accepts_v1_route_model_and_effort_with_legacy_fallbacks() {
    let home = setup();
    let policy = policy(home.path()).unwrap();
    for (preset, expected_model, expected_effort) in [
        (json!({"effort":"high"}), "m", "high"),
        (
            json!({"model":"legacy","reasoning_effort":"low","effort":"high"}),
            "m",
            "high",
        ),
        (
            json!({"model":"legacy","reasoning_effort":"low"}),
            "legacy",
            "low",
        ),
    ] {
        let mut payload = turn(home.path());
        payload["preset"] = preset;
        if expected_model == "legacy" {
            payload["route"].as_object_mut().unwrap().remove("model");
        }
        let (_, request) = resolve_turn(home.path(), "host", &policy, &payload).unwrap();
        assert_eq!(request.model, expected_model);
        assert_eq!(request.reasoning_effort.as_deref(), Some(expected_effort));
    }
}

#[test]
fn windows_cli_candidates_cover_default_install_locations_in_order() {
    let found = windows::cli_candidates("codex", |key| Some(format!("root-{key}").into()));
    let expected = [
        ["root-USERPROFILE", ".local", "bin", "codex.exe"].as_slice(),
        &["root-APPDATA", "npm", "codex.cmd"],
        &["root-APPDATA", "npm", "codex.exe"],
        &["root-LOCALAPPDATA", "Programs", "codex", "codex.exe"],
        &[
            "root-LOCALAPPDATA",
            "Microsoft",
            "WinGet",
            "Links",
            "codex.exe",
        ],
        &["root-USERPROFILE", ".cargo", "bin", "codex.exe"],
        &[
            "root-LOCALAPPDATA",
            "Programs",
            "OpenAI",
            "Codex",
            "bin",
            "codex.exe",
        ],
        &[
            "root-USERPROFILE",
            ".codex",
            "packages",
            "standalone",
            "current",
            "bin",
            "codex.exe",
        ],
    ]
    .map(|parts| parts.iter().collect::<PathBuf>());
    assert_eq!(found, expected);
    // 未設定や空の環境変数から相対パスの候補を作らない。
    assert!(windows::cli_candidates("codex", |_| None).is_empty());
    assert!(windows::cli_candidates("codex", |_| Some("".into())).is_empty());
}

#[test]
fn windows_workspace_boundaries_and_account_environment() {
    assert!(windows::contains(r"D:\Work", r"d:\WORK\project"));
    assert!(windows::contains(r"D:\Work", "d:/work"));
    assert!(!windows::contains(r"D:\Work", r"D:\Workspace"));
    assert!(!windows::contains(r"D:\Work", r"C:\Work"));
    let env = [
        ("USERPROFILE", r"C:\Users\User"),
        ("HOME", r"C:\other"),
        ("LOCALAPPDATA", r"C:\Users\User\AppData\Local"),
        ("GROK_HOME", r"D:\grok"),
        ("CURSOR_CONFIG_DIR", r"D:\cursor"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    let env = windows::acp_data_env(env);
    for key in [
        "USERPROFILE",
        "LOCALAPPDATA",
        "GROK_HOME",
        "CURSOR_CONFIG_DIR",
    ] {
        assert!(env.contains_key(std::ffi::OsStr::new(key)));
    }
    assert_eq!(
        env[std::ffi::OsStr::new("HOME")],
        env[std::ffi::OsStr::new("USERPROFILE")]
    );
}

#[test]
fn windows_native_features_include_update_and_unrestricted() {
    let features = features("windows-x64", true);
    for expected in [
        "app-update/1",
        "provider-data/1",
        "provider-data-official/1",
        "provider-data-unrestricted/1",
        "codex-turns",
        "login-status",
        "workspace-policy/1",
        "session-collect/1",
        "local-llm/1",
        "skill-folders/1",
        "skill-cache/1",
        "home-folders/1",
    ] {
        assert!(features.contains(&expected));
    }
    assert!(!super::features("linux-x64", true).contains(&"provider-data-unrestricted/1"));
}

#[test]
fn bundled_windows_declarations_offer_explicit_unrestricted_acp() {
    let rows = kotoyose_protocol::bundled_declarations();
    for id in ["grok-build", "cursor-cli", "agy-cli"] {
        let row = rows.iter().find(|row| row.id == id).unwrap();
        let pin = row
            .platforms
            .iter()
            .find(|pin| pin.os == "windows" && pin.arch == "x64")
            .unwrap();
        assert_eq!(
            pin.max_capability,
            kotoyose_protocol::Capability::Unrestricted
        );
        assert!(row.acp.as_ref().unwrap().unrestricted_argv.is_some());
    }
}

#[cfg(windows)]
#[tokio::test]
async fn approved_windows_providers_are_advertised_in_hello() {
    let home = setup();
    write_policy(
        home.path(),
        json!({"adapters":["claude.agent-sdk","codex.app-server","grok-build","cursor-cli","agy-cli"]}),
    );
    for mut row in kotoyose_protocol::bundled_declarations()
        .into_iter()
        .filter(|row| row.driver == kotoyose_protocol::DataDriver::CliAcp)
    {
        let bytes = b"test executable";
        let mut document: Value = serde_json::from_str(&row.document).unwrap();
        document["platforms"]["windows-x64"]["install"] = json!({"version":row.version,"urls":["https://example.com/tool.exe"],"sha256":hash(bytes),"format":"raw","binary":"tool.exe"});
        document["network"]["download_hosts"]
            .as_array_mut()
            .unwrap()
            .push(json!("example.com"));
        row = parse_declaration(document.to_string().as_bytes()).unwrap();
        declarations::store(
            home.path(),
            &json!({"offers":[{"id":row.id,"sha256":row.sha256,"document":row.document}]}),
        )
        .unwrap();
        assert!(
            declarations::approve(home.path(), &row.id, &row.sha256, "unrestricted", false)
                .is_err()
        );
        declarations::approve(home.path(), &row.id, &row.sha256, "unrestricted", true).unwrap();
        install_artifact(home.path(), &"ab".repeat(32), &row.id, &row.sha256, bytes).unwrap();
    }
    let hello = crate::link::hello_frame(
        home.path(),
        &"ab".repeat(32),
        crate::delegation_relay::Availability::Available,
    )
    .await
    .unwrap()
    .payload()
    .unwrap();
    let providers = hello["providers"].as_array().unwrap();
    for id in ["grok-build", "cursor-cli", "agy-cli"] {
        assert!(hello["adapters"].as_array().unwrap().contains(&json!(id)));
        assert!(
            providers
                .iter()
                .any(|provider| provider["provider"] == id
                    && provider["capability"] == "unrestricted")
        );
    }
}

#[tokio::test]
async fn declaration_store_preview_and_legacy_install_are_advertised() {
    let home = setup();
    let bytes = b"test binary";
    approved_cli(home.path(), bytes);
    let row = approved_declaration(home.path(), &"ab".repeat(32), "fake-cli", None).unwrap();
    let pin = row.platforms[0].install.as_ref().unwrap();
    let current = artifact_root(home.path())
        .join(&row.id)
        .join(&pin.version)
        .join(&pin.sha256);
    let legacy = home
        .path()
        .join("tools/provider-data")
        .join(&row.profile_id)
        .join(&pin.sha256);
    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    std::fs::rename(current, &legacy).unwrap();
    let manifest_path = legacy.join("manifest.json");
    let mut manifest: Value = state::read_json(&manifest_path).unwrap();
    manifest["artifact"] = json!(format!("sha256:{}", pin.sha256));
    std::fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let preview = declarations::preview(home.path()).unwrap();
    assert_eq!(preview["offers"][0]["installed"], true);
    assert_eq!(preview["offers"][0]["status"], "approved");
    assert_eq!(
        declarations::advertised(home.path())[0]["provider"],
        "fake-cli"
    );
    let hello = crate::link::hello_frame(
        home.path(),
        &"ab".repeat(32),
        crate::delegation_relay::Availability::Available,
    )
    .await
    .unwrap()
    .payload()
    .unwrap();
    assert!(
        hello["adapters"]
            .as_array()
            .unwrap()
            .contains(&json!("fake-cli"))
    );
    assert_eq!(hello["providers"][0]["provider"], "fake-cli");
}

#[test]
fn declaration_preview_matches_bundled_provider_cards() {
    let home = setup();
    let rows = kotoyose_protocol::bundled_declarations();
    let payload = json!({"offers": rows.iter().map(|row| json!({
        "id":row.id, "sha256":row.sha256, "document":row.document
    })).collect::<Vec<_>>()});
    declarations::store(home.path(), &payload).unwrap();
    let preview = declarations::preview(home.path()).unwrap();
    for row in rows {
        let offer = preview["offers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|offer| offer["id"] == row.id)
            .unwrap();
        assert_eq!(offer["profile_id"], row.profile_id);
        assert_eq!(offer["display_name"], row.display_name);
        assert_eq!(offer["status"], "pending");
        let supported = row
            .platforms
            .iter()
            .any(|pin| format!("{}-{}", pin.os, pin.arch) == crate::declarations::platform_key());
        assert_eq!(!offer["capability"].is_null(), supported);
    }
}

#[cfg(windows)]
#[test]
fn declaration_preview_and_store_heal_legacy_directory_acls() {
    let home = setup();
    approved_cli(home.path(), b"test binary");
    let root = home.path().join("provider-declarations");
    let approved = root.join("approved");
    let offered = root.join("offered.json");
    let payload: Value = state::read_json(&offered).unwrap();
    for preview_first in [true, false] {
        state::protect_secret(&root).unwrap();
        state::protect_secret(&approved).unwrap();
        let mut permissions = std::fs::metadata(&offered).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&offered, permissions).unwrap();
        if preview_first {
            let preview = declarations::preview(home.path()).unwrap();
            assert_eq!(preview["offers"][0]["status"], "approved");
            std::fs::write(approved.join("probe.json"), b"{}").unwrap();
            std::fs::remove_file(approved.join("probe.json")).unwrap();
        }
        declarations::store(home.path(), &payload).unwrap();
        assert_eq!(
            declarations::preview(home.path()).unwrap()["offers"][0]["status"],
            "approved"
        );
        std::fs::write(root.join("probe.json"), b"{}").unwrap();
        std::fs::remove_file(root.join("probe.json")).unwrap();
    }
}

#[test]
fn quota_requires_pinned_command_and_allowed_adapter() {
    let home = setup();
    let mut policy = policy(home.path()).unwrap();
    let mut payload = json!({"provider":"claude","command":kotoyose_runtime::quota::pinned_quota_command("claude")});
    let req = resolve_quota(home.path(), "host", &policy, &payload).unwrap();
    assert_eq!(req.provider, "claude");
    assert!(req.fetch_quota);
    payload["command"] = json!(["arbitrary"]);
    assert!(resolve_quota(home.path(), "host", &policy, &payload).is_err());
    payload.as_object_mut().unwrap().remove("command");
    assert!(resolve_quota(home.path(), "host", &policy, &payload).is_err());
    payload["command"] = json!(kotoyose_runtime::quota::pinned_quota_command("claude"));
    policy.adapters.clear();
    assert!(resolve_quota(home.path(), "host", &policy, &payload).is_err());
    payload["provider"] = json!("cursor");
    assert!(resolve_quota(home.path(), "host", &policy, &payload).is_err());
}

#[path = "installer_tests.rs"]
mod installer_tests;

#[test]
fn resolve_turn_skips_reserved_policy_mcp_for_delegation() {
    let home = setup();
    write_policy(
        home.path(),
        json!({"mcp":{"kotoyose":{"type":"stdio","command":"fixture","args":[]}}}),
    );
    let policy = policy(home.path()).unwrap();
    let mut payload = turn(home.path());
    payload["preset"]["mcp_refs"] = json!(["child:kotoyose"]);
    let (_, ordinary) = resolve_turn(home.path(), "host", &policy, &payload).unwrap();
    assert!(ordinary.mcps.contains_key("kotoyose"));
    payload["delegation"] = json!({"token":"kyd_fixture"});
    let (_, relayed) = resolve_turn(home.path(), "host", &policy, &payload).unwrap();
    assert!(relayed.mcps.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn execute_registers_and_injects_relay_only_when_enabled() {
    let listener = crate::delegation_relay::Listener::start().await.unwrap();
    for setting in ["{}", r#"{"delegation_relay":false}"#] {
        let home = setup();
        std::fs::write(home.path().join("app.json"), setting).unwrap();
        let marker = home.path().join("session-new");
        let script = format!(
            r#"#!/bin/sh
IFS= read -r init
printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentCapabilities":{{"mcpCapabilities":{{"http":true}}}}}}}}'
IFS= read -r new
printf '%s' "$new" > '{}.tmp'
mv '{}.tmp' '{}'
printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s","models":{{"availableModels":[{{"modelId":"m"}}]}}}}}}'
IFS= read -r model
printf '%s\n' '{{"jsonrpc":"2.0","id":3,"result":{{}}}}'
IFS= read -r prompt
sleep 30
"#,
            marker.display(),
            marker.display(),
            marker.display()
        );
        let sha = approved_cli(home.path(), script.as_bytes());
        let mut payload = turn(home.path());
        payload["route"] = json!({"driver":"cli.acp","profile":"fake-cli","model":"m"});
        payload["declaration_sha256"] = json!(sha);
        payload["delegation"] = json!({"token":"kyd_fixture"});
        let frame = Frame::new(2, "turn", payload);
        let mut connection = listener.connect();
        let link = connection.link.clone();
        let (sender, _events) = mpsc::channel(4);
        let (_input, inputs) = mpsc::channel(4);
        let fingerprint = "ab".repeat(32);
        let work = execute(
            home.path(),
            &fingerprint,
            &frame,
            &sender,
            Arc::new(ApprovalRegistry::default()),
            Arc::new(RuntimeDispatcher::default()),
            Arc::new(skill_cache::Transfers::default()),
            inputs,
            Some(&link),
        );
        let mut work = Box::pin(work);
        tokio::select! {
            result = &mut work => panic!("turn stopped before launching ACP: {result:?}"),
            _ = tokio::time::timeout(Duration::from_secs(5), async {
                while !marker.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }) => assert!(marker.exists()),
        }
        let message: Value = serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap();
        let mcps = message["params"]["mcpServers"].as_array().unwrap();
        if setting == "{}" {
            assert_eq!(mcps[0]["name"], "kotoyose");
            assert_eq!(mcps[0]["headers"][0]["value"], "Bearer kyd_fixture");
            let url = mcps[0]["url"].as_str().unwrap();
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let http = client
                .post(url)
                .timeout(Duration::from_secs(5))
                .bearer_auth("kyd_fixture")
                .send();
            let command = tokio::select! {
                result = &mut work => panic!("turn stopped before relay request: {result:?}"),
                result = http => panic!("active token was rejected: {:?}", result.unwrap().status()),
                command = connection.next() => command.unwrap(),
            };
            assert!(matches!(
                command,
                crate::delegation_relay::Command::Request(..)
            ));
            drop(work);
            assert_eq!(
                client
                    .post(url)
                    .bearer_auth("kyd_fixture")
                    .send()
                    .await
                    .unwrap()
                    .status(),
                401
            );
        } else {
            assert!(mcps.is_empty());
        }
    }
}

#[test]
fn turn_auth_failure_is_scoped_to_provider_until_success() {
    let home = tempfile::tempdir().unwrap();
    let provider =
        auth_failures::turn_provider(&json!({"route":{"driver":"claude.agent-sdk"}})).to_owned();
    auth_failures::observe_turn(
        home.path(),
        &provider,
        "error",
        &json!({"code":"authentication_failed"}),
    );
    auth_failures::observe_turn(home.path(), "codex", "done", &Value::Null);
    assert!(auth_failures::requires_login(home.path(), "claude"));
    assert!(!auth_failures::requires_login(home.path(), "codex"));
    auth_failures::observe_turn(home.path(), &provider, "done", &Value::Null);
    assert!(!auth_failures::requires_login(home.path(), "claude"));
}
