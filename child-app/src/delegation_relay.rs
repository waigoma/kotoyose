//! 実行中の turn からだけ利用できるループバック MCP。
use crate::{frame::Frame, outbox::Outbox};
use anyhow::{Context, Result, ensure};
use axum::{
    Extension, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use kotoyose_domain::{McpServer, delegation::RESERVED_MCP};
use kotoyose_protocol::delegation_relay::*;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    task::JoinHandle,
};

const READ_LIMIT: Duration = Duration::from_secs(5);
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
struct ReadDeadline(tokio::time::Instant);

pub(crate) enum Availability {
    Available,
    Unavailable,
}

impl From<Option<&Listener>> for Availability {
    fn from(listener: Option<&Listener>) -> Self {
        match listener {
            Some(_) => Self::Available,
            None => Self::Unavailable,
        }
    }
}

const WAIT_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);

pub(crate) struct Listener {
    state: Arc<Local>,
    task: JoinHandle<()>,
}

struct Local {
    url: String,
    hosts: [String; 2],
    tokens: Mutex<HashMap<String, Active>>,
    next: AtomicU64,
    capacity: Arc<Semaphore>,
}

#[derive(Clone)]
struct Active {
    link: mpsc::UnboundedSender<Command>,
    ended: watch::Receiver<()>,
}

#[derive(Clone)]
pub(crate) struct Link {
    local: Arc<Local>,
    tx: mpsc::UnboundedSender<Command>,
}

pub(crate) struct Connection {
    pub link: Link,
    rx: mpsc::UnboundedReceiver<Command>,
    pending: HashMap<u64, oneshot::Sender<RelayReply>>,
}

type RelayReply = std::result::Result<RelayResult, StatusCode>;

pub(crate) enum Command {
    Request(RelayRequest, oneshot::Sender<RelayReply>),
    Cancel(u64, OwnedSemaphorePermit),
}

pub(crate) struct Turn {
    local: Arc<Local>,
    token: String,
    _lifetime: watch::Sender<()>,
}

impl Listener {
    pub(crate) async fn start() -> Result<Self> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let state = Arc::new(Local {
            url: format!("http://127.0.0.1:{port}/v1/mcp"),
            hosts: [format!("127.0.0.1:{port}"), format!("localhost:{port}")],
            tokens: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            capacity: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
        });
        let app = Router::new().fallback(handle).with_state(state.clone());
        let task = tokio::spawn(serve(listener, app));
        Ok(Self { state, task })
    }

    pub(crate) fn connect(&self) -> Connection {
        let (tx, rx) = mpsc::unbounded_channel();
        Connection {
            link: Link {
                local: self.state.clone(),
                tx,
            },
            rx,
            pending: HashMap::new(),
        }
    }
}

