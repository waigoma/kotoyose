//! v1 Child の TLS + JSON text WebSocket transport。
use crate::{
    AppState,
    child_hub::provider_catalog,
    child_registry::{ChildRegistry, atomic_write},
};
use anyhow::{Context, Result, ensure};
use futures_util::{SinkExt, StreamExt};
use kotoyose_protocol::{Frame, decode_frame, encode_frame};
use rustls::{
    DigitallySignedStruct, DistinguishedName, SignatureScheme,
    client::danger::HandshakeSignatureValid,
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, UnixTime, pem::PemObject},
    server::danger::{ClientCertVerified, ClientCertVerifier},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinSet,
};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::WebSocketConfig},
};

type Socket = WebSocketStream<tokio_rustls::server::TlsStream<TcpStream>>;
const PROTOCOL_VERSION: u64 = 2;
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT: Duration = Duration::from_secs(15);

#[derive(Debug)]
struct OptionalClientCert(WebPkiSupportedAlgorithms);
impl ClientCertVerifier for OptionalClientCert {
    fn client_auth_mandatory(&self) -> bool {
        false
    }
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        let (rest, _) = x509_parser::parse_x509_certificate(cert.as_ref()).map_err(|_| {
            rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding)
        })?;
        if !rest.is_empty() {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        }
        // 登録前の証明書も受け入れる。秘密鍵の所持は下記の TLS 署名検証で確認し、
        // 登録・失効の認可は WebSocket の最初のフレームで行う。
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, signature, &self.0)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, signature, &self.0)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

/// 環境変数を優先し、v1 と同じ Child 保存先を返す。
pub fn child_home() -> PathBuf {
    std::env::var_os("KOTOYOSE_CHILD_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local/share/kotoyose/child")
        })
}

fn identity(home: &Path) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    std::fs::create_dir_all(home)?;
    let cert_path = home.join("host-cert.pem");
    let key_path = home.join("host-key.pem");
    // 片方だけ消えた場合は既存の pin を黙って置換しない。
    if !cert_path.exists() && !key_path.exists() {
        let generated =
            rcgen::generate_simple_self_signed(vec!["kotoyose-host".into(), "localhost".into()])?;
        atomic_write(&key_path, generated.signing_key.serialize_pem().as_bytes())?;
        atomic_write(&cert_path, generated.cert.pem().as_bytes())?;
    }
    let certs =
        CertificateDer::pem_file_iter(&cert_path)?.collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(!certs.is_empty(), "host certificate is empty");
    let key = PrivateKeyDer::from_pem_file(key_path)?;
    Ok((certs, key))
}

/// Host identity と永続レジストリを初期化する。既に付いていれば同じ共有実体を使う。
/// 読み込み・証明書設定の失敗は起動元へ返す。
pub fn initialize(home: &Path, state: &AppState) -> Result<Arc<ChildRegistry>> {
    let mut slot = state.child_registry.write().expect("child registry slot");
    if let Some(registry) = slot.as_ref() {
        return Ok(registry.clone());
    }
    let (certs, _) = identity(home)?;
    let registry = Arc::new(ChildRegistry::open(
        home.to_path_buf(),
        hex::encode(Sha256::digest(certs[0].as_ref())),
    )?);
    *slot = Some(registry.clone());
    Ok(registry)
}

/// 指定アドレスで v1 mTLS WebSocket を受ける。shutdown 時は接続を停止し、
/// 各接続を ChildHub から解除する。起動・accept 失敗は呼び出し元へ返す。
pub async fn serve(
    bind: &str,
    port: u16,
    child_home: PathBuf,
    state: Arc<AppState>,
    shutdown: impl Future<Output = ()> + Send,
) -> Result<()> {
    let registry = initialize(&child_home, &state)?;
    let (certs, key) = identity(&child_home)?;
    let provider = rustls::crypto::ring::default_provider();
    let verifier = OptionalClientCert(provider.signature_verification_algorithms);
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()?
        .with_client_cert_verifier(Arc::new(verifier))
        .with_single_cert(certs, key)?;
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind((bind, port)).await?;
    tracing::info!(address = %listener.local_addr()?, "Child mTLS WebSocket listening");
    let mut connections = JoinSet::new();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            Some(result) = connections.join_next(), if !connections.is_empty() => {
                if let Err(error) = result { tracing::warn!(%error, "Child task failed"); }
            }
            accepted = listener.accept() => {
                let (tcp, _) = accepted?;
                let acceptor = acceptor.clone();
                let state = state.clone();
                let registry = registry.clone();
                connections.spawn(async move {
                    if let Err(error) = connection(tcp, acceptor, state, registry).await {
                        tracing::warn!(%error, "Child connection closed");
                    }
                });
            }
        }
    }
    connections.abort_all();
    while connections.join_next().await.is_some() {}
    Ok(())
}

