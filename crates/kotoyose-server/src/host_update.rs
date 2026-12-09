use std::{
    ffi::OsString,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use kotoyose_sources::{
    http::SourceHttp,
    release::{Release, download_verified, extract_file, latest_release},
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

use crate::{turns::TurnRegistry, work_gauge::WorkGauge};

pub(crate) const REPOSITORY: &str = "waigoma/kotoyose";
const LIMIT: u64 = 256 * 1024 * 1024;
const INTERRUPT_WAIT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Idle,
    Checking,
    Available,
    UpToDate,
    Downloading,
    Ready,
    Waiting,
    Installing,
    Restarting,
    Installed,
    Failed,
}

#[derive(Default)]
struct State {
    phase: Phase,
    latest: Option<Arc<Release>>,
    checked_at: Option<chrono::DateTime<chrono::Utc>>,
    progress: Option<(u64, Option<u64>)>,
    error: Option<String>,
    check_error: Option<String>,
    wait: Option<Arc<Wait>>,
}

#[derive(Default)]
struct Wait {
    interrupt: std::sync::atomic::AtomicBool,
}

/// 現在の更新操作が要求と両立しない。
#[derive(Debug)]
pub struct Busy;

/// 実行ファイルの更新と再起動要求を管理する。
pub struct HostUpdate {
    executable: PathBuf,
    http: SourceHttp,
    repository: String,
    download_base: String,
    supervised: bool,
    state: Mutex<State>,
    restart: watch::Sender<bool>,
}

#[derive(Clone, Copy)]
enum CheckKind {
    Manual,
    Automatic,
}

impl HostUpdate {
    /// 更新対象と取得元を設定する。生成時はネットワークとファイルに触れない。
    pub fn new(
        executable: PathBuf,
        http: SourceHttp,
        repository: String,
        supervised: bool,
    ) -> Self {
        Self {
            executable,
            http,
            repository,
            download_base: "https://github.com".into(),
            supervised,
            state: Mutex::default(),
            restart: watch::channel(false).0,
        }
    }

    /// 試験用の取得元を指定する。SourceHttp の宛先制約も適用される。
    pub fn with_download_base(mut self, base: String) -> Self {
        self.download_base = base;
        self
    }

    /// 自動更新を実行できるビルドかどうかを返す。
    pub const fn supported() -> bool {
        cfg!(all(target_os = "linux", target_arch = "x86_64"))
    }

    /// 管理 API の状態スナップショットを返す。
    pub async fn view(&self, running_turns: usize) -> Value {
        let state = self.state.lock().unwrap();
        json!({
            "supported": Self::supported(), "supervised": self.supervised,
            "running": {"version": env!("CARGO_PKG_VERSION"), "hostname": hostname(),
                "platform": std::env::consts::OS, "arch": std::env::consts::ARCH},
            "latest": state.latest.as_ref().map(|r| json!({
                "version": r.version.to_string(), "url": r.html_url, "published_at": r.published_at
            })),
            "checked_at": state.checked_at, "phase": state.phase,
            "interrupting": state.wait.as_ref().is_some_and(|wait| wait.interrupt.load(std::sync::atomic::Ordering::Relaxed)),
            "progress": state.progress.map(|(bytes,total)| json!({"bytes":bytes,"total":total})),
            "error": state.error, "check_error": state.check_error, "running_turns": running_turns
        })
    }

    /// 操作の空きがあれば最新リリースを確認する。
    pub async fn check(&self) {
        let _ = self.try_check().await;
    }

    pub(crate) async fn try_check(&self) -> Result<(), Busy> {
        self.check_release(CheckKind::Manual).await
    }

    async fn check_release(&self, kind: CheckKind) -> Result<(), Busy> {
        let previous = {
            let mut state = self.state.lock().unwrap();
            if !Self::supported()
                || matches!(
                    state.phase,
                    Phase::Checking
                        | Phase::Downloading
                        | Phase::Ready
                        | Phase::Waiting
                        | Phase::Installing
                        | Phase::Restarting
                        | Phase::Installed
                )
            {
                return Err(Busy);
            }
            let previous = state.phase;
            state.phase = Phase::Checking;
            if matches!(kind, CheckKind::Manual) {
                state.error = None;
                state.progress = None;
            }
            previous
        };
        let mut check = CheckGuard {
            update: Some(self),
            kind,
            previous,
        };
        let result = latest_release(&self.http, &self.repository).await;
        let mut state = self.state.lock().unwrap();
        match result {
            Ok(release) => {
                state.checked_at = Some(chrono::Utc::now());
                let current = semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
                state.phase = if release.version > current {
                    Phase::Available
                } else {
                    Phase::UpToDate
                };
                state.latest = Some(Arc::new(release));
                state.error = None;
                state.check_error = None;
                state.progress = None;
            }
            Err(error) => {
                tracing::warn!(%error, "host release check failed");
                if matches!(kind, CheckKind::Manual) {
                    state.checked_at = Some(chrono::Utc::now());
                }
                check.fail(&mut state, "Could not check for host updates.");
            }
        }
        check.update = None;
        Ok(())
    }

    /// 最新バージョンの取得と検証をバックグラウンドで始める。
    pub fn start_download(self: &Arc<Self>) -> Result<(), Busy> {
        let release = {
            let mut state = self.state.lock().unwrap();
            if !Self::supported() || !matches!(state.phase, Phase::Available | Phase::Failed) {
                return Err(Busy);
            }
            let release = state
                .latest
                .clone()
                .filter(|r| r.version > semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap())
                .ok_or(Busy)?;
            state.phase = Phase::Downloading;
            state.error = None;
            state.progress = None;
            release
        };
        let guard = DownloadGuard(Some(self.clone()));
        tokio::spawn(async move {
            let update = guard.0.as_ref().unwrap();
            let result = update.download(release).await;
            guard.complete(result);
        });
        Ok(())
    }

    fn staging(&self) -> anyhow::Result<PathBuf> {
        let dir = self
            .executable
            .parent()
            .filter(|dir| dir.is_absolute())
            .ok_or_else(|| anyhow::anyhow!("missing executable directory"))?;
        Ok(dir.join(".kotoyose-update"))
    }

    async fn download(&self, release: Arc<Release>) -> anyhow::Result<()> {
        let version = &release.version;
        let name = format!("kotoyose-{version}-linux-x64.tar.gz");
        let prefix = format!(
            "{}/{}/releases/download/v{version}/",
            self.download_base, self.repository
        );
        let asset = |name: &str| {
            release
                .assets
                .iter()
                .find(|a| {
                    a.name == name
                        && a.url.starts_with(&prefix)
                        && url::Url::parse(&a.url)
                            .is_ok_and(|url| url.as_str().starts_with(&prefix))
                })
                .ok_or_else(|| anyhow::anyhow!("missing or invalid release asset: {name}"))
        };
        let archive = asset(&name)?;
        let checksum = asset(&format!("{name}.sha256"))?;
        let dir = self.staging()?;
        if let Err(error) = tokio::fs::create_dir(&dir).await {
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(error.into());
            }
            anyhow::ensure!(
                tokio::fs::symlink_metadata(&dir).await?.is_dir(),
                "invalid staging directory"
            );
        }
        let tar = dir.join(format!("{version}.tar.gz"));
        let staged = dir.join("kotoyose-server");
        for path in [&tar, &staged] {
            if let Err(error) = tokio::fs::remove_file(path).await
                && error.kind() != std::io::ErrorKind::NotFound
            {
                return Err(error.into());
            }
        }
        let total = (archive.size != 0).then_some(archive.size);
        self.state.lock().unwrap().progress = Some((0, total));
        download_verified(
            &self.http,
            archive,
            checksum,
            &tar,
            LIMIT,
            |bytes, length| {
                self.state.lock().unwrap().progress = Some((bytes, total.or(length)));
            },
        )
        .await?;
        let bytes = self
            .state
            .lock()
            .unwrap()
            .progress
            .map_or(0, |(bytes, _)| bytes);
        let version = version.to_string();
        let result = tokio::task::spawn_blocking({
            let tar = tar.clone();
            move || -> anyhow::Result<()> {
                anyhow::ensure!(
                    total.is_none_or(|size| bytes == size),
                    "archive size mismatch"
                );
                extract_file(
                    &tar,
                    &format!("kotoyose-{version}/bin/kotoyose-server"),
                    &staged,
                    LIMIT,
                )?;
                Ok(())
            }
        })
        .await;
        let _ = tokio::fs::remove_file(tar).await;
        result?
    }

    /// 適用を開始する。待機中の操作は割り込みへ切り替えられる。
    pub fn start_apply(
        self: &Arc<Self>,
        turns: Arc<TurnRegistry>,
        work: Arc<WorkGauge>,
        interrupt: bool,
    ) -> Result<(), Busy> {
        use std::sync::atomic::Ordering::Relaxed;
        let mut state = self.state.lock().unwrap();
        if let Some(wait) = &state.wait {
            return if interrupt && !wait.interrupt.swap(true, Relaxed) {
                work.drain(true);
                Ok(())
            } else {
                Err(Busy)
            };
        }
        if !Self::supported() || state.phase != Phase::Ready {
            return Err(Busy);
        }
        if interrupt {
            work.drain(true);
        }
        let wait = Arc::new(Wait {
            interrupt: interrupt.into(),
        });
        state.wait = Some(wait.clone());
        state.phase = Phase::Waiting;
        let update = self.clone();
        tokio::spawn(async move {
            update.apply(turns, work, wait).await;
        });
        Ok(())
    }

    async fn apply(&self, turns: Arc<TurnRegistry>, work: Arc<WorkGauge>, wait: Arc<Wait>) {
        use std::sync::atomic::Ordering::Relaxed;
        let mut deadline = None;
        loop {
            {
                let mut state = self.state.lock().unwrap();
                if !state
                    .wait
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &wait))
                {
                    return;
                }
                if wait.interrupt.load(Relaxed) {
                    deadline.get_or_insert_with(|| Instant::now() + INTERRUPT_WAIT);
                    turns.cancel_all_for_update();
                }
                if work.drain_if_idle(|| turns.running_count() == 0)
                    || deadline.is_some_and(|until| Instant::now() >= until)
                {
                    work.drain(true);
                    state.wait = None;
                    state.phase = Phase::Installing;
                    break;
                }
            }
            sleep(Duration::from_millis(50)).await;
        }
        let result = match self.staging() {
            Ok(dir) => {
                let executable = self.executable.clone();
                tokio::task::spawn_blocking(move || {
                    swap(
                        &executable,
                        &dir.join("kotoyose-server"),
                        |from, to| fs::rename(from, to),
                        File::sync_all,
                    )
                })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result.map_err(Into::into))
            }
            Err(error) => Err(error),
        };
        let mut state = self.state.lock().unwrap();
        if result.is_ok() && self.supervised {
            state.phase = Phase::Restarting;
            self.restart.send_replace(true);
        } else {
            Self::set_result(
                &mut state,
                result,
                Phase::Installed,
                "Could not install the host update.",
            );
            work.drain(false);
        }
    }

    fn set_result(state: &mut State, result: anyhow::Result<()>, phase: Phase, message: &str) {
        state.phase = match result {
            Ok(()) => phase,
            Err(error) => {
                tracing::warn!(%error, "{message}");
                state.error = Some(message.into());
                Phase::Failed
            }
        };
    }

    /// 待機中の適用を取り消し、ステージ済みの状態に戻す。
    pub fn cancel_wait(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if !state
            .wait
            .as_ref()
            .is_some_and(|wait| !wait.interrupt.load(std::sync::atomic::Ordering::Relaxed))
        {
            return false;
        }
        state.wait = None;
        state.phase = Phase::Ready;
        true
    }

    /// 再起動要求を待つ。要求済みなら即座に戻る。
    pub async fn restart_requested(&self) {
        let _ = self
            .restart
            .subscribe()
            .wait_for(|requested| *requested)
            .await;
    }

    /// 起動から 60 秒後、以降 24 時間ごとにリリースを確認する。
    pub fn spawn_background_checks(self: &Arc<Self>) {
        if Self::supported() {
            let update = self.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval_at(
                    Instant::now() + Duration::from_secs(60),
                    Duration::from_secs(86400),
                );
                loop {
                    interval.tick().await;
                    let _ = update.check_release(CheckKind::Automatic).await;
                }
            });
        }
    }
}

