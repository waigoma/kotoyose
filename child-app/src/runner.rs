use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde_json::json;
use tokio::{sync::mpsc, task::JoinHandle, time::Instant};

use crate::{
    VERSION,
    frame::{Frame, IPC},
    local_log::{self, Event as LogEvent},
    outbox::Outbox,
};

const START_TIMEOUT: Duration = Duration::from_secs(15);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Ready,
    Stopping,
    Stopped,
}

pub enum Event {
    Read(Result<Option<Frame>>),
}

pub struct Runner {
    pub phase: Phase,
    pub deadline: Option<Instant>,
    pub events: mpsc::Receiver<Event>,
    pid: u32,
    log_home: Option<PathBuf>,
    shutdown_reason: &'static str,
    pub memory: Option<crate::control::MemoryProbe>,
    reader: JoinHandle<()>,
}

impl Runner {
    pub fn start(
        home: &Path,
        delegation: Option<crate::delegation_relay::Link>,
        pipe: &Outbox,
        monitor: bool,
        host_fingerprint: &str,
        auth_failures: std::sync::Arc<crate::native_runner::auth_failures::AuthFailures>,
    ) -> Result<Self> {
        pipe.enable_data(false);
        let (sender, events) = mpsc::channel(64);
        let home = home.to_owned();
        let pipe = pipe.clone();
        let fingerprint = host_fingerprint.to_owned();
        let task_home = home.clone();
        let reader = tokio::task::spawn_local(async move {
            crate::native_runner::serve(
                task_home,
                pipe,
                sender,
                fingerprint,
                delegation,
                auth_failures,
            )
            .await;
        });
        if monitor {
            local_log::record(&home, LogEvent::RunnerStart(std::process::id()));
        }
        Ok(Self {
            phase: Phase::Starting,
            deadline: Some(Instant::now() + START_TIMEOUT),
            events,
            pid: std::process::id(),
            log_home: monitor.then_some(home),
            shutdown_reason: "idle",
            memory: None,
            reader,
        })
    }

    pub fn ready(&mut self, frame: &Frame, pipe: &Outbox) -> Result<()> {
        let payload = frame.payload()?;
        ensure!(
            self.phase == Phase::Starting
                && payload.get("ipc").and_then(|v| v.as_u64()) == Some(IPC)
                && payload.get("version").and_then(|v| v.as_str()) == Some(VERSION),
            "incompatible runner_ready"
        );
        self.phase = Phase::Ready;
        self.deadline = None;
        pipe.enable_data(true);
        Ok(())
    }

    pub fn shutdown(&mut self, pipe: &Outbox, now: Instant, reason: &'static str) -> Result<()> {
        self.shutdown_reason = reason;
        self.phase = Phase::Stopping;
        self.deadline = Some(now + SHUTDOWN_TIMEOUT);
        pipe.enable_data(false);
        ensure!(
            pipe.priority(Frame::new(0, "runner_shutdown", json!({}))),
            "runner control queue is full"
        );
        Ok(())
    }

    pub fn stopped(&mut self, frame: &Frame) -> Result<()> {
        ensure!(
            self.phase == Phase::Stopping
                && frame.payload()?.as_object().is_some_and(|p| p.is_empty()),
            "unexpected runner_stopped"
        );
        self.phase = Phase::Stopped;
        Ok(())
    }

    pub fn close(mut self, reason: &'static str) -> JoinHandle<()> {
        let reason = if self.phase == Phase::Stopped && reason != "failure" {
            self.shutdown_reason
        } else {
            reason
        };
        let pid = self.pid;
        self.reader.abort();
        tokio::task::spawn_local(async move {
            let _ = (&mut self.reader).await;
            if let Some(home) = &self.log_home {
                local_log::record(home, LogEvent::RunnerStop { pid, reason });
            }
        })
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

pub async fn next(runner: Option<&mut Runner>) -> Result<Event> {
    match runner {
        Some(runner) => runner.events.recv().await.context("runner I/O stopped"),
        None => std::future::pending().await,
    }
}
