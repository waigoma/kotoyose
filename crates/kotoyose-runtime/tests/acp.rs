#![cfg(unix)]
mod common;
use common::*;
use kotoyose_runtime::{AcpDriver, AgentDriver, TurnEvent};

#[tokio::test]
async fn auth_retry_model_name_stream_and_client_approval() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
assert os.environ['NO_OPEN_BROWSER']=='1'
v=read();assert v['method']=='initialize' and v['params']['protocolVersion']==1
reply(v,{'protocolVersion':1,'authMethods':[{'id':'cursor_login'}]})
v=read();assert v['method']=='session/new'
emit({'jsonrpc':'2.0','id':v['id'],'error':{'code':-32000,'message':'auth'}})
v=read();assert v['method']=='authenticate' and v['params']=={'methodId':'cursor_login'};reply(v,{})
v=read();assert v['method']=='session/new';reply(v,{'sessionId':'acp-session','models':{'availableModels':[{'modelId':'actual','name':'Test-Model'}]}})
v=read();assert v['method']=='session/set_model' and v['params']['modelId']=='actual';reply(v,{})
v=read();assert v['method']=='session/prompt';prompt_id=v['id']
for update in [{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'hello'}},{'sessionUpdate':'agent_thought_chunk','content':{'type':'text','text':'thinking'}},{'sessionUpdate':'tool_call','toolCallId':'tool','title':'Read','kind':'read','status':'pending'}]:
 emit({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'acp-session','update':update}})
emit({'jsonrpc':'2.0','id':'permission','method':'session/request_permission','params':{'sessionId':'acp-session','toolCall':{'toolCallId':'tool','title':'Read','kind':'read'},'options':[{'optionId':'yes','kind':'allow_once'},{'optionId':'no','kind':'reject_once'}]}})
v=read();assert v['id']=='permission' and v['result']=={'outcome':{'outcome':'selected','optionId':'yes'}}
emit({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'acp-session','update':{'sessionUpdate':'tool_call_update','toolCallId':'tool','status':'completed','content':[]}}})
emit({'jsonrpc':'2.0','id':prompt_id,'result':{'stopReason':'end_turn'}})
"#,
    );
    let mut req = request();
    let registry = approvals(&mut req);
    let events = collect(
        AcpDriver::new(vec![binary]).run_turn(req).await.unwrap(),
        Some(&registry),
    )
    .await;
    success(&events, Some("acp-session"));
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
    assert!(
        events
            .iter()
            .any(|e| matches!(e, TurnEvent::ThinkingDelta { .. }))
    );
}
#[tokio::test]
async fn resume_config_option_and_entrypoint_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
assert sys.argv[1:]==['index.js']
v=read();reply(v,{'protocolVersion':1,'agentCapabilities':{'loadSession':True}})
v=read();assert v['method']=='session/load' and v['params']['sessionId']=='saved';reply(v,{'configOptions':[{'id':'model','category':'model','type':'select','options':[{'value':'id','name':'TEST-MODEL'}]}]})
v=read();assert v['method']=='session/set_config_option' and v['params']['value']=='id';reply(v,{'configOptions':[{'id':'model','currentValue':'id'}]})
v=read();reply(v,{'stopReason':'end_turn'})
"#,
    );
    let mut req = request();
    req.resume_session_id = Some("saved".into());
    let events = collect(
        AcpDriver::new(vec![binary, "index.js".into()])
            .run_turn(req)
            .await
            .unwrap(),
        None,
    )
    .await;
    success(&events, Some("saved"));
}
#[tokio::test]
async fn unknown_model_is_error() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        "v=read();reply(v,{'protocolVersion':1})\nv=read();reply(v,{'sessionId':'id','models':{'availableModels':[]}})\nv=read()\n",
    );
    let events = collect(
        AcpDriver::new(vec![binary])
            .run_turn(request())
            .await
            .unwrap(),
        None,
    )
    .await;
    assert!(matches!(events.last(),Some(TurnEvent::Error{code,..}) if code=="unsupported_model"));
}

