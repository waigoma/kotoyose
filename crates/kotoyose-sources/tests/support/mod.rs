use axum::Router;
use flate2::{Compression, write::GzEncoder};
use tokio::{net::TcpListener, task::JoinHandle};
use url::Url;

pub struct FakeUpstream {
    pub base: Url,
    task: JoinHandle<()>,
}

impl FakeUpstream {
    pub async fn start(router: Router) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { base, task }
    }

    pub fn endpoints(&self) -> kotoyose_sources::policy::Endpoints {
        kotoyose_sources::policy::Endpoints::loopback(&self.base)
    }
}

impl Drop for FakeUpstream {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn tgz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::default()));
    for &(path, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(bytes.len() as u64);
        archive.append_data(&mut header, path, bytes).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap()
}
