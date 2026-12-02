#![cfg(unix)]
mod common;
use common::*;
use kotoyose_domain::{AuthConfig, McpServer};
use kotoyose_runtime::{AgentDriver, ClaudeDriver, TurnEvent};

#[tokio::test]
async fn subscription_and_custom_endpoint_stream_control_and_mcp() {
    for api in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let checks = if api {
            "assert os.environ['ANTHROPIC_AUTH_TOKEN']=='resolved-key' and os.environ['ANTHROPIC_BASE_URL']=='https://example.test'\nassert 'ANTHROPIC_API_KEY' not in os.environ"
        } else {
            "assert os.environ['CLAUDE_CONFIG_DIR']=='/tmp/test-claude-home'\nassert all(k not in os.environ for k in ['ANTHROPIC_API_KEY','ANTHROPIC_AUTH_TOKEN','ANTHROPIC_BASE_URL','CLAUDE_CODE_OAUTH_TOKEN'])"
        };
        let body = format!(
            "{checks}\n{}",
            r#"
for flag,value in [('--output-format','stream-json'),('--input-format','stream-json'),('--model','test-model'),('--resume','saved'),('--system-prompt','instructions')]: assert sys.argv[sys.argv.index(flag)+1]==value
assert '--verbose' in sys.argv
mcp_path=sys.argv[sys.argv.index('--mcp-config')+1]
assert json.load(open(mcp_path))['mcpServers']['fixture']['command']=='echo'
v=read();assert v['request']['subtype']=='initialize'
emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id'],'response':{}}})
v=read();assert v['type']=='user' and 'hello' in v['message']['content']
emit({'type':'system','subtype':'init','session_id':'claude-session'})
emit({'type':'stream_event','event':{'type':'content_block_delta','delta':{'type':'text_delta','text':'claude text'}}})
emit({'type':'stream_event','event':{'type':'content_block_delta','delta':{'type':'thinking_delta','thinking':'reason'}}})
emit({'type':'assistant','message':{'content':[{'type':'text','text':'claude text'},{'type':'tool_use','id':'tool','name':'Read','input':{}}]}})
emit({'type':'control_request','request_id':'p','request':{'subtype':'can_use_tool','tool_name':'Read','tool_use_id':'tool','input':{'file_path':'x'}}})
v=read();assert v['response']['request_id']=='p' and v['response']['response']['behavior']=='allow' and v['response']['response']['updatedInput']=={'file_path':'x'}
emit({'type':'user','message':{'content':[{'type':'tool_result','tool_use_id':'tool','content':'contents'}]}})
emit({'type':'result','is_error':False,'session_id':'claude-session','usage':{'input_tokens':2,'output_tokens':3,'cache_read_input_tokens':1},'total_cost_usd':0.01})
"#
        );
        let binary = script(dir.path(), &body);
        let auth = if api {
            AuthConfig::ApiKey {
                secret: None,
                env: None,
                base_url: Some("https://example.test".into()),
            }
        } else {
            AuthConfig::Subscription {
                config_dir: Some("/tmp/test-claude-home".into()),
                home: None,
            }
        };
        let mut req = request();
        req.resume_session_id = Some("saved".into());
        req.system_prompt = Some("instructions".into());
        req.resolved_secret = Some("resolved-key".into());
        req.mcps.insert(
            "fixture".into(),
            McpServer::Stdio {
                command: "echo".into(),
                args: vec![],
                env: Default::default(),
            },
        );
        let registry = approvals(&mut req);
        let events = collect(
            ClaudeDriver { binary, auth }.run_turn(req).await.unwrap(),
            Some(&registry),
        )
        .await;
        success(&events, Some("claude-session"));
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, TurnEvent::TextDelta { .. }))
                .count(),
            1
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, TurnEvent::ToolCall { .. }))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, TurnEvent::ToolResult { .. }))
        );
    }
}
#[tokio::test]
async fn standard_api_key_env() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
assert os.environ['ANTHROPIC_API_KEY']=='key'
assert 'ANTHROPIC_AUTH_TOKEN' not in os.environ and 'ANTHROPIC_BASE_URL' not in os.environ
v=read();emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id']}})
read()
emit({'type':'assistant','message':{'content':[{'type':'text','text':'final'}]}})
emit({'type':'result','is_error':False,'session_id':'s'})
"#,
    );
    let mut req = request();
    req.resolved_secret = Some("key".into());
    let driver = ClaudeDriver {
        binary,
        auth: AuthConfig::ApiKey {
            secret: None,
            env: None,
            base_url: None,
        },
    };
    success(
        &collect(driver.run_turn(req).await.unwrap(), None).await,
        Some("s"),
    );
}

