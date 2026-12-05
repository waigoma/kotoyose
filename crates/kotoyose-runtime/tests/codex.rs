#![cfg(unix)]
mod common;
use common::*;
use kotoyose_domain::{AuthConfig, Surface};
use kotoyose_runtime::{AgentDriver, CodexDriver, RuntimeDispatcher, TurnEvent};
use serde_json::json;

#[tokio::test]
async fn api_key_approval_stream_and_cache_resume() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
assert sys.argv[1:]==['app-server']
assert os.environ['OPENAI_API_KEY']=='resolved-key' and os.environ['OPENAI_BASE_URL']=='https://example.test/v1'
assert 'ANTHROPIC_API_KEY' not in os.environ
v=read();assert v['method']=='initialize';reply(v,{})
v=read();assert v['method']=='initialized'
v=read();assert v['method'] in ['thread/start','thread/resume'];p=v['params'];assert p['sandbox']=='workspace-write' and p['approvalPolicy']=='on-request'
if v['method']=='thread/resume': assert p['threadId']=='thread-id'
reply(v,{'thread':{'id':'thread-id'}})
v=read();assert v['method']=='turn/start' and v['params']['effort']=='high';reply(v,{'turn':{'id':'turn-id'}})
emit({'jsonrpc':'2.0','method':'item/agentMessage/delta','params':{'threadId':'thread-id','turnId':'turn-id','delta':'codex text'}})
emit({'jsonrpc':'2.0','method':'item/started','params':{'item':{'type':'commandExecution','id':'tool','command':'ls'}}})
emit({'jsonrpc':'2.0','id':900,'method':'item/commandExecution/requestApproval','params':{'threadId':'thread-id','turnId':'turn-id','itemId':'tool','reason':'list'}})
v=read();assert v['id']==900 and v['result']['decision']=='accept'
emit({'jsonrpc':'2.0','method':'item/completed','params':{'item':{'type':'commandExecution','id':'tool','status':'completed','aggregatedOutput':'ok'}}})
emit({'jsonrpc':'2.0','method':'thread/tokenUsage/updated','params':{'tokenUsage':{'total':{'inputTokens':12,'outputTokens':2,'cachedInputTokens':4},'last':{'inputTokens':1,'outputTokens':1,'cachedInputTokens':0}}}})
emit({'jsonrpc':'2.0','method':'turn/completed','params':{'turn':{'id':'turn-id','status':'completed'}}})
"#,
    );
    let driver = CodexDriver {
        binary,
        auth: AuthConfig::ApiKey {
            secret: None,
            env: None,
            base_url: Some("https://example.test/v1".into()),
        },
    };
    let dispatcher = RuntimeDispatcher::default();
    for _ in 0..2 {
        let mut req = request();
        req.approval = legacy(Surface::Write, kotoyose_domain::ApprovalMode::Auto);
        req.reasoning_effort = Some("high".into());
        req.resolved_secret = Some("resolved-key".into());
        let registry = approvals(&mut req);
        let events = collect(
            dispatcher.run_with_driver(&driver, req).await.unwrap(),
            Some(&registry),
        )
        .await;
        success(&events, Some("thread-id"));
        assert!(events.contains(&TurnEvent::TextDelta {
            text: "codex text".into(),
            block: None
        }));
        assert!(events.iter().any(|e| matches!(
            e,
            TurnEvent::Usage {
                prompt_tokens: 12,
                ..
            }
        )));
        assert_eq!(
            dispatcher.sessions.get("conversation").as_deref(),
            Some("thread-id")
        );
    }
}
#[tokio::test]
async fn subscription_and_surface_deny_execution() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
assert os.environ['CODEX_HOME']=='/tmp/test-codex-home' and 'OPENAI_API_KEY' not in os.environ
v=read();reply(v,{})
read()
v=read();assert v['params']['sandbox']=='read-only';reply(v,{'thread':{'id':'t'}})
v=read();reply(v,{'turn':{'id':'u'}})
emit({'jsonrpc':'2.0','id':'approval','method':'item/commandExecution/requestApproval','params':{'itemId':'tool'}})
v=read();assert v['result']['decision']=='decline'
emit({'jsonrpc':'2.0','method':'turn/completed','params':{'turn':{'status':'completed'}}})
"#,
    );
    let driver = CodexDriver {
        binary,
        auth: AuthConfig::Subscription {
            home: Some("/tmp/test-codex-home".into()),
            config_dir: None,
        },
    };
    success(
        &collect(driver.run_turn(request()).await.unwrap(), None).await,
        Some("t"),
    );
}

