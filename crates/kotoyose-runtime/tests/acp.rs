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
