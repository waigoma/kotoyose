#![cfg(unix)]
mod common;
use common::*;
use kotoyose_domain::{AuthConfig, Surface};
use kotoyose_runtime::{AgentDriver, CodexDriver, RuntimeDispatcher, TurnEvent};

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
        req.surface = Surface::Write;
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
            text: "codex text".into()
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
            if let TurnEvent::TextDelta { text } = e {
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
    req.surface = surface;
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