#[tokio::test]
async fn set_model_fallback_and_thought_level_selection() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();reply(v,{'protocolVersion':1})
v=read();reply(v,{'sessionId':'s','configOptions':[{'id':'model','type':'select','options':[{'value':'base','name':'Base'}]},{'id':'thought','type':'select','category':'thought_level','options':[{'value':'high','name':'High'}]}]})
v=read();assert v['method']=='session/set_config_option' and v['params']['value']=='base';reply(v,{'configOptions':[{'id':'model','currentValue':'base'},{'id':'thought','currentValue':'low'}]})
v=read();assert v['method']=='session/set_config_option' and v['params']['value']=='high';reply(v,{'configOptions':[{'id':'model','currentValue':'base'},{'id':'thought','currentValue':'high'}]})
v=read();reply(v,{'stopReason':'end_turn'})
"#,
    );
    let mut req = request();
    req.model = "base-high".into();
    success(
        &collect(
            AcpDriver::new(vec![binary]).run_turn(req).await.unwrap(),
            None,
        )
        .await,
        Some("s"),
    );
    let binary = script(
        dir.path(),
        r#"
v=read();reply(v,{'protocolVersion':1})
v=read();reply(v,{'sessionId':'s','models':{'availableModels':[{'modelId':'test-model'}]},'configOptions':[{'id':'model','type':'select','options':[{'value':'test-model'}]}]})
v=read();assert v['method']=='session/set_model';emit({'jsonrpc':'2.0','id':v['id'],'error':{'code':-32601,'message':'missing'}})
v=read();assert v['method']=='session/set_config_option';reply(v,{'configOptions':[{'id':'model','currentValue':'test-model'}]})
v=read();reply(v,{'stopReason':'end_turn'})
"#,
    );
    success(
        &collect(
            AcpDriver::new(vec![binary])
                .run_turn(request())
                .await
                .unwrap(),
            None,
        )
        .await,
        Some("s"),
    );
}

#[tokio::test]
async fn quota_rpc_failure_is_retryable() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();emit({'jsonrpc':'2.0','id':v['id'],'error':{'code':-32001,'message':'RESOURCE_EXHAUSTED quota exceeded'}})
"#,
    );
    let events = collect(
        AcpDriver::new(vec![binary])
            .run_turn(request())
            .await
            .unwrap(),
        None,
    )
    .await;
    assert!(
        matches!(events.last(), Some(TurnEvent::Error { code, retryable: true, .. }) if code == "rate_limited")
    );
}

async fn acp_updates(updates: serde_json::Value, result: serde_json::Value) -> Vec<TurnEvent> {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        &format!(
            r#"
v=read();reply(v,{{'protocolVersion':1}})
v=read();reply(v,{{'sessionId':'s','models':{{'currentModelId':'test-model','availableModels':[{{'modelId':'test-model'}}]}}}})
v=read();assert v['method']=='session/prompt'
for update in json.loads({updates:?}):
 emit({{'jsonrpc':'2.0','method':'session/update','params':{{'sessionId':'s','update':update}}}})
reply(v,json.loads({result:?}))
"#,
            updates = updates.to_string(),
            result = result.to_string(),
        ),
    );
    let events = collect(
        AcpDriver::new(vec![binary])
            .run_turn(request())
            .await
            .unwrap(),
        None,
    )
    .await;
    success(&events, Some("s"));
    events
}

use serde_json::json;

#[tokio::test]
async fn acp_tool_call_raw_input_forwarded() {
    let input = json!({"path":"file.txt"});
    let events = acp_updates(
        json!([
            {"sessionUpdate":"tool_call","toolCallId":"t","rawInput":input}
        ]),
        json!({"stopReason":"end_turn"}),
    )
    .await;
    assert!(
        events.iter().any(
            |e| matches!(e, TurnEvent::ToolCall { input: Some(value), .. } if value == &input)
        )
    );
}

#[tokio::test]
async fn acp_diff_content_becomes_file_diff() {
    let content = json!([
        {"type":"content","content":{"type":"text","text":"first"}},
        {"type":"diff","path":"file.txt","oldText":"old","newText":"new"},
        {"type":"content","content":{"type":"text","text":"second"}}
    ]);
    let events = acp_updates(json!([
        {"sessionUpdate":"tool_call_update","toolCallId":"ok","status":"completed","content":content,"rawOutput":"ignored"},
        {"sessionUpdate":"tool_call_update","toolCallId":"err","status":"failed","content":[content[1]],"rawOutput":{"reason":"failure"}}
    ]), json!({"stopReason":"end_turn"})).await;
    assert!(events.iter().any(|e| matches!(e, TurnEvent::ToolResult { id, is_error: false, output: Some(output), .. }
        if id == "ok" && output.text.as_deref() == Some("first\nsecond")
            && matches!(output.diffs.as_slice(), [diff] if diff.path == "file.txt"
                && diff.old_text.as_deref() == Some("old") && diff.new_text.as_deref() == Some("new")))));
    assert!(events.iter().any(|e| matches!(e, TurnEvent::ToolResult { id, is_error: true, output: Some(output), .. }
        if id == "err" && output.diffs.is_empty() && output.text.as_deref() == Some(r#"{"reason":"failure"}"#))));
}

#[tokio::test]
async fn acp_nonterminal_update_emits_no_result() {
    let events = acp_updates(
        json!([
            {"sessionUpdate":"tool_call_update","toolCallId":"t","status":"pending"},
            {"sessionUpdate":"tool_call_update","toolCallId":"t","status":"in_progress"},
            {"sessionUpdate":"tool_call_update","toolCallId":"t"}
        ]),
        json!({"stopReason":"end_turn"}),
    )
    .await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TurnEvent::ToolResult { .. }))
    );
}

#[tokio::test]
async fn acp_usage_update_sets_context_fields() {
    let updates = json!([
        {"sessionUpdate":"usage_update","used":3,"size":100},
        {"sessionUpdate":"usage_update","used":19,"size":200}
    ]);
    let events = acp_updates(
        updates.clone(),
        json!({"stopReason":"end_turn","usage":{"inputTokens":12,"outputTokens":7}}),
    )
    .await;
    assert!(matches!(
        events.as_slice(),
        [
            TurnEvent::Usage {
                prompt_tokens: 12,
                completion_tokens: 7,
                context_tokens: Some(19),
                context_window: Some(200),
                ..
            },
            TurnEvent::Done { .. }
        ]
    ));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, TurnEvent::Usage { .. }))
            .count(),
        1
    );
    let events = acp_updates(updates, json!({"stopReason":"end_turn"})).await;
    assert!(!events.iter().any(|e| matches!(e, TurnEvent::Usage { .. })));
}

