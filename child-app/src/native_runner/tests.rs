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
            let ending=if hang {format!("IFS= read -r cancel\nprintf '%s' \"$cancel\" > '{}'\n",marker.display())} else {"printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":4,\"result\":{\"stopReason\":\"end_turn\"}}'\n".into()};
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
            let hello = crate::link::hello_frame(home.path(), &"ab".repeat(32))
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
            ] {
                assert!(
                    payload["features"]
                        .as_array()
                        .unwrap()
                        .contains(&json!(feature))
                );
            }
            assert_eq!(payload["session_import_sources"], json!(["claude"]));
            let pipe = Outbox::default();
            let mut runner = crate::runner::Runner::start(
                home.path(),
                Duration::from_secs(30),
                &pipe,
                false,
                &"ab".repeat(32),
            )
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
    let hello = crate::link::hello_frame(home.path(), &"ab".repeat(32))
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
    let hello = crate::link::hello_frame(home.path(), &"ab".repeat(32))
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

#[test]
fn expands_declared_paths_and_rejects_unsafe_templates() {
    let env = |key: &str| match key {
        "HOME" => Some("/home/example".into()),
        "LOCALAPPDATA" => Some(r"C:\Users\example\AppData\Local".into()),
        "APPDATA" => Some("".into()),
        _ => None,
    };
    let expand = |template| official::expand_declared_path(template, env);
    assert_eq!(
        expand("%LOCALAPPDATA%/Programs/OpenAI/Codex/bin/codex.exe").unwrap(),
        Path::new(r"C:\Users\example\AppData\Local").join("Programs/OpenAI/Codex/bin/codex.exe"),
    );
    assert_eq!(
        expand("$HOME/.local/bin/claude").unwrap(),
        Path::new("/home/example").join(".local/bin/claude"),
    );
    for template in [
        "$HOME/.local/../claude",
        "$HOME/..",
        "$HOME/.local/..\\claude",
        "$HOME/claude\0",
        "$HOME/claude\t",
        "%USERPROFILE%/bin/tool",
        "%APPDATA%/bin/tool",
        "$UNKNOWN/bin/tool",
    ] {
        assert_eq!(expand(template), None, "{template:?}");
    }
}