struct CheckGuard<'a> {
    update: Option<&'a HostUpdate>,
    kind: CheckKind,
    previous: Phase,
}

impl CheckGuard<'_> {
    fn fail(&self, state: &mut State, message: &str) {
        match self.kind {
            CheckKind::Manual => {
                state.phase = Phase::Failed;
                state.error = Some(message.into());
            }
            CheckKind::Automatic => {
                state.phase = self.previous;
                state.check_error = Some(message.into());
            }
        }
    }
}

impl Drop for CheckGuard<'_> {
    fn drop(&mut self) {
        if let Some(update) = self.update {
            self.fail(
                &mut update.state.lock().unwrap(),
                "Host update check was cancelled.",
            );
        }
    }
}

struct DownloadGuard(Option<Arc<HostUpdate>>);

impl DownloadGuard {
    fn complete(mut self, result: anyhow::Result<()>) {
        let update = self.0.as_ref().unwrap();
        let mut state = update.state.lock().unwrap();
        HostUpdate::set_result(
            &mut state,
            result,
            Phase::Ready,
            "Could not download and verify the host update.",
        );
        drop(state);
        self.0 = None;
    }
}

impl Drop for DownloadGuard {
    fn drop(&mut self) {
        if let Some(update) = &self.0 {
            let mut state = update.state.lock().unwrap();
            if state.phase == Phase::Downloading {
                state.phase = Phase::Failed;
                state.error = Some("Host update download was interrupted.".into());
            }
        }
    }
}