async fn serve(listener: TcpListener, app: Router) {
    use hyper::server::conn::http1;
    use hyper_util::{
        rt::{TokioIo, TokioTimer},
        service::TowerToHyperService,
    };

    const MAX_CONNECTIONS: usize = MAX_IN_FLIGHT * 2;
    let mut clients = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = clients.join_next(), if !clients.is_empty() => {}
            client = listener.accept(), if clients.len() < MAX_CONNECTIONS => {
                let stream = match client {
                    Ok((stream, _)) => stream,
                    Err(error) => {
                        tracing::warn!(kind = ?error.kind(), "delegation listener accept failed");
                        tokio::time::sleep(ACCEPT_BACKOFF).await;
                        continue;
                    }
                };
                let read_deadline = ReadDeadline(tokio::time::Instant::now() + READ_LIMIT);
                let service = TowerToHyperService::new(app.clone().layer(Extension(read_deadline)));
                clients.spawn(async move {
                    let _ = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(READ_LIMIT)
                        .max_buf_size(16 * 1024)
                        .keep_alive(false)
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Link {
    pub(crate) fn register(&self, payload: &serde_json::Value) -> Result<Option<Turn>> {
        let Some(delegation) = payload.get("delegation") else {
            return Ok(None);
        };
        let token = delegation["token"]
            .as_str()
            .filter(|token| token.starts_with("kyd_"))
            .context("invalid delegation token")?;
        let (lifetime, ended) = watch::channel(());
        let mut tokens = self.local.tokens.lock().unwrap();
        ensure!(!tokens.contains_key(token), "duplicate delegation token");
        tokens.insert(
            token.into(),
            Active {
                link: self.tx.clone(),
                ended,
            },
        );
        Ok(Some(Turn {
            local: self.local.clone(),
            token: token.into(),
            _lifetime: lifetime,
        }))
    }
}

impl Turn {
    pub(crate) fn inject(&self, mcps: &mut BTreeMap<String, McpServer>) {
        mcps.insert(
            RESERVED_MCP.into(),
            McpServer::Http {
                url: self.local.url.clone(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    format!("Bearer {}", self.token),
                )]),
            },
        );
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.local.tokens.lock().unwrap().remove(&self.token);
    }
}

impl Connection {
    pub(crate) async fn next(&mut self) -> Option<Command> {
        self.rx.recv().await
    }

    pub(crate) fn forward(&mut self, command: Command, outbox: &Outbox) {
        match command {
            Command::Request(request, reply) if !reply.is_closed() => {
                let id = request.id;
                let queued = serde_json::to_value(request)
                    .ok()
                    .and_then(|payload| Frame::try_new(0, REQUEST, payload).ok())
                    .is_some_and(|frame| outbox.push(frame));
                if queued {
                    self.pending.insert(id, reply);
                } else {
                    tracing::warn!(id, "delegation relay request could not be queued");
                    let _ = reply.send(Err(StatusCode::SERVICE_UNAVAILABLE));
                }
            }
            Command::Request(..) => {}
            Command::Cancel(id, _permit) => {
                if let Some(reply) = self.pending.remove(&id) {
                    // 要求と cancel は同じキューに入れ、順序を保つ。
                    if !outbox.push(Frame::new(0, CANCEL, serde_json::json!({"id": id}))) {
                        tracing::warn!(id, "delegation relay cancellation could not be queued");
                        let _ = reply.send(Err(StatusCode::SERVICE_UNAVAILABLE));
                    }
                }
            }
        }
    }

    pub(crate) fn reply(&mut self, frame: &Frame) -> Result<()> {
        let reply: RelayResult = frame.payload_as()?;
        if let Some(sender) = self.pending.remove(&reply.id) {
            let _ = sender.send(Ok(reply));
        }
        Ok(())
    }
}

struct CancelOnDrop {
    id: u64,
    pending: Option<(mpsc::UnboundedSender<Command>, OwnedSemaphorePermit)>,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some((link, permit)) = self.pending.take() {
            let _ = link.send(Command::Cancel(self.id, permit));
        }
    }
}

async fn handle(
    State(local): State<Arc<Local>>,
    Extension(ReadDeadline(read_deadline)): Extension<ReadDeadline>,
    request: Request,
) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    if request.headers().contains_key(header::ORIGIN)
        || request.headers().get_all(header::HOST).iter().count() != 1
        || !host.is_some_and(|host| local.hosts.iter().any(|allowed| allowed == host))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.uri().path() != "/v1/mcp" || request.method() != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }
    let active = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .and_then(|token| {
            local
                .tokens
                .lock()
                .unwrap()
                .get(token)
                .cloned()
                .map(|active| (token.to_owned(), active))
        });
    let Some((token, mut active)) = active else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok(permit) = local.capacity.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let outcome = tokio::time::timeout(WAIT_LIMIT, async {
        let body =
            match tokio::time::timeout_at(read_deadline, to_bytes(request.into_body(), MAX_BODY))
                .await
            {
                Ok(Ok(body)) => body,
                Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
                Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
            };
        let id = local.next.fetch_add(1, Ordering::Relaxed);
        let (reply, response) = oneshot::channel();
        let relay = RelayRequest {
            id,
            token,
            body: encode_body(&body),
        };
        if active.link.send(Command::Request(relay, reply)).is_err() {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        let mut cancellation = CancelOnDrop {
            id,
            pending: Some((active.link, permit)),
        };
        let result = response.await;
        if result.is_ok() {
            // 正常応答を受け取った時点で Host の処理は終わっている。
            cancellation.pending = None;
        }
        match result {
            Ok(Ok(reply)) => http_response(reply),
            Ok(Err(status)) => status.into_response(),
            Err(_) => StatusCode::BAD_GATEWAY.into_response(),
        }
    });
    tokio::select! {
        biased;
        _ = active.ended.changed() => StatusCode::UNAUTHORIZED.into_response(),
        result = outcome => result.unwrap_or_else(|_| StatusCode::GATEWAY_TIMEOUT.into_response()),
    }
}

fn http_response(reply: RelayResult) -> Response {
    let (Ok(status), Some(body)) = (StatusCode::from_u16(reply.status), decode_body(&reply.body))
    else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let mut response = Response::builder().status(status);
    if let Some(content_type) = reply.content_type {
        response = response.header(header::CONTENT_TYPE, content_type);
    }
    response
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

#[cfg(test)]
#[path = "delegation_relay_tests.rs"]
mod tests;