async fn send(ws: &mut Socket, stream: u64, kind: &str, payload: &Value) -> Result<()> {
    // 共有 codec の長さ接頭辞は IPC 用。v1 WebSocket は JSON text のみ送る。
    let encoded = encode_frame(stream, kind, payload)?;
    let text = std::str::from_utf8(&encoded[4..])?.to_owned();
    tokio::time::timeout(OPEN_TIMEOUT, ws.send(Message::Text(text.into()))).await??;
    Ok(())
}

async fn receive(ws: &mut Socket) -> Result<Frame> {
    loop {
        match ws.next().await.context("Child disconnected")?? {
            Message::Text(text) => {
                let mut bytes = Vec::with_capacity(text.len() + 4);
                bytes.extend_from_slice(&u32::try_from(text.len())?.to_be_bytes());
                bytes.extend_from_slice(text.as_bytes());
                return Ok(decode_frame(&bytes)?);
            }
            Message::Ping(bytes) => ws.send(Message::Pong(bytes)).await?,
            Message::Pong(_) => {}
            _ => anyhow::bail!("expected text Child frame"),
        }
    }
}

struct Registration {
    state: Arc<AppState>,
    name: String,
    id: String,
}
impl Drop for Registration {
    fn drop(&mut self) {
        self.state.child_hub.disconnect(&self.name, &self.id);
    }
}