fn hostname() -> String {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "host".into())
}

pub(crate) fn executable() -> PathBuf {
    std::env::current_exe()
        .map(|path| {
            path.to_str()
                .and_then(|s| s.strip_suffix(" (deleted)"))
                .map(PathBuf::from)
                .unwrap_or(path)
        })
        .unwrap_or_default()
}

fn suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

struct BackupTemp<'a>(Option<&'a Path>);

impl Drop for BackupTemp<'_> {
    fn drop(&mut self) {
        if let Some(path) = self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

fn swap(
    exe: &Path,
    staged: &Path,
    rename_final: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
    sync_directory: impl FnOnce(&File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let previous = suffix(exe, ".previous");
    let temporary = suffix(exe, ".previous.tmp");
    let dir = File::open(exe.parent().unwrap())?;
    match fs::remove_file(&temporary) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    {
        let mut cleanup = BackupTemp(None);
        let mut backup = File::options()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        cleanup.0 = Some(&temporary);
        let mut original = File::open(exe)?;
        std::io::copy(&mut original, &mut backup)?;
        backup.set_permissions(original.metadata()?.permissions())?;
        backup.sync_all()?;
        drop(backup);
        fs::rename(&temporary, previous)?;
        cleanup.0 = None;
    }
    File::open(staged)?.sync_all()?;
    rename_final(staged, exe)?;
    if let Err(error) = sync_directory(&dir) {
        tracing::warn!(%error, "could not sync host update directory after replacing executable");
    }
    Ok(())
}

#[cfg(test)]
#[path = "host_update_tests.rs"]
mod tests;