#[tokio::test]
async fn edit_auto_denies_execute_locally_without_a_permission_event() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();reply(v,{})
read()
v=read();assert v['params']['approvalPolicy']=='untrusted';reply(v,{'thread':{'id':'t'}})
v=read();reply(v,{'turn':{'id':'u'}})
emit({'jsonrpc':'2.0','id':'approval','method':'item/commandExecution/requestApproval','params':{'itemId':'tool'}})
v=read();assert v['result']['decision']=='decline'
emit({'jsonrpc':'2.0','method':'turn/completed','params':{'turn':{'status':'completed'}}})
"#,
    );
    let driver = CodexDriver {
        binary,
        auth: AuthConfig::ApiKey {
            env: None,
            base_url: None,
            secret: None,
        },
    };
    let mut req = request();
    req.resolved_secret = Some("key".into());
    req.approval = kotoyose_domain::approval::TurnApproval::Policy(
        kotoyose_domain::approval::ApprovalPolicy::preset(
            kotoyose_domain::approval::PresetId::EditAuto,
        ),
    );
    let registry = std::sync::Arc::new(kotoyose_runtime::ApprovalRegistry::new(
        std::time::Duration::from_secs(2),
    ));
    req.approvals = Some(std::sync::Arc::new(kotoyose_runtime::TurnApprovals::new(
        registry.clone(),
        "owner",
    )));
    let events = collect(driver.run_turn(req).await.unwrap(), Some(&registry)).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TurnEvent::PermissionRequest { .. })),
        "{events:?}"
    );
    success(&events, Some("t"));
}

#[tokio::test]
async fn read_only_declines_file_change_locally_without_a_permission_event() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();reply(v,{})
read()
v=read();assert v['params']['approvalPolicy']=='untrusted';reply(v,{'thread':{'id':'t'}})
v=read();reply(v,{'turn':{'id':'u'}})
emit({'jsonrpc':'2.0','id':'approval','method':'item/fileChange/requestApproval','params':{'itemId':'tool'}})
v=read();assert v['result']['decision']=='decline'
emit({'jsonrpc':'2.0','method':'turn/completed','params':{'turn':{'status':'completed'}}})
"#,
    );
    let driver = CodexDriver {
        binary,
        auth: AuthConfig::ApiKey {
            env: None,
            base_url: None,
            secret: None,
        },
    };
    let mut req = request();
    req.resolved_secret = Some("key".into());
    req.approval = kotoyose_domain::approval::TurnApproval::Policy(
        kotoyose_domain::approval::ApprovalPolicy::preset(
            kotoyose_domain::approval::PresetId::ReadOnly,
        ),
    );
    let registry = std::sync::Arc::new(kotoyose_runtime::ApprovalRegistry::new(
        std::time::Duration::from_secs(2),
    ));
    req.approvals = Some(std::sync::Arc::new(kotoyose_runtime::TurnApprovals::new(
        registry.clone(),
        "owner",
    )));
    let events = collect(driver.run_turn(req).await.unwrap(), Some(&registry)).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TurnEvent::PermissionRequest { .. })),
        "{events:?}"
    );
    success(&events, Some("t"));
}