#[tokio::test]
async fn approval_timeout_denies_tool_and_completes_turn() {
    use std::{sync::Arc, time::Duration};
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id']}})
read()
emit({'type':'control_request','request_id':'tool','request':{'subtype':'can_use_tool','tool_name':'Bash','tool_use_id':'t','input':{}}})
v=read();assert v['response']['response']['behavior']=='deny'
emit({'type':'assistant','message':{'content':[{'type':'text','text':'continuing after denial'}]}})
emit({'type':'result','is_error':False,'session_id':'s'})
"#,
    );
    let registry = Arc::new(kotoyose_runtime::ApprovalRegistry::new(
        Duration::from_millis(10),
    ));
    let mut req = request();
    req.approval = kotoyose_domain::ApprovalMode::Client;
    req.approvals = Some(Arc::new(kotoyose_runtime::TurnApprovals::new(
        registry, "owner",
    )));
    let driver = ClaudeDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let events = collect(driver.run_turn(req).await.unwrap(), None).await;
    success(&events, Some("s"));
    assert!(events.contains(&TurnEvent::TextDelta {
        text: "continuing after denial".into(),
        block: None
    }));
}

#[tokio::test]
async fn overloaded_result_is_rate_limited() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id']}})
read();emit({'type':'result','is_error':True,'subtype':'error_rate_limit','error':'overloaded'})
"#,
    );
    let driver = ClaudeDriver {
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

#[tokio::test]
async fn migrated_subscription_token_is_passed_to_cli() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
assert os.environ['CLAUDE_CODE_OAUTH_TOKEN']=='migrated-token'
assert 'CLAUDE_CONFIG_DIR' not in os.environ
v=read();emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id']}})
read()
emit({'type':'result','is_error':False,'session_id':'s'})
"#,
    );
    let mut req = request();
    req.resolved_secret = Some("migrated-token".into());
    let events = collect(
        ClaudeDriver {
            binary,
            auth: AuthConfig::Subscription {
                config_dir: None,
                home: None,
            },
        }
        .run_turn(req)
        .await
        .unwrap(),
        None,
    )
    .await;
    success(&events, Some("s"));
}

async fn structured_events() -> Vec<TurnEvent> {
    structured_events_with_result(
        "{'type':'result','is_error':False,'session_id':'s','usage':{'input_tokens':2,'output_tokens':3,'cache_read_input_tokens':1},'total_cost_usd':0.01}",
    )
    .await
}

async fn structured_events_with_result(result: &str) -> Vec<TurnEvent> {
    let dir = tempfile::tempdir().unwrap();
    let body = [
        r#"
v=read();emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id']}})
read()
emit({'type':'stream_event','event':{'type':'content_block_start','content_block':{'type':'tool_use','id':'edit','name':'Edit','input':{}}}})
emit({'type':'assistant','message':{'usage':{'input_tokens':10,'cache_read_input_tokens':90,'cache_creation_input_tokens':0},'content':[{'type':'tool_use','id':'edit','name':'Edit','input':{'file_path':'x','old_string':'a','new_string':'b'}}]}})
emit({'type':'user','message':{'content':[{'type':'tool_result','tool_use_id':'edit','content':[{'type':'text','text':'up'},{'type':'text','text':'dated'}]}]}})
emit({'type':'assistant','parent_tool_use_id':'agent','message':{'usage':{'input_tokens':200,'cache_read_input_tokens':0,'cache_creation_input_tokens':0},'content':[]}})
"#,
        "emit(", result, ")\n",
    ].concat();
    let binary = script(dir.path(), &body);
    let driver = ClaudeDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let events = collect(driver.run_turn(request()).await.unwrap(), None).await;
    success(&events, Some("s"));
    events
}

