mod common;
use common::*;
use kotoyose_domain::AuthConfig;
use kotoyose_runtime::{AgentDriver, OpenAiDriver, RuntimeError, TurnEvent};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

async fn server(
    status: u16,
    expected_key: Option<&str>,
    body: &str,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let key = expected_key.map(str::to_owned);
    let body = body.to_owned();
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buf = [0; 1024];
        let header_end = loop {
            let n = socket.read(&mut buf).await.unwrap();
            assert!(n > 0);
            request.extend_from_slice(&buf[..n]);
            if let Some(i) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
        };
        let headers = String::from_utf8(request[..header_end].to_vec())
            .unwrap()
            .to_ascii_lowercase();
        assert!(headers.starts_with("post /v1/chat/completions "));
        match key {
            Some(key) => {
                assert!(headers.contains(&format!("authorization: bearer {}", key.to_lowercase())))
            }
            None => assert!(!headers.contains("authorization:")),
        }
        let length: usize = headers
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        while request.len() < header_end + length {
            let n = socket.read(&mut buf).await.unwrap();
            assert!(n > 0);
            request.extend_from_slice(&buf[..n]);
        }
        let v: serde_json::Value = serde_json::from_slice(&request[header_end..]).unwrap();
        assert_eq!(v["stream"], true);
        assert_eq!(v["model"], "test-model");
        socket.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).as_bytes()).await.unwrap();
        // UTF-8 と data 行がネットワーク境界を跨ぐケース。
        for chunk in body.as_bytes().chunks(7) {
            socket.write_all(chunk).await.unwrap();
            tokio::task::yield_now().await;
        }
    });
    (format!("http://{addr}/v1"), task)
}
#[tokio::test]
async fn bearer_stream_and_usage() {
    let (url,task)=server(200,Some("secret"),"data: {\"choices\":[{\"delta\":{\"content\":\"日本語\"}}]}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\" world\"},\"finish_reason\":\"length\"}]}\n\ndata: {\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":4}}\n\ndata: [DONE]\n\n").await;
    let mut req = request();
    req.resolved_secret = Some("secret".into());
    let driver = OpenAiDriver::new(AuthConfig::ApiKey {
        secret: None,
        env: None,
        base_url: Some(url),
    });
    let events = collect(driver.run_turn(req).await.unwrap(), None).await;
    success(&events, None);
    assert!(events.contains(&TurnEvent::TextDelta {
        text: "日本語".into(),
        block: None
    }));
    assert!(events.iter().any(|e| matches!(
        e,
        TurnEvent::Usage {
            prompt_tokens: 3,
            input_includes_cache: true,
            cache_read_unknown: true,
            completion_tokens: 4,
            context_tokens: None,
            context_window: None,
            ..
        }
    )));
    assert!(
        events
            .iter()
            .any(|e| matches!(e,TurnEvent::Done{finish_reason,..} if finish_reason=="length"))
    );
    task.await.unwrap();
}
#[tokio::test]
async fn local_without_key_and_stream_error() {
    let (url, task) = server(
        200,
        None,
        "data: {\"error\":{\"message\":\"private provider error\"}}\n\n",
    )
    .await;
    let driver = OpenAiDriver::new(AuthConfig::LocalLlm { base_url: url });
    let events = collect(driver.run_turn(request()).await.unwrap(), None).await;
    assert!(matches!(events.last(), Some(TurnEvent::Error { .. })));
    task.await.unwrap();
}
#[tokio::test]
async fn http_status_is_typed() {
    for (status, code) in [(401, "auth"), (429, "capacity"), (500, "provider")] {
        let (url, task) = server(status, None, "").await;
        let result = OpenAiDriver::new(AuthConfig::LocalLlm { base_url: url })
            .run_turn(request())
            .await;
        assert!(matches!(
            (&result, code),
            (Err(RuntimeError::AuthenticationFailed), "auth")
                | (Err(RuntimeError::RateLimited { .. }), "capacity")
                | (Err(RuntimeError::ProviderError(_)), "provider")
        ));
        task.await.unwrap();
    }
}
#[tokio::test]
async fn incomplete_stream_is_error() {
    let (url, task) = server(200, None, "data: {\"choices\":[]}\n\n").await;
    let events = collect(
        OpenAiDriver::new(AuthConfig::LocalLlm { base_url: url })
            .run_turn(request())
            .await
            .unwrap(),
        None,
    )
    .await;
    assert!(matches!(events.last(),Some(TurnEvent::Error{code,..}) if code=="protocol_error"));
    task.await.unwrap();
}