#[tokio::test]
async fn completed_item_fallback_without_duplicate_delta() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();reply(v,{})
read()
v=read();reply(v,{'thread':{'id':'t'}})
v=read();reply(v,{'turn':{'id':'u'}})
emit({'jsonrpc':'2.0','method':'item/agentMessage/delta','params':{'itemId':'first','delta':'first'}})
emit({'jsonrpc':'2.0','method':'item/completed','params':{'item':{'id':'first','type':'agentMessage','text':'first'}}})
emit({'jsonrpc':'2.0','method':'item/completed','params':{'item':{'id':'second','type':'agentMessage','text':'second'}}})
emit({'jsonrpc':'2.0','method':'turn/completed','params':{'turn':{'status':'completed'}}})
"#,
    );
    let driver = CodexDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let events = collect(driver.run_turn(request()).await.unwrap(), None).await;
    success(&events, Some("t"));
    let texts: Vec<_> = events
        .iter()
        .filter_map(|e| {
            if let TurnEvent::TextDelta { text, .. } = e {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(texts, vec!["first", "second"]);
}
#[tokio::test]
async fn drop_sends_interrupt() {
    use futures_util::StreamExt;
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("interrupted");
    let binary = script(
        dir.path(),
        &format!(
            r#"
v=read();reply(v,{{}})
read()
v=read();reply(v,{{'thread':{{'id':'t'}}}})
v=read();reply(v,{{'turn':{{'id':'u'}}}})
emit({{'jsonrpc':'2.0','method':'item/agentMessage/delta','params':{{'delta':'ready'}}}})
v=read();assert v['method']=='turn/interrupt' and v['params']=={{'threadId':'t','turnId':'u'}}
open({marker:?},'w').write('done')
"#,
            marker = marker.to_str().unwrap()
        ),
    );
    let driver = CodexDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let mut stream = driver.run_turn(request()).await.unwrap();
    assert!(matches!(
        stream.next().await,
        Some(TurnEvent::TextDelta { .. })
    ));
    drop(stream);
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !marker.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn usage_limit_notification_is_retryable() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();reply(v,{})
read();v=read();reply(v,{'thread':{'id':'thread-id'}})
v=read();reply(v,{'turn':{'id':'turn-id'}})
emit({'jsonrpc':'2.0','method':'error','params':{'error':{'codexErrorInfo':'usageLimitExceeded','message':'limit'}}})
"#,
    );
    let driver = CodexDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let events = collect(driver.run_turn(request()).await.unwrap(), None).await;
    assert!(
        matches!(events.last(), Some(TurnEvent::Error { code, retryable: true, .. }) if code == "rate_limited")
    );
}

async fn assert_thread_start_sandbox(isolated: bool, surface: Surface, expected: &str) {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        &format!(
            r#"
v=read();reply(v,{{}})
read()
v=read()
assert v['method']=='thread/start'
assert v['params']['sandbox']=={expected:?}, v['params']
reply(v,{{'thread':{{'id':'t'}}}})
v=read();reply(v,{{'turn':{{'id':'u'}}}})
emit({{'jsonrpc':'2.0','method':'turn/completed','params':{{'turn':{{'status':'completed'}}}}}})
"#,
        ),
    );
    let driver = CodexDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let mut req = request();
    req.isolated = isolated;
    req.approval = legacy(surface, kotoyose_domain::ApprovalMode::Auto);
    let events = collect(driver.run_turn(req).await.unwrap(), None).await;
    success(&events, Some("t"));
}