#[tokio::test]
async fn tool_use_input_is_forwarded() {
    let events = structured_events().await;
    let inputs: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::ToolCall { id, input, .. } if id == "edit" => Some(input.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        inputs,
        vec![Some(
            serde_json::json!({"file_path":"x","old_string":"a","new_string":"b"})
        )]
    );
}

#[tokio::test]
async fn edit_result_carries_diff_from_input() {
    let events = structured_events().await;
    let output = events
        .iter()
        .find_map(|event| match event {
            TurnEvent::ToolResult { id, output, .. } if id == "edit" => output.as_ref(),
            _ => None,
        })
        .expect("structured edit output");
    assert_eq!(output.text.as_deref(), Some("updated"));
    assert_eq!(output.diffs.len(), 1);
    assert_eq!(output.diffs[0].path, "x");
    assert_eq!(output.diffs[0].old_text.as_deref(), Some("a"));
    assert_eq!(output.diffs[0].new_text.as_deref(), Some("b"));
}

#[tokio::test]
async fn assistant_message_usage_sets_context_tokens() {
    let events = structured_events().await;
    let usages: Vec<_> = events
        .into_iter()
        .filter(|event| matches!(event, TurnEvent::Usage { .. }))
        .collect();
    assert_eq!(
        usages,
        vec![TurnEvent::Usage {
            prompt_tokens: 2,
            completion_tokens: 3,
            cache_read_tokens: 1,
            cache_write_tokens: 0,
            cost_usd: Some(0.01),
            context_tokens: Some(100),
            context_window: None,
        }]
    );
}

#[tokio::test]
async fn assistant_usage_without_result_usage_emits_no_usage_event() {
    let events =
        structured_events_with_result("{'type':'result','is_error':False,'session_id':'s'}").await;
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::Usage { .. }))
    );
}

#[tokio::test]
async fn content_block_index_is_scoped_to_message_id() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id']}})
read()
def event(e): emit({'type':'stream_event','event':e})
def delta(i,s): event({'type':'content_block_delta','index':i,'delta':{'type':'text_delta','text':s}})
event({'type':'message_start','message':{'id':'m1'}})
delta(0,'First')
delta(0,' sentence.')
emit({'type':'assistant','message':{'id':'m1','content':[{'type':'text','text':'First sentence.'},{'type':'tool_use','id':'tool','name':'Read','input':{}}]}})
event({'type':'message_stop'})
event({'type':'message_start','message':{'id':'m2'}})
delta(0,'Second.')
event({'type':'message_stop'})
emit({'type':'result','is_error':False,'session_id':'s'})
"#,
    );
    let driver = ClaudeDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let events = collect(driver.run_turn(request()).await.unwrap(), None).await;
    let ids: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            TurnEvent::TextDelta { block, .. } => Some(block.as_deref()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, [Some("m1:0"), Some("m1:0"), Some("m2:0")]);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, TurnEvent::ToolCall { .. }))
    );
}