async fn connection(
    tcp: TcpStream,
    acceptor: TlsAcceptor,
    state: Arc<AppState>,
    registry: Arc<ChildRegistry>,
) -> Result<()> {
    let tls = tokio::time::timeout(OPEN_TIMEOUT, acceptor.accept(tcp)).await??;
    let fingerprint = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| hex::encode(Sha256::digest(c.as_ref())));
    let config = WebSocketConfig::default()
        .max_message_size(Some(
            kotoyose_protocol::delegation_relay::MAX_RELAY_RECORD + 4,
        ))
        .max_frame_size(Some(
            kotoyose_protocol::delegation_relay::MAX_RELAY_RECORD + 4,
        ));
    let mut ws = tokio::time::timeout(
        OPEN_TIMEOUT,
        tokio_tungstenite::accept_async_with_config(tls, Some(config)),
    )
    .await??;
    let first = tokio::time::timeout(OPEN_TIMEOUT, receive(&mut ws)).await??;
    let handshake = (|| -> Result<Value> {
        ensure!(first.stream == 0, "expected control frame");
        if first.kind == "enroll" {
            return registry.enroll(&first.payload);
        }
        ensure!(first.kind == "hello", "expected enroll or hello");
        let record = registry.authenticate(
            fingerprint
                .as_deref()
                .context("client certificate required")?,
        )?;
        ensure!(
            first.payload["protocol"] == PROTOCOL_VERSION,
            "protocol mismatch"
        );
        if let Some(name) = first.payload.get("name") {
            ensure!(name == &record["name"], "child name mismatch");
        }
        registry.touch(
            record["name"].as_str().context("invalid child name")?,
            Some(&first.payload),
        )?;
        Ok(record)
    })();
    let record = match handshake {
        Ok(record) => record,
        Err(error) => {
            send(&mut ws, 0, "reject", &json!({"reason":error.to_string()})).await?;
            return Ok(());
        }
    };
    if first.kind == "enroll" {
        send(
            &mut ws,
            0,
            "enroll_ok",
            &json!({"name":record["name"],"generation":record["generation"]}),
        )
        .await?;
        return Ok(());
    }
    let name = record["name"]
        .as_str()
        .context("invalid child name")?
        .to_owned();
    let (tx, mut rx) = mpsc::channel(64);
    let features: Vec<String> =
        serde_json::from_value(first.payload["features"].clone()).unwrap_or_default();
    let registration = Registration {
        id: state.child_hub.register_child_with_info(
            &name,
            tx,
            Some(crate::child_hub::ChildHelloInfo {
                platform: first.payload["platform"].as_str().map(str::to_owned),
                features: features.clone(),
                providers: first.payload["providers"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
                workspace_roots: serde_json::from_value(
                    first.payload["workspace_policy"]["workspace_roots"].clone(),
                )
                .unwrap_or_default(),
            }),
        ),
        name: name.clone(),
        state: state.clone(),
    };
    send(&mut ws, 0, "hello_ok", &json!({"generation":record["generation"].as_u64().unwrap_or(1),"heartbeat_interval":HEARTBEAT.as_secs(),"protocol_version":PROTOCOL_VERSION,"host_fingerprint":registry.host_fingerprint,"features":[]})).await?;
    if features.iter().any(|f| f == "provider-data/1") {
        let payload = {
            let rows = state.declarations.read().await;
            provider_catalog(&rows, &features)
        };
        send(&mut ws, 0, "provider_catalog", &payload).await?;
    }
    let update_platform = match first.payload.get("platform") {
        None => "windows-x64",
        Some(value) => value.as_str().unwrap_or(""),
    };
    let update_build = first.payload["build_id"]
        .as_str()
        .filter(|b| !b.is_empty())
        .filter(|_| {
            first.payload["features"]
                .as_array()
                .is_some_and(|f| f.iter().any(|f| f == "app-update/1"))
        });
    let mut offered = None;
    refresh_update(
        &mut ws,
        &state.update_dir,
        update_platform,
        update_build,
        &mut offered,
    )
    .await?;
    let mut relays = crate::child_delegation::Connection::default();
    let mut transfer: Option<crate::child_update::Transfer> = None;
    let mut beat = tokio::time::interval(HEARTBEAT);
    beat.tick().await;
    let mut last_heartbeat = tokio::time::Instant::now();
    loop {
        tokio::select! {
            frame = rx.recv() => {
                let Some(frame) = frame else { break; };
                if !state.child_hub.is_current(&name, &registration.id) { break; }
                registry.authenticate(fingerprint.as_deref().expect("authenticated"))?;
                if let Err(error) = encode_frame(frame.stream, &frame.kind, &frame.payload) {
                    tracing::warn!(stream = frame.stream, %error, "skipping invalid outbound Child frame");
                    continue;
                }
                send(&mut ws, frame.stream, &frame.kind, &frame.payload).await?;
            }
            frame = receive(&mut ws) => {
                let frame = frame?;
                if !state.child_hub.is_current(&name, &registration.id) { break; }
                registry.authenticate(fingerprint.as_deref().expect("authenticated"))?;
                if frame.stream == 0 && frame.kind == "heartbeat" {
                    registry.touch(&name, None)?;
                    last_heartbeat = tokio::time::Instant::now();
                    send(&mut ws, 0, "heartbeat", &json!({})).await?;
                } else if frame.stream == 0 && frame.kind == "app_update_get" {
                    let publication = crate::child_update::Publication::current(&state.update_dir, update_platform).await;
                    match publication {
                        Some(publication) if transfer.is_none() && update_build.is_some()
                            && frame.payload == json!({"sha256": publication.offer.sha256}) => {
                            transfer = Some(publication.stream());
                        }
                        _ => send(&mut ws, 0, "app_update_error", &json!({})).await?,
                    }
                } else if relays.accept(&state, &name, &registration.id, &frame)? {
                    continue;
                } else { state.child_hub.handle_incoming_frame(&name, frame).await?; }
            }
            Some(reply) = relays.next() => {
                if !state.child_hub.is_current(&name, &registration.id) { break; }
                registry.authenticate(fingerprint.as_deref().expect("authenticated"))?;
                send(&mut ws, 0, kotoyose_protocol::delegation_relay::RESULT, &serde_json::to_value(reply)?).await?;
            }
            frame = async { transfer.as_mut().expect("active transfer").next().await }, if transfer.is_some() => {
                match frame {
                    Some(Ok(frame)) => send(&mut ws, frame.stream, &frame.kind, &frame.payload).await?,
                    Some(Err(error)) => {
                        tracing::warn!(%error, "Child update transfer failed");
                        transfer = None;
                        send(&mut ws, 0, "app_update_error", &json!({})).await?;
                    }
                    None => transfer = None,
                }
            }
            _ = beat.tick() => {
                if !state.child_hub.is_current(&name, &registration.id) || last_heartbeat.elapsed() > HEARTBEAT * 3 { break; }
                registry.authenticate(fingerprint.as_deref().expect("authenticated"))?;
                send(&mut ws, 0, "heartbeat", &json!({})).await?;
                refresh_update(&mut ws, &state.update_dir, update_platform, update_build, &mut offered).await?;
            }
        }
    }
    Ok(())
}

async fn refresh_update(
    ws: &mut Socket,
    root: &Path,
    platform: &str,
    build: Option<&str>,
    offered: &mut Option<crate::child_update::Publication>,
) -> Result<()> {
    let Some(build) = build else {
        return Ok(());
    };
    let current = crate::child_update::Publication::current(root, platform)
        .await
        .filter(|p| p.offer.build_id != build);
    if *offered != current {
        let payload = current
            .as_ref()
            .map(|p| serde_json::to_value(&p.offer))
            .transpose()?
            .unwrap_or(json!({}));
        send(ws, 0, "app_update_offer", &payload).await?;
        *offered = current;
    }
    Ok(())
}