#[test]
fn cursor_windows_shim_uses_highest_complete_version() {
    let home = tempfile::tempdir().unwrap();
    let shim = home.path().join("agent.cmd");
    let argv = |paths: &[&Path]| {
        paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(official::cursor_windows_command(&shim), argv(&[&shim]));
    for (name, complete) in [
        ("2026.11.01", true),
        ("2026.11.23", true),
        ("2026.11.30", false),
    ] {
        let version = home.path().join("versions").join(name);
        std::fs::create_dir_all(&version).unwrap();
        std::fs::write(version.join("node.exe"), b"").unwrap();
        if complete {
            std::fs::write(version.join("index.js"), b"").unwrap();
        }
    }
    let latest = home.path().join("versions/2026.11.23");
    let expected = argv(&[&latest.join("node.exe"), &latest.join("index.js")]);
    for name in ["agent.cmd", "cursor-agent.cmd", "AGENT.CMD"] {
        assert_eq!(
            official::cursor_windows_command(&home.path().join(name)),
            expected
        );
    }
    let other = home.path().join("other.cmd");
    assert_eq!(official::cursor_windows_command(&other), argv(&[&other]));
}

fn test_official_installer() -> kotoyose_protocol::OfficialInstaller {
    kotoyose_protocol::OfficialInstaller {
        shell: if cfg!(windows) {
            kotoyose_protocol::InstallerShell::Powershell
        } else {
            kotoyose_protocol::InstallerShell::Bash
        },
        url: "https://example.com/install".into(),
        binary_name: "kotoyose-test-cli-unused".into(),
        binary_paths: vec![
            "$HOME/missing".into(),
            "$HOME/declared-cli".into(),
            "$HOME/other-cli".into(),
        ],
        version_argv: vec!["--version".into()],
        update_argv: Some(vec!["update".into()]),
    }
}

#[test]
fn declaration_resolution_honors_source_and_profile_fallback() {
    use state::{InstallSource, ProviderInstallConfig};
    let home = setup();
    approved_cli(home.path(), b"pinned executable");
    let mut row = approved_declaration(home.path(), &"ab".repeat(32), "fake-cli", None).unwrap();
    row.profile_id = "fake-profile".into();
    row.platforms[0].official_installer = Some(test_official_installer());
    let declared = home.path().join("declared-cli");
    let custom = home.path().join("custom-cli");
    std::fs::write(&custom, b"custom executable").unwrap();
    let mut settings = Settings::default();
    let resolve = |settings: &Settings| {
        official::resolve_with_env(home.path(), &row, settings, |key| {
            (key == "HOME").then(|| home.path().as_os_str().to_owned())
        })
    };
    assert_eq!(
        resolve(&settings).unwrap().active_source,
        InstallSource::Pinned
    );
    std::fs::write(&declared, b"official executable").unwrap();
    std::fs::write(home.path().join("other-cli"), b"second candidate").unwrap();
    assert_eq!(
        resolve(&settings).unwrap().active_source,
        InstallSource::Pinned
    );
    settings.provider_installs.insert(
        row.profile_id.clone(),
        ProviderInstallConfig {
            source: InstallSource::Official,
            custom_path: None,
        },
    );
    let resolved = resolve(&settings).unwrap();
    assert_eq!(resolved.active_source, InstallSource::Official);
    assert_eq!(resolved.argv, [declared.to_string_lossy()]);
    settings.provider_installs.insert(
        row.profile_id.clone(),
        ProviderInstallConfig {
            source: InstallSource::Pinned,
            custom_path: None,
        },
    );
    let pinned = resolve(&settings).unwrap();
    assert_eq!(pinned.active_source, InstallSource::Pinned);
    assert_eq!(
        pinned.argv,
        installer::managed_command(&row, &artifact_root(home.path())).unwrap()
    );

    for (path, valid) in [
        (Some(custom.to_string_lossy().into_owned()), true),
        (Some("relative/path".into()), false),
        (
            Some(home.path().join("missing").to_string_lossy().into_owned()),
            false,
        ),
        (Some(home.path().to_string_lossy().into_owned()), false),
        (Some(format!("{}\0", custom.display())), false),
        (None, false),
    ] {
        settings.provider_installs.insert(
            row.id.clone(),
            ProviderInstallConfig {
                source: InstallSource::Custom,
                custom_path: path,
            },
        );
        let result = resolve(&settings);
        if valid {
            let resolved = result.unwrap();
            assert_eq!(resolved.active_source, InstallSource::Custom);
            assert_eq!(resolved.argv, [custom.to_string_lossy()]);
        } else {
            assert!(result.is_err());
        }
    }
}

#[tokio::test]
async fn set_source_upgrades_existing_settings_and_preserves_other_values() {
    use state::InstallSource;
    let home = setup();
    let config = home.path().join("app.json");
    std::fs::write(
        &config,
        br#"{"runner_idle_seconds":123,"legacy":{"enabled":true}}"#,
    )
    .unwrap();
    let (old_revision, old) = state::settings_revision(home.path());
    let old = old.unwrap();
    assert!(old.provider_installs.is_empty());
    assert!(
        serde_json::to_value(old)
            .unwrap()
            .get("provider_installs")
            .is_none()
    );

    let cli = home.path().join("custom codex");
    std::fs::write(&cli, b"custom").unwrap();
    let path = cli.to_string_lossy().into_owned();
    let preview = declarations::set_source(
        home.path(),
        "codex-cli",
        InstallSource::Custom,
        Some(path.clone()),
    )
    .await
    .unwrap();
    assert_eq!(preview["offers"], json!([]));
    assert_eq!(
        official::resolve_native_cli(home.path(), "codex", "codex"),
        cli
    );
    std::fs::remove_file(&cli).unwrap();
    assert_eq!(
        official::resolve_native_cli(home.path(), "codex", "codex"),
        cli
    );
    let (revision, settings) = state::settings_revision(home.path());
    assert_ne!(revision, old_revision);
    let settings = settings.unwrap();
    assert_eq!(settings.runner_idle_seconds, 123);
    assert_eq!(settings.extra["legacy"], json!({"enabled":true}));
    assert_eq!(
        settings.provider_installs["codex-cli"]
            .custom_path
            .as_deref(),
        Some(path.as_str())
    );
    let stored: Value = state::read_json(&config).unwrap();
    assert_eq!(
        stored["provider_installs"]["codex-cli"],
        json!({"source":"custom","custom_path":path})
    );

    for (id, path) in [
        ("../codex", Some(cli.to_string_lossy().into_owned())),
        ("codex-cli", Some("x".repeat(513))),
        ("codex-cli", Some("relative".into())),
        ("codex-cli", None),
    ] {
        assert!(
            declarations::set_source(home.path(), id, InstallSource::Custom, path)
                .await
                .is_err()
        );
    }
    assert_eq!(state::settings_revision(home.path()).0, revision);
    declarations::set_source(home.path(), "codex-cli", InstallSource::Pinned, None)
        .await
        .unwrap();
    let stored: Value = state::read_json(&config).unwrap();
    assert_eq!(
        stored["provider_installs"]["codex-cli"],
        json!({"source":"pinned"})
    );
}

#[test]
fn installer_url_requires_https_and_refuses_shell_syntax() {
    assert!(official::validate_installer_url("https://cursor.com/install?win32=true").is_ok());
    for url in [
        "http://example.com/install",
        "https://",
        " HTTPS://example.com",
        "https://example.com/日本 語",
    ] {
        assert!(official::validate_installer_url(url).is_err(), "{url:?}");
    }
    for ch in [
        ';', '|', '&', '$', '`', '<', '>', '\n', '\r', '\t', '\0', '\\', '\'', '"',
    ] {
        assert!(
            official::validate_installer_url(&format!("https://example.com/{ch}install")).is_err()
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn approved_update_executes_custom_command_and_reports_versions() {
    use state::InstallSource;
    use std::os::unix::fs::PermissionsExt;
    let home = setup();
    approved_cli(home.path(), b"pinned executable");
    let row = approved_declaration(home.path(), &"ab".repeat(32), "fake-cli", None).unwrap();
    let mut document: Value = serde_json::from_str(&row.document).unwrap();
    document["platforms"][crate::declarations::platform_key()]["official_installer"] = json!({
        "shell":"bash", "url":"https://example.com/install", "binary_name":"fake-cli",
        "binary_paths":["$HOME/.local/bin/fake-cli"], "version_argv":["--version"], "update_argv":["update"],
    });
    let document = document.to_string();
    let sha = hash(document.as_bytes());
    let cli = home.path().join("custom-cli");
    std::fs::write(
        &cli,
        br#"#!/bin/sh
case "$1" in
    --version) if [ -f "$0.updated" ]; then echo 'v2'; else echo 'v1'; fi ;;
    update) touch "$0.updated"; echo "Updated $0"; printf 'warning\n' >&2 ;;
    *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    declarations::store(
        home.path(),
        &json!({"offers":[{"id":"fake-cli","sha256":sha,"document":document}]}),
    )
    .unwrap();
    let preview = declarations::set_source(
        home.path(),
        "fake-cli",
        InstallSource::Custom,
        Some(cli.to_string_lossy().into_owned()),
    )
    .await
    .unwrap();
    assert_eq!(preview["offers"][0]["active_source"], "custom");
    assert!(preview["offers"][0]["detected_version"].is_null());
    assert!(
        update_declaration(home.path(), "fake-cli", &sha)
            .await
            .is_err()
    );
    declarations::approve(home.path(), "fake-cli", &sha, "read", false).unwrap();
    assert!(
        update_declaration(home.path(), "fake-cli", &"00".repeat(32))
            .await
            .is_err()
    );
    let updated = update_declaration(home.path(), "fake-cli", &sha)
        .await
        .unwrap();
    assert_eq!(updated["ok"], true);
    assert_eq!(updated["previous_version"], "v1");
    assert_eq!(updated["version"], "v2");
    assert_eq!(updated["resolved_path"], cli.to_string_lossy().as_ref());
    assert_eq!(updated["offers"][0]["detected_version"], "v2");
    let output = updated["output"].as_str().unwrap();
    assert!(output.contains("Updated <path>"));
    assert!(output.contains("warning"));
}

#[cfg(unix)]
#[test]
fn version_cache_refreshes_on_request_and_binary_change() {
    use official::VersionProbe::{CachedOnly, IfMissing, Refresh};
    use state::InstallSource;
    use std::os::unix::fs::PermissionsExt;
    let home = setup();
    let cli = home.path().join("custom-cli");
    let version = cli.with_extension("version");
    std::fs::write(&cli, b"#!/bin/sh\nprintf '\\n'\ncat \"$0.version\"\n").unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cli = cli.to_string_lossy().into_owned();
    let resolved = official::ResolvedCommand {
        argv: vec![cli.clone()],
        display_path: cli.clone(),
        active_source: InstallSource::Custom,
    };
    let probe = |refresh| official::cached_version(&resolved, &["--version".into()], refresh);
    std::fs::write(&version, "v1\nsecond line").unwrap();
    assert_eq!(probe(CachedOnly), None);
    assert_eq!(probe(IfMissing).as_deref(), Some("v1"));
    std::fs::write(&version, "v2").unwrap();
    assert_eq!(probe(CachedOnly).as_deref(), Some("v1"));
    assert_eq!(probe(Refresh).as_deref(), Some("v2"));
    std::fs::write(&version, "v3").unwrap();
    // バイナリのサイズが変われば、以前のキャッシュは利用されない。
    std::fs::write(&cli, b"#!/bin/sh\ncat \"$0.version\"\n").unwrap();
    assert_eq!(probe(CachedOnly), None);
    assert_eq!(probe(IfMissing).as_deref(), Some("v3"));
    std::fs::write(&version, "v4").unwrap();
    official::invalidate_version_cache(Some(&cli));
    assert_eq!(probe(IfMissing).as_deref(), Some("v4"));
}

#[cfg(unix)]
#[test]
fn declaration_check_reprobes_only_the_requested_id() {
    use std::os::unix::fs::PermissionsExt;

    let home = setup();
    let mut settings = Settings::default();
    let mut offers = Vec::new();
    let mut version_files = Vec::new();
    for provider in ["claude-cli", "codex-cli"] {
        let row = kotoyose_protocol::bundled_declarations()
            .into_iter()
            .find(|row| row.id == provider)
            .unwrap();
        offers.push(json!({"id":row.id,"sha256":row.sha256,"document":row.document}));
        let cli = home.path().join(provider);
        std::fs::write(&cli, b"#!/bin/sh\ncat \"$0.version\"\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let version = cli.with_extension("version");
        std::fs::write(&version, "v1").unwrap();
        version_files.push(version);
        settings.provider_installs.insert(
            provider.into(),
            state::ProviderInstallConfig {
                source: InstallSource::Custom,
                custom_path: Some(cli.to_string_lossy().into_owned()),
            },
        );
    }
    settings
        .save(home.path(), &state::settings_revision(home.path()).0)
        .unwrap();
    declarations::store(home.path(), &json!({"offers":offers})).unwrap();
    let cold = declarations::check(home.path(), "claude-cli").unwrap();
    assert_eq!(cold["offers"][0]["detected_version"], "v1");
    assert_eq!(cold["offers"][0]["status"], "pending");
    assert_eq!(cold["offers"][0]["installed"], true);
    assert!(cold["offers"][1]["detected_version"].is_null());
    let warm = declarations::preview(home.path()).unwrap();
    assert_eq!(warm["offers"][1]["detected_version"], "v1");
    for version in version_files {
        std::fs::write(version, "v2").unwrap();
    }
    let refreshed = declarations::check(home.path(), "claude-cli").unwrap();
    assert_eq!(refreshed["offers"][0]["detected_version"], "v2");
    assert_eq!(refreshed["offers"][1]["detected_version"], "v1");
}

#[test]
fn installer_environment_strips_secrets_and_preserves_os_and_proxy_settings() {
    use std::ffi::OsStr;

    for secret in [
        "KOTOYOSE_SECRET",
        "harness_token",
        "POSTGRES_PASSWORD",
        "MEMORY_SERVICE_TOKEN",
        "Anthropic_Api_Key",
        "OPENAI_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "XAI_API_KEY",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "GITHUB_TOKEN",
        "GH_TOKEN",
    ] {
        assert!(
            !official::installer_env_key_allowed(OsStr::new(secret)),
            "{secret}"
        );
    }
    for setting in [
        "HTTPS_PROXY",
        "http_proxy",
        "NO_PROXY",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "PROCESSOR_ARCHITECTURE",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "PSModulePath",
        "ALLUSERSPROFILE",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "SystemRoot",
        "ComSpec",
        "TEMP",
        "TMP",
        "PATH",
        "HOME",
        "XDG_CONFIG_HOME",
    ] {
        assert!(
            official::installer_env_key_allowed(OsStr::new(setting)),
            "{setting}"
        );
    }
}

#[test]
fn windows_batch_shims_are_detected_case_insensitively_for_updates() {
    for (binary, is_batch) in [
        ("claude.cmd", true),
        ("codex.BAT", true),
        ("codex.CmD", true),
        ("codex.cmd.exe", false),
        ("codex", false),
    ] {
        assert_eq!(official::is_windows_batch(Path::new(binary)), is_batch);
    }
}

#[test]
fn default_install_mode_uses_saved_source_when_available() {
    let home = setup();
    approved_cli(home.path(), b"pinned executable");
    let mut row = approved_declaration(home.path(), &"ab".repeat(32), "fake-cli", None).unwrap();
    let platform = &mut row.platforms[0];
    assert_eq!(
        default_install_mode(platform, Some(InstallSource::Official)),
        "pinned"
    );
    platform.official_installer = Some(test_official_installer());
    for (source, expected) in [
        (None, "official"),
        (Some(InstallSource::Pinned), "pinned"),
        (Some(InstallSource::Official), "official"),
        (Some(InstallSource::Custom), "official"),
    ] {
        assert_eq!(default_install_mode(platform, source), expected);
    }
    platform.install = None;
    assert_eq!(
        default_install_mode(platform, Some(InstallSource::Pinned)),
        "official"
    );
}

fn save_removal_source(home: &Path, source: InstallSource) {
    let (revision, settings) = state::settings_revision(home);
    let mut settings = settings.unwrap();
    settings.provider_installs.insert(
        "fake-cli".into(),
        state::ProviderInstallConfig {
            source,
            custom_path: (source == InstallSource::Custom).then(|| {
                std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            }),
        },
    );
    settings.save(home, &revision).unwrap();
}

#[tokio::test]
async fn remove_pinned_deletes_current_and_legacy_and_refreshes_presence() {
    let home = setup();
    let sha = approved_cli(home.path(), b"binary");
    save_removal_source(home.path(), InstallSource::Custom);
    let current = artifact_root(home.path()).join("fake-cli");
    let legacy = home.path().join("tools/provider-data/fake-cli/legacy-sha");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("binary"), b"legacy").unwrap();
    assert_eq!(
        declarations::preview(home.path()).unwrap()["offers"][0]["pinned_present"],
        true
    );
    let result = declarations::remove_pinned(home.path(), "fake-cli", &sha)
        .await
        .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["offers"][0]["pinned_present"], false);
    assert!(!current.exists());
    assert!(!legacy.parent().unwrap().exists());
}

#[tokio::test]
async fn remove_pinned_refuses_saved_pinned_source() {
    let home = setup();
    let sha = approved_cli(home.path(), b"binary");
    save_removal_source(home.path(), InstallSource::Pinned);
    let error = declarations::remove_pinned(home.path(), "fake-cli", &sha)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Switch the install source to Official or Custom")
    );
    assert!(artifact_root(home.path()).join("fake-cli").exists());
}

#[tokio::test]
async fn remove_pinned_refuses_effective_pinned_source_without_config() {
    let home = setup();
    let sha = approved_cli(home.path(), b"binary");
    let row = approved_declaration(home.path(), &"ab".repeat(32), "fake-cli", Some(&sha)).unwrap();
    let settings = Settings::load(home.path()).unwrap();
    assert!(official::install_config(&settings, &row.id, &row.profile_id).is_none());
    assert!(official::platform_installer(&row).is_none());
    assert_eq!(
        official::resolve_declaration_command(home.path(), &row, &settings)
            .unwrap()
            .active_source,
        InstallSource::Pinned
    );
    let error = declarations::remove_pinned(home.path(), "fake-cli", &sha)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Switch the install source to Official or Custom")
    );
    assert!(artifact_root(home.path()).join("fake-cli").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn remove_pinned_refuses_symlink_and_preserves_outside_target() {
    for ancestor in [false, true] {
        let home = setup();
        let sha = approved_cli(home.path(), b"binary");
        save_removal_source(home.path(), InstallSource::Custom);
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("keep"), b"untouched").unwrap();
        let link = if ancestor {
            artifact_root(home.path())
        } else {
            artifact_root(home.path()).join("fake-cli")
        };
        std::fs::remove_dir_all(&link).unwrap();
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        let error = declarations::remove_pinned(home.path(), "fake-cli", &sha)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Refusing linked pinned artifact")
        );
        assert_eq!(
            std::fs::read(outside.path().join("keep")).unwrap(),
            b"untouched"
        );
        assert!(
            std::fs::symlink_metadata(link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}

#[tokio::test(start_paused = true)]
async fn child_turn_honors_host_approval_timeout_and_legacy_default() {
    use kotoyose_runtime::ApprovalDecision;

    let registry = Arc::new(ApprovalRegistry::default());
    for (preset, expires_after) in [
        (json!({}), Duration::from_secs(120)),
        (
            json!({"approval_timeout_seconds": 1800}),
            Duration::from_secs(1800),
        ),
    ] {
        let approvals = turn_approvals(registry.clone(), "host:1".into(), &preset).unwrap();
        let (_, pending) = approvals.request("tool", "title", "read").unwrap();
        let start = tokio::time::Instant::now();
        assert_eq!(pending.wait().await.unwrap(), ApprovalDecision::RejectOnce);
        assert!(
            (expires_after..=expires_after + Duration::from_millis(1)).contains(&start.elapsed())
        );
    }
    assert!(
        turn_approvals(
            registry,
            "host:1".into(),
            &json!({"approval_timeout_seconds": 0})
        )
        .is_err()
    );
}