#[tokio::test]
async fn discovery_reads_models_and_thought_levels_without_a_prompt_and_stops_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("extra-request");
    let pid_file = dir.path().join("pid");
    let binary = script(
        dir.path(),
        &format!(
            r#"
open({pid:?},'w').write(str(os.getpid()))
assert os.path.isdir(os.getcwd())
v=read();assert v['method']=='initialize';reply(v,{{'protocolVersion':1,'authMethods':[{{'id':'cursor_login'}}]}})
v=read();assert v['method']=='session/new' and v['params']['mcpServers']==[]
assert os.path.isabs(v['params']['cwd']) and os.listdir(v['params']['cwd'])==[]
reply(v,{{'sessionId':'s','models':{{'availableModels':[{{'modelId':'m1','name':'Model One'}}]}},'configOptions':[{{'id':'thought','type':'select','category':'thought_level','currentValue':'low','options':[{{'value':'low','name':'Low'}},{{'value':'high','name':'High'}}]}}]}})
if sys.stdin.readline(): open({marker:?},'w').write('x')
import time;time.sleep(60)
"#,
            pid = pid_file.to_string_lossy(),
            marker = marker.to_string_lossy()
        ),
    );
    let catalog = AcpDriver::new(vec![binary]).discover(false).await.unwrap();
    assert_eq!(catalog.models.len(), 1);
    assert_eq!(catalog.models[0].id, "m1");
    assert_eq!(catalog.models[0].label, "Model One");
    let levels: Vec<_> = catalog
        .thought_levels
        .iter()
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(levels, ["low", "high"]);
    assert!(
        !marker.exists(),
        "discovery must not send anything after session/new"
    );
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut gone = false;
    for _ in 0..50 {
        // SAFETY: signal 0 only probes for existence.
        if unsafe { libc::kill(pid, 0) } != 0 {
            gone = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(gone, "agent process must be terminated");
}

#[tokio::test]
async fn discovery_times_out_on_a_silent_agent_and_authenticates_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let silent = script(dir.path(), "import time;time.sleep(60)\n");
    let started = std::time::Instant::now();
    let error = AcpDriver::new(vec![silent])
        .discover_within(false, std::time::Duration::from_millis(300))
        .await
        .unwrap_err();
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert!(error.to_string().contains("timed out"), "{error}");

    let auth = script(
        dir.path(),
        r#"
v=read();reply(v,{'protocolVersion':1,'authMethods':[{'id':'cursor_login'}]})
v=read();emit({'jsonrpc':'2.0','id':v['id'],'error':{'code':-32000,'message':'auth'}})
v=read();assert v['method']=='authenticate';reply(v,{})
v=read();assert v['method']=='session/new';reply(v,{'sessionId':'s','models':{'availableModels':[{'modelId':'m','name':'M'}]}})
"#,
    );
    let catalog = AcpDriver::new(vec![auth]).discover(false).await.unwrap();
    assert_eq!(catalog.models[0].id, "m");
    assert!(catalog.thought_levels.is_empty());
}