#[tokio::test]
async fn non_isolated_thread_start_uses_surface_sandbox() {
    for (surface, expected) in [
        (Surface::Read, "read-only"),
        (Surface::Write, "workspace-write"),
        (Surface::Full, "danger-full-access"),
    ] {
        assert_thread_start_sandbox(false, surface, expected).await;
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn isolated_thread_start_disables_codex_sandbox() {
    use kotoyose_runtime::isolation;

    if !isolation::bwrap_available() {
        eprintln!("bwrap is not available");
        return;
    }
    let output = isolation::isolated_command("/bin/true", &[], None, Surface::Read, None)
        .unwrap()
        .output()
        .await
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    if !output.status.success()
        && (error.contains("Operation not permitted")
            || error.contains("No permissions to create new namespace")
            || error.contains("Creating new namespace failed"))
    {
        eprintln!("bwrap execution unavailable: {error}");
        return;
    }
    assert!(output.status.success(), "{error}");

    for surface in [Surface::Read, Surface::Write] {
        assert_thread_start_sandbox(true, surface, "danger-full-access").await;
    }
}

async fn notification_events(notifications: &[(&str, serde_json::Value)]) -> Vec<TurnEvent> {
    let dir = tempfile::tempdir().unwrap();
    let mut body = String::from(
        "import json\nv=read();reply(v,{})\nread()\nv=read();reply(v,{'thread':{'id':'t'}})\nv=read();reply(v,{'turn':{'id':'u'}})\n",
    );
    for (method, params) in notifications {
        let message = serde_json::json!({"jsonrpc": "2.0", "method": method, "params": params});
        body.push_str(&format!("emit(json.loads({:?}))\n", message.to_string()));
    }
    body.push_str("emit({'jsonrpc':'2.0','method':'turn/completed','params':{'turn':{'status':'completed'}}})\n");
    let driver = CodexDriver {
        binary: script(dir.path(), &body),
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let events = collect(driver.run_turn(request()).await.unwrap(), None).await;
    success(&events, Some("t"));
    events
}

#[tokio::test]
async fn command_item_carries_command_and_exit_code() {
    // unverified shape
    let events = notification_events(&[
        ("item/started", json!({"item":{"type":"commandExecution","id":"cmd","command":"ls","cwd":"/workspace"}})),
        ("item/completed", json!({"item":{"type":"commandExecution","id":"cmd","status":"failed","aggregatedOutput":"error","exitCode":2}})),
    ]).await;
    assert!(events.iter().any(|event| matches!(event,
        TurnEvent::ToolCall { id, input: Some(input), .. }
        if id == "cmd" && *input == json!({"command":"ls","cwd":"/workspace"})
    )));
    assert!(events.iter().any(|event| matches!(event,
        TurnEvent::ToolResult { id, is_error: true, output: Some(output), .. }
        if id == "cmd" && output.text.as_deref() == Some("error") && output.exit_code == Some(2) && output.diffs.is_empty()
    )));
}

#[tokio::test]
async fn file_change_item_carries_unified_diff() {
    for status in ["completed", "failed", "declined"] {
        // unverified shape
        let events = notification_events(&[("item/completed", json!({"item":{
            "type":"fileChange","id":"edit","status":status,"changes":[{"path":"a.txt","diff":"@@ -1 +1 @@\n-old\n+new"}]
        }}))]).await;
        let output = events.iter().find_map(|event| match event {
            TurnEvent::ToolResult { id, output, .. } if id == "edit" => output.as_ref(),
            _ => None,
        });
        if status == "completed" {
            let diff = &output.unwrap().diffs[0];
            assert_eq!(diff.path, "a.txt");
            assert_eq!(diff.unified.as_deref(), Some("@@ -1 +1 @@\n-old\n+new"));
        } else {
            assert!(output.is_none_or(|output| output.diffs.is_empty()));
        }
    }
}

#[tokio::test]
async fn token_usage_sets_context_fields() {
    // unverified shape
    let events = notification_events(&[(
        "thread/tokenUsage/updated",
        json!({"tokenUsage":{
            "total":{"inputTokens":2500,"outputTokens":200,"cachedInputTokens":500},
            "last":{"inputTokens":1200,"outputTokens":100,"cachedInputTokens":400},
            "modelContextWindow":272000
        }}),
    )])
    .await;
    assert!(events.iter().any(|event| matches!(
        event,
        TurnEvent::Usage {
            prompt_tokens: 2500,
            completion_tokens: 200,
            cache_read_tokens: 500,
            input_includes_cache: true,
            cache_read_unknown: false,
            context_tokens: Some(1200),
            context_window: Some(272000),
            ..
        }
    )));
}

#[tokio::test]
async fn token_usage_without_window_leaves_none() {
    let events = notification_events(&[
        (
            "thread/tokenUsage/updated",
            json!({"tokenUsage":{"modelContextWindow":272000}}),
        ),
        (
            "thread/tokenUsage/updated",
            json!({"tokenUsage":{"last":{"inputTokens":1200,"outputTokens":1}}}),
        ),
        (
            "thread/tokenUsage/updated",
            json!({"tokenUsage":{"total":{"inputTokens":2400,"outputTokens":2}}}),
        ),
    ])
    .await;
    let usage: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Usage {
                prompt_tokens,
                context_tokens,
                context_window,
                ..
            } => Some((*prompt_tokens, *context_tokens, *context_window)),
            _ => None,
        })
        .collect();
    assert_eq!(usage, [(1200, Some(1200), None), (2400, None, None)]);
}

#[tokio::test]
async fn mcp_item_carries_arguments_and_result() {
    let arguments = json!({"query":"x".repeat(64 * 1024 + 1)});
    for (result, expected) in [(json!({"ok":true}), r#"{"ok":true}"#), (json!("ok"), "ok")] {
        // unverified shape
        let events = notification_events(&[
            ("item/started", json!({"item":{"type":"mcpToolCall","id":"mcp","arguments":arguments}})),
            ("item/completed", json!({"item":{"type":"mcpToolCall","id":"mcp","status":"completed","result":result}})),
        ]).await;
        assert!(events.iter().any(|event| matches!(event,
            TurnEvent::ToolCall { input: Some(input), .. }
            if input["query"].as_str().is_some_and(|query| query == format!("{}…[truncated]", "x".repeat(64 * 1024)))
        )));
        assert!(events.iter().any(|event| matches!(event,
            TurnEvent::ToolResult { output: Some(output), .. } if output.text.as_deref() == Some(expected)
        )));
    }
}

#[tokio::test]
async fn agent_message_blocks_survive_interleaved_tools() {
    let events = notification_events(&[
        ("item/agentMessage/delta", serde_json::json!({"itemId":"m1","delta":"No such f"})),
        ("item/started", serde_json::json!({"item":{"type":"commandExecution","id":"a","command":"ls"}})),
        ("item/started", serde_json::json!({"item":{"type":"commandExecution","id":"b","command":"pwd"}})),
        ("item/completed", serde_json::json!({"item":{"type":"commandExecution","id":"a","status":"completed","exitCode":0}})),
        ("item/agentMessage/delta", serde_json::json!({"itemId":"m1","delta":"ile"})),
        ("item/completed", serde_json::json!({"item":{"type":"agentMessage","id":"m2","text":"Checking again."}})),
    ]).await;
    let ids: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            TurnEvent::TextDelta { block, .. } => Some(block.as_deref()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, [Some("m1"), Some("m1"), Some("m2")]);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, TurnEvent::ToolCall { .. }))
    );
}

#[tokio::test]
async fn rewind_forks_at_turn_and_prompts_the_returned_thread() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read(); assert v['method']=='initialize'; reply(v,{})
assert read()['method']=='initialized'
v=read(); assert v['method']=='thread/fork'
assert v['params']['threadId']=='source' and v['params']['lastTurnId']=='kept'
reply(v,{'thread':{'id':'forked'}})
v=read(); assert v['method']=='turn/start' and v['params']['threadId']=='forked'
reply(v,{'turn':{'id':'next'}})
emit({'jsonrpc':'2.0','method':'turn/completed','params':{'threadId':'forked','turn':{'id':'next','status':'completed'}}})
"#,
    );
    let driver = CodexDriver {
        binary,
        auth: AuthConfig::Subscription {
            home: None,
            config_dir: None,
        },
    };
    let mut req = request();
    req.fork_from = Some(kotoyose_protocol::rewind::ForkFrom {
        session_id: "source".into(),
        at: "kept".into(),
    });
    let reference = req.turn_reference.clone();
    success(
        &collect(driver.run_turn(req).await.unwrap(), None).await,
        Some("forked"),
    );
    assert_eq!(reference.get().map(String::as_str), Some("next"));
}