#[tokio::test]
async fn split_assistant_frames_keep_text_block_ids_through_thinking_and_tools() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id']}})
read()
def ev(e): emit({'type':'stream_event','event':e})
def start(id): ev({'type':'message_start','message':{'id':id}})
def assistant(id,block): emit({'type':'assistant','message':{'id':id,'content':[block]}})
def delta(i,kind,key,text): ev({'type':'content_block_delta','index':i,'delta':{'type':kind,key:text}})
start('first')
delta(0,'thinking_delta','thinking','checking')
assistant('first',{'type':'thinking','thinking':'checking'})
delta(1,'text_delta','text','First sentence.')
assistant('first',{'type':'text','text':'First sentence.'})
assistant('first',{'type':'tool_use','id':'read','name':'Read','input':{}})
ev({'type':'message_stop'})
start('second')
delta(0,'text_delta','text','Second sentence.')
assistant('second',{'type':'text','text':'Second sentence.'})
ev({'type':'message_stop'})
emit({'type':'result','session_id':'s','is_error':False})
"#,
    );
    let driver = ClaudeDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let events = collect(driver.run_turn(request()).await.unwrap(), None).await;
    let text: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::TextDelta { text, block } => Some((text.as_str(), block.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(
        text,
        [
            ("First sentence.", Some("first:1")),
            ("Second sentence.", Some("second:0"))
        ]
    );
    assert_eq!(
        text.windows(2)
            .filter(|pair| pair[0].1 != pair[1].1)
            .count(),
        1
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::ToolCall { .. }))
    );
}

#[tokio::test]
async fn late_text_deltas_after_tool_are_not_duplicated_and_suffix_precedes_tool() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id']}})
read()
def ev(e): emit({'type':'stream_event','event':e})
def delta(s): ev({'type':'content_block_delta','index':0,'delta':{'type':'text_delta','text':s}})
ev({'type':'message_start','message':{'id':'m'}})
delta('Here is the ')
delta('then report t')
emit({'type':'assistant','message':{'id':'m','content':[{'type':'text','text':'Here is the then report the result to you.'}]}})
emit({'type':'assistant','message':{'id':'m','content':[{'type':'tool_use','id':'t','name':'Read','input':{}}]}})
emit({'type':'user','message':{'content':[{'type':'tool_result','tool_use_id':'t','content':'ok'}]}})
delta('e re')
delta('sult to you.')
ev({'type':'message_stop'})
emit({'type':'result','session_id':'s','is_error':False})
"#,
    );
    let driver = ClaudeDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let events = collect(driver.run_turn(request()).await.unwrap(), None).await;
    let text: String = events
        .iter()
        .filter_map(|e| match e {
            TurnEvent::TextDelta { text, block } => {
                assert_eq!(block.as_deref(), Some("m:0"));
                Some(text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(text, "Here is the then report the result to you.");
    let kinds: Vec<_> = events
        .iter()
        .map(|e| match e {
            TurnEvent::TextDelta { .. } => "text",
            TurnEvent::ToolCall { .. } => "call",
            TurnEvent::ToolResult { .. } => "result",
            _ => "other",
        })
        .collect();
    let call = kinds.iter().position(|k| *k == "call").unwrap();
    assert_eq!(kinds[..call].iter().filter(|k| **k == "text").count(), 3);
    assert_eq!(kinds[call..].iter().filter(|k| **k == "text").count(), 0);
}

#[tokio::test]
async fn stop_right_after_assistant_text_frame_keeps_full_text() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();emit({'type':'control_response','response':{'subtype':'success','request_id':v['request_id']}})
read()
def ev(e): emit({'type':'stream_event','event':e})
def delta(s): ev({'type':'content_block_delta','index':0,'delta':{'type':'text_delta','text':s}})
ev({'type':'message_start','message':{'id':'m'}})
delta('Here is the ')
delta('then report t')
emit({'type':'assistant','message':{'id':'m','content':[{'type':'text','text':'Here is the then report the result to you.'}]}})
emit({'type':'result','session_id':'s','is_error':False})
"#,
    );
    let driver = ClaudeDriver {
        binary,
        auth: AuthConfig::Subscription {
            config_dir: None,
            home: None,
        },
    };
    let events = collect(driver.run_turn(request()).await.unwrap(), None).await;
    let text: String = events
        .iter()
        .filter_map(|e| match e {
            TurnEvent::TextDelta { text, block } => {
                assert_eq!(block.as_deref(), Some("m:0"));
                Some(text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(text, "Here is the then report the result to you.");
}
