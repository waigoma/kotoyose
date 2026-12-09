#![cfg(unix)]
mod common;
use common::*;
use futures_util::StreamExt;
use kotoyose_runtime::{AcpDriver, AgentDriver, TurnEvent};
#[tokio::test]
async fn timeout_sends_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("cancelled");
    let binary = script(
        dir.path(),
        &format!(
            r#"
v=read();reply(v,{{'protocolVersion':1}})
v=read();reply(v,{{'sessionId':'s','models':{{'currentModelId':'test-model','availableModels':[{{'modelId':'test-model'}}]}}}})
v=read();assert v['method']=='session/prompt'
v=read()
if v['method']=='session/cancel': open({marker:?},'w').write('cancelled')
"#,
            marker = marker.to_str().unwrap()
        ),
    );
    let mut req = request();
    req.timeout_seconds = 1;
    let events = collect(
        AcpDriver::new(vec![binary]).run_turn(req).await.unwrap(),
        None,
    )
    .await;
    assert!(matches!(events.last(),Some(TurnEvent::Error{code,..}) if code=="timeout"));
    // cancel の書き込みが child に届く猶予を確保する。
    assert!(marker.exists());
}
#[tokio::test]
async fn dropping_stream_cancels_turn() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("cancelled");
    let binary = script(
        dir.path(),
        &format!(
            r#"
v=read();reply(v,{{'protocolVersion':1}})
v=read();reply(v,{{'sessionId':'s','models':{{'currentModelId':'test-model','availableModels':[{{'modelId':'test-model'}}]}}}})
v=read()
emit({{'jsonrpc':'2.0','method':'session/update','params':{{'sessionId':'s','update':{{'sessionUpdate':'agent_message_chunk','content':{{'text':'ready'}}}}}}}})
v=read()
if v['method']=='session/cancel': open({marker:?},'w').write('cancelled')
"#,
            marker = marker.to_str().unwrap()
        ),
    );
    let mut stream = AcpDriver::new(vec![binary])
        .run_turn(request())
        .await
        .unwrap();
    assert!(matches!(
        stream.next().await,
        Some(TurnEvent::TextDelta { .. })
    ));
    drop(stream);
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !marker.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
#[test]
fn cwd_real_path_containment() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("escape")).unwrap();
    assert!(
        kotoyose_runtime::isolation::validate_cwd(
            &dir.path().join("escape"),
            &[dir.path().to_owned()]
        )
        .is_err()
    );
    assert!(
        kotoyose_runtime::isolation::validate_cwd(dir.path(), &[dir.path().to_owned()]).is_ok()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn descendants_are_stopped_after_parent_exits() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("pid");
    let binary = script(
        dir.path(),
        &format!(
            r#"
import subprocess
child=subprocess.Popen([sys.executable,'-c','import time; time.sleep(60)'])
open({pidfile:?},'w').write(str(child.pid))
v=read();reply(v,{{'protocolVersion':1}})
v=read();reply(v,{{'sessionId':'s','models':{{'currentModelId':'test-model','availableModels':[{{'modelId':'test-model'}}]}}}})
v=read();reply(v,{{'stopReason':'end_turn'}})
"#,
            pidfile = pidfile.to_str().unwrap()
        ),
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
    let pid = std::fs::read_to_string(pidfile).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
            if stat.is_err() || stat.unwrap().split_whitespace().nth(2) == Some("Z") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn turn_without_approval_still_times_out() {
    use kotoyose_runtime::{RuntimeError, drivers::run_with_turn_deadline};
    use std::time::Duration;

    tokio::time::pause();
    let timeout = Duration::from_secs(1);
    let start = tokio::time::Instant::now();
    assert!(matches!(
        run_with_turn_deadline(std::future::pending::<()>(), timeout, None).await,
        Err(RuntimeError::ExecutionLimit { limit_seconds: 1 })
    ));
    assert!((timeout..=timeout + Duration::from_millis(1)).contains(&start.elapsed()));
}