#[tokio::test]
async fn effort_selects_the_thought_level_when_the_agent_offers_it() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();reply(v,{'protocolVersion':1})
v=read();reply(v,{'sessionId':'s','models':{'availableModels':[{'modelId':'test-model','name':'T'}],'currentModelId':'test-model'},'configOptions':[{'id':'thought','type':'select','category':'thought_level','currentValue':'low','options':[{'value':'low','name':'Low'},{'value':'high','name':'High'}]}]})
v=read();assert v['method']=='session/set_config_option' and v['params']['configId']=='thought' and v['params']['value']=='high';reply(v,{'configOptions':[{'id':'thought','currentValue':'high'}]})
v=read();assert v['method']=='session/prompt';reply(v,{'stopReason':'end_turn'})
"#,
    );
    let mut req = request();
    req.reasoning_effort = Some("high".into());
    success(
        &collect(
            AcpDriver::new(vec![binary]).run_turn(req).await.unwrap(),
            None,
        )
        .await,
        Some("s"),
    );
}

/// 旧来の alias や client の要求が持つ effort は、agent が受け付けなくても turn を失敗させない。
#[tokio::test]
async fn effort_the_agent_does_not_offer_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let agents = [
        // thought_level の select が無い。
        "{'sessionId':'s','models':{'availableModels':[{'modelId':'test-model','name':'T'}],'currentModelId':'test-model'}}",
        // select はあるが、その値が無い。
        "{'sessionId':'s','models':{'availableModels':[{'modelId':'test-model','name':'T'}],'currentModelId':'test-model'},'configOptions':[{'id':'thought','type':'select','category':'thought_level','currentValue':'low','options':[{'value':'low','name':'Low'}]}]}",
    ];
    for session in agents {
        let binary = script(
            dir.path(),
            &format!(
                "v=read();reply(v,{{'protocolVersion':1}})\nv=read();reply(v,{session})\nv=read();assert v['method']=='session/prompt';reply(v,{{'stopReason':'end_turn'}})\n"
            ),
        );
        let mut req = request();
        req.reasoning_effort = Some("high".into());
        success(
            &collect(
                AcpDriver::new(vec![binary]).run_turn(req).await.unwrap(),
                None,
            )
            .await,
            Some("s"),
        );
    }
}

#[tokio::test]
async fn effort_is_skipped_when_the_model_id_already_carries_it() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();reply(v,{'protocolVersion':1})
v=read();reply(v,{'sessionId':'s','models':{'availableModels':[{'modelId':'m-high','name':'M'}],'currentModelId':'m-high'},'configOptions':[{'id':'thought','type':'select','category':'thought_level','currentValue':'low','options':[{'value':'low','name':'Low'},{'value':'high','name':'High'}]}]})
v=read();assert v['method']=='session/prompt';reply(v,{'stopReason':'end_turn'})
"#,
    );
    let mut req = request();
    req.model = "m-high".into();
    req.reasoning_effort = Some("high".into());
    success(
        &collect(
            AcpDriver::new(vec![binary]).run_turn(req).await.unwrap(),
            None,
        )
        .await,
        Some("s"),
    );
}

#[tokio::test]
async fn resumed_session_applies_effort_best_effort() {
    let dir = tempfile::tempdir().unwrap();
    let binary = script(
        dir.path(),
        r#"
v=read();reply(v,{'protocolVersion':1,'agentCapabilities':{'loadSession':True}})
v=read();assert v['method']=='session/load';reply(v,{'models':{'availableModels':[{'modelId':'test-model','name':'T'}],'currentModelId':'test-model'},'configOptions':[{'id':'thought','type':'select','category':'thought_level','currentValue':'low','options':[{'value':'low','name':'Low'},{'value':'high','name':'High'}]}]})
v=read();assert v['method']=='session/set_config_option' and v['params']['value']=='high';reply(v,{'configOptions':[{'id':'thought','currentValue':'high'}]})
v=read();assert v['method']=='session/prompt';reply(v,{'stopReason':'end_turn'})
"#,
    );
    let mut req = request();
    req.resume_session_id = Some("saved".into());
    req.reasoning_effort = Some("high".into());
    success(
        &collect(
            AcpDriver::new(vec![binary.clone()])
                .run_turn(req)
                .await
                .unwrap(),
            None,
        )
        .await,
        Some("saved"),
    );
    let mut req = request();
    req.resume_session_id = Some("saved".into());
    req.reasoning_effort = Some("ultra".into());
    // 未知の effort でも再開した turn は失敗しない (スクリプトは set_config を期待するので別の agent で確かめる)。
    let quiet = script(
        dir.path(),
        r#"
v=read();reply(v,{'protocolVersion':1,'agentCapabilities':{'loadSession':True}})
v=read();reply(v,{'models':{'availableModels':[{'modelId':'test-model','name':'T'}],'currentModelId':'test-model'}})
v=read();assert v['method']=='session/prompt';reply(v,{'stopReason':'end_turn'})
"#,
    );
    success(
        &collect(
            AcpDriver::new(vec![quiet]).run_turn(req).await.unwrap(),
            None,
        )
        .await,
        Some("saved"),
    );
}
