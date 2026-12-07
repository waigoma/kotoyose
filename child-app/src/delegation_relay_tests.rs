use super::*;
use serde_json::json;
use tokio::io::AsyncWriteExt;

const TOKEN: &str = "kyd_fixture";
const TEST_TIMEOUT: Duration = Duration::from_secs(5);

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(TEST_TIMEOUT)
        .build()
        .unwrap()
}

#[tokio::test]
async fn rejects_invalid_routes_and_inactive_tokens() {
    let listener = Listener::start().await.unwrap();
    let mut connection = listener.connect();
    let turn = connection
        .link
        .register(&json!({"delegation":{"token":TOKEN}}))
        .unwrap();
    let client = client();
    let url = &listener.state.url;
    let wrong = url.replace("/v1/mcp", "/wrong");
    for (method, url, token, expected) in [
        (Method::POST, url.as_str(), "unknown", 401),
        (Method::GET, url.as_str(), TOKEN, 404),
        (Method::POST, wrong.as_str(), TOKEN, 404),
    ] {
        assert_eq!(
            client
                .request(method, url)
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .status(),
            expected
        );
    }
    assert_eq!(
        client
            .post(url)
            .bearer_auth(TOKEN)
            .body(vec![0; MAX_BODY + 1])
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    drop(turn);
    assert_eq!(
        client
            .post(url)
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert!(connection.rx.try_recv().is_err());
}

#[tokio::test]
async fn replaces_reserved_mcp_and_forwards_http_response() {
    let listener = Listener::start().await.unwrap();
    let mut connection = listener.connect();
    let turn = connection
        .link
        .register(&json!({"delegation":{"token":TOKEN}}))
        .unwrap()
        .unwrap();
    let mut mcps = BTreeMap::from([(
        RESERVED_MCP.to_owned(),
        McpServer::Http {
            url: "http://example.invalid/".into(),
            headers: BTreeMap::new(),
        },
    )]);
    turn.inject(&mut mcps);
    let McpServer::Http { url, headers } = &mcps[RESERVED_MCP] else {
        panic!("expected HTTP MCP")
    };
    assert_eq!(url, &listener.state.url);
    assert_eq!(headers["Authorization"], format!("Bearer {TOKEN}"));

    let outbox = Outbox::default();
    outbox.enable_data(true);
    let http = client()
        .post(url)
        .bearer_auth(TOKEN)
        .body("test request")
        .send();
    let host = async {
        let command = connection.next().await.unwrap();
        connection.forward(command, &outbox);
        let request = outbox.next().await;
        assert_eq!(request.envelope.kind, REQUEST);
        let request: RelayRequest = request.payload_as().unwrap();
        assert_eq!(request.token, TOKEN);
        assert_eq!(decode_body(&request.body).unwrap(), b"test request");
        connection
            .reply(&Frame::new(
                0,
                RESULT,
                json!(RelayResult {
                    id: request.id,
                    status: 201,
                    body: encode_body(b"reply"),
                    content_type: Some("application/json".into()),
                }),
            ))
            .unwrap();
    };
    let (response, ()) = tokio::time::timeout(TEST_TIMEOUT, async { tokio::join!(http, host) })
        .await
        .unwrap();
    let response = response.unwrap();
    assert_eq!(response.status(), 201);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    assert_eq!(response.text().await.unwrap(), "reply");
    assert!(connection.rx.try_recv().is_err());
}

#[tokio::test]
async fn disconnect_and_turn_end_send_cancel() {
    for cause in ["disconnect", "turn end"] {
        let listener = Listener::start().await.unwrap();
        let mut connection = listener.connect();
        let turn = connection
            .link
            .register(&json!({"delegation":{"token":TOKEN}}))
            .unwrap();
        let url = reqwest::Url::parse(&listener.state.url).unwrap();
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", url.port().unwrap()))
            .await
            .unwrap();
        socket.write_all(format!("POST /v1/mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: 2\r\n\r\n{{}}", listener.state.hosts[1]).as_bytes()).await.unwrap();
        let outbox = Outbox::default();
        outbox.enable_data(true);
        let command = tokio::time::timeout(TEST_TIMEOUT, connection.next())
            .await
            .unwrap()
            .unwrap();
        connection.forward(command, &outbox);
        let request: RelayRequest = outbox.next().await.payload_as().unwrap();
        match cause {
            "disconnect" => drop(socket),
            _ => drop(turn),
        }
        let command = tokio::time::timeout(TEST_TIMEOUT, connection.next())
            .await
            .unwrap()
            .unwrap();
        connection.forward(command, &outbox);
        let cancel = outbox.next().await;
        assert_eq!(cancel.envelope.kind, CANCEL);
        assert_eq!(cancel.payload_as::<RelayCancel>().unwrap().id, request.id);
    }
}

#[tokio::test]
async fn queue_saturation_is_reported_per_request() {
    let listener = Listener::start().await.unwrap();
    let mut connection = listener.connect();
    let _turn = connection
        .link
        .register(&json!({"delegation":{"token":TOKEN}}))
        .unwrap();
    let outbox = Outbox::default();
    // relay は同一レーンを使う。データを読み出さずレーンの上限まで詰める。
    while outbox.push(Frame::new(0, "fixture", json!({}))) {}
    let http = client()
        .post(&listener.state.url)
        .bearer_auth(TOKEN)
        .body("{}")
        .send();
    let forward = async {
        let command = connection.next().await.unwrap();
        connection.forward(command, &outbox);
    };
    let (response, ()) = tokio::join!(http, forward);
    assert_eq!(response.unwrap().status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(connection.pending.is_empty());

    let (reply, response) = oneshot::channel();
    connection.pending.insert(17, reply);
    let permit = listener.state.capacity.clone().try_acquire_owned().unwrap();
    connection.forward(Command::Cancel(17, permit), &outbox);
    assert!(matches!(
        response.await.unwrap(),
        Err(StatusCode::SERVICE_UNAVAILABLE)
    ));
    assert!(connection.pending.is_empty());
}

#[tokio::test]
async fn origin_and_nonlocal_host_are_rejected_before_body() {
    let listener = Listener::start().await.unwrap();
    let mut connection = listener.connect();
    let _turn = connection
        .link
        .register(&json!({"delegation":{"token":TOKEN}}))
        .unwrap();
    for (header, value) in [
        (header::HOST, "example.invalid"),
        (header::ORIGIN, "http://localhost"),
    ] {
        let response = client()
            .post(&listener.state.url)
            .bearer_auth(TOKEN)
            .header(header, value)
            .body(vec![0; MAX_BODY + 1])
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
    }
    assert!(connection.rx.try_recv().is_err());
    let response = client()
        .post(&listener.state.url)
        .header(header::HOST, &listener.state.hosts[1])
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
}

#[tokio::test]
async fn idle_socket_releases_its_listener_slot() {
    use tokio::io::AsyncReadExt;
    let listener = Listener::start().await.unwrap();
    let mut sockets = Vec::new();
    for _ in 0..(MAX_IN_FLIGHT * 2) {
        sockets.push(
            tokio::net::TcpStream::connect(&listener.state.hosts[0])
                .await
                .unwrap(),
        );
    }
    let read = tokio::time::timeout(
        READ_LIMIT + Duration::from_secs(1),
        sockets[0].read(&mut [0; 256]),
    )
    .await;
    assert!(
        read.is_ok(),
        "the listener did not close the idle connection"
    );
    let response = client().post(&listener.state.url).send().await.unwrap();
    assert_eq!(response.status(), 401);
}
