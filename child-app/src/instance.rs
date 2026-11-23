use std::{
    fs::{self, File},
    io,
    net::{Ipv4Addr, UdpSocket},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use ring::hmac;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use tokio::{sync::mpsc, task::JoinHandle};

use crate::{desktop::Request, state};

const RETRY: Duration = Duration::from_millis(100);
const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Deserialize, Serialize)]
struct Endpoint {
    port: u16,
    key: [u8; 32],
}

impl Endpoint {
    fn tag(&self, message: &[u8]) -> hmac::Tag {
        hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &self.key), message)
    }

    fn forward(&self) -> io::Result<bool> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        socket.connect((Ipv4Addr::LOCALHOST, self.port))?;
        socket.set_read_timeout(Some(RETRY))?;
        socket.send(self.tag(b"open").as_ref())?;
        let mut reply = [0; 33];
        let size = socket.recv(&mut reply)?;
        Ok(bool::from(reply[..size].ct_eq(self.tag(b"ack").as_ref())))
    }
}

pub struct Primary {
    path: PathBuf,
    _lock: File,
}

pub struct Listener {
    socket: UdpSocket,
    open: hmac::Tag,
    ack: hmac::Tag,
}

impl Primary {
    fn start(path: PathBuf, lock: File) -> Result<(Self, Listener)> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        socket.set_nonblocking(true)?;
        let mut key = [0; 32];
        getrandom::fill(&mut key).map_err(io::Error::other)?;
        let endpoint = Endpoint {
            port: socket.local_addr()?.port(),
            key,
        };
        state::replace_checked(
            &path,
            &serde_json::to_vec(&endpoint)?,
            state::protect_secret,
            || Ok(()),
        )
        .context("cannot publish instance endpoint")?;
        Ok((
            Self { path, _lock: lock },
            Listener {
                socket,
                open: endpoint.tag(b"open"),
                ack: endpoint.tag(b"ack"),
            },
        ))
    }
}

impl Listener {
    pub fn listen(self, commands: mpsc::Sender<Request>) -> io::Result<JoinHandle<()>> {
        let socket = tokio::net::UdpSocket::from_std(self.socket)?;
        let Self { open, ack, .. } = self;
        Ok(tokio::spawn(async move {
            let mut buf = [0; 33];
            loop {
                match socket.recv_from(&mut buf).await {
                    Ok((size, addr)) => {
                        if bool::from(buf[..size].ct_eq(open.as_ref()))
                            && commands.try_send(Request::Open).is_ok()
                        {
                            let _ = socket.send_to(ack.as_ref(), addr).await;
                        }
                    }
                    #[cfg(windows)]
                    Err(error)
                        if matches!(
                            error.raw_os_error(),
                            Some(
                                windows_sys::Win32::Networking::WinSock::WSAEMSGSIZE
                                    | windows_sys::Win32::Networking::WinSock::WSAECONNRESET
                            )
                        ) => {}
                    Err(error) => {
                        tracing::warn!("instance listener stopped: {}", error.kind());
                        break;
                    }
                }
            }
        }))
    }
}

impl Drop for Primary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn claim(home: &Path) -> Result<Option<(Primary, Listener)>> {
    state::private_dir(home).context("cannot create child state directory")?;
    let path = home.join("instance.endpoint");
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(lock) = state::lock(home)? {
            return Primary::start(path, lock).map(Some);
        }
        let next = Instant::now() + RETRY;
        if let Ok(endpoint) = state::read_json::<Endpoint>(&path)
            && endpoint.forward().unwrap_or(false)
        {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            bail!("child is already running; settings signal was not acknowledged");
        }
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn instance_listener_acknowledges_only_authenticated_requests() {
        let dir = tempfile::tempdir().unwrap();
        let (primary, listener) = claim(dir.path()).unwrap().unwrap();
        let addr = listener.socket.local_addr().unwrap();
        let (send, mut requests) = mpsc::channel(1);
        let listener = listener.listen(send).unwrap();
        let socket = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        socket.send_to(&[0; 32], addr).await.unwrap();
        let mut reply = [0; 33];
        assert!(
            tokio::time::timeout(RETRY, socket.recv_from(&mut reply))
                .await
                .is_err()
        );
        assert!(requests.try_recv().is_err());

        let home = dir.path().to_owned();
        assert!(
            tokio::task::spawn_blocking(move || claim(&home))
                .await
                .unwrap()
                .unwrap()
                .is_none()
        );
        assert!(matches!(requests.try_recv().unwrap(), Request::Open));
        listener.abort();
        let _ = listener.await;
        drop(primary);
        assert!(!dir.path().join("instance.endpoint").exists());
    }
}
