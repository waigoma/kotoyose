use std::{collections::HashMap, path::Path, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::{
    sync::{oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::tungstenite::Message;

use crate::{
    frame::{Frame, MAX_STREAM, Operation, write_timeout},
    link::{self, Socket},
    outbox::Outbox,
    runner::{self, Event, Phase, Runner},
};

const WORK_LIMIT: usize = 32;
const CANCEL_TIMEOUT: Duration = Duration::from_secs(5);
const PARTIAL_LIMIT: usize = 16 * 1024;

struct Work {
    operation: Operation,
    cancel_by: Option<Instant>,
    terminal: bool,
    partial: String,
    partial_full: bool,
}

impl Work {
    fn new(operation: Operation) -> Self {
        Self {
            operation,
            cancel_by: None,
            terminal: false,
            partial: String::new(),
            partial_full: false,
        }
    }

    fn remember_delta(&mut self, frame: &Frame) {
        if self.partial_full {
            return;
        }
        if let Some(text) = frame
            .payload()
            .ok()
            .as_ref()
            .and_then(|p| p["text"].as_str())
        {
            let limit = (PARTIAL_LIMIT - self.partial.len()).min(text.len());
            self.partial_full = limit < text.len() || self.partial.len() + limit == PARTIAL_LIMIT;
            self.partial
                .push_str(&text[..text.floor_char_boundary(limit)]);
        }
    }
}

struct Mux<'a> {
    home: &'a Path,
    idle_time: Duration,
    idle_at: Option<Instant>,
    work: HashMap<u32, Work>,
    runner: Option<Runner>,
    closing: Option<JoinHandle<()>>,
    pipe: Outbox,
    host: Outbox,
}

impl<'a> Mux<'a> {
    fn new(home: &'a Path, idle_time: Duration) -> Self {
        let host = Outbox::default();
        host.enable_data(true);
        Self {
            home,
            idle_time,
            idle_at: None,
            work: HashMap::new(),
            runner: None,
            closing: None,
            pipe: Outbox::default(),
            host,
        }
    }

    fn ready(&self) -> bool {
        self.runner
            .as_ref()
            .is_some_and(|runner| runner.phase == Phase::Ready)
    }

    fn done(&mut self, id: u32) {
        self.work.remove(&id);
        if self.work.is_empty() && self.ready() {
            self.idle_at = Some(Instant::now() + self.idle_time);
        }
    }

    fn host_priority(&self, frame: Frame) -> Result<()> {
        ensure!(self.host.priority(frame), "host control queue is full");
        Ok(())
    }

    fn pipe_priority(&self, frame: Frame) -> Result<()> {
        ensure!(self.pipe.priority(frame), "runner control queue is full");
        Ok(())
    }

    fn host_frame(&mut self, frame: Frame) -> Result<()> {
        let id = frame.envelope.stream;
        let kind = frame.envelope.kind.as_str();
        if let Some(operation) = Operation::start(kind) {
            if self.work.contains_key(&id) {
                return Ok(());
            }
            if self.work.len() == WORK_LIMIT || !self.pipe.push(frame) {
                return self.host_priority(operation.error(id, "child queue is full", ""));
            }
            self.idle_at = None;
            self.work.insert(id, Work::new(operation));
        } else if matches!(kind, "cancel" | "release" | "login_cancel" | "quota_cancel") {
            let release = kind == "release";
            if let Some(work) = self.work.get(&id) {
                if kind != work.operation.cancel()
                    && !(release && work.operation == Operation::Turn)
                {
                    return Ok(());
                }
                self.cancel(id, Some(frame))?;
            } else {
                self.host.discard(id);
                if release && self.ready() {
                    self.pipe_priority(frame)?;
                }
            }
        } else if kind == "login_input"
            && self.work.get(&id).is_some_and(|work| {
                work.operation == Operation::Login && work.cancel_by.is_none() && !work.terminal
            })
            && !self.pipe.push(frame)
        {
            self.overflow(id)?;
        }
        Ok(())
    }

    fn cancel(&mut self, id: u32, frame: Option<Frame>) -> Result<()> {
        self.host.discard(id);
        let pending = self.pipe.discard(id);
        let work = self.work.get_mut(&id).expect("active stream");
        let release = frame.as_ref().is_some_and(|f| f.envelope.kind == "release");
        if pending {
            self.done(id);
            if release && self.ready() {
                self.pipe_priority(frame.expect("release frame"))?;
            }
        } else if work.cancel_by.is_none() {
            work.cancel_by = Some(Instant::now() + CANCEL_TIMEOUT);
            let cancel =
                frame.unwrap_or_else(|| Frame::new(id, work.operation.cancel(), json!({})));
            self.pipe_priority(cancel)?;
        } else if release {
            self.pipe_priority(frame.expect("release frame"))?;
        }
        Ok(())
    }

    fn overflow(&mut self, id: u32) -> Result<()> {
        let work = &self.work[&id];
        let error = work
            .operation
            .error(id, "child stream queue overflow", &work.partial);
        self.cancel(id, None)?;
        self.host_priority(error)
    }

    fn runner_frame(&mut self, frame: Frame) -> Result<()> {
        let id = frame.envelope.stream;
        let kind = frame.envelope.kind.as_str();
        if id == 0 {
            let runner = self.runner.as_mut().expect("runner event has a runner");
            match kind {
                "runner_ready" => runner.ready(&frame, &self.pipe),
                "runner_stream_done" => {
                    ensure!(
                        runner.phase == Phase::Ready,
                        "unexpected runner_stream_done"
                    );
                    let id = frame
                        .payload()?
                        .get("stream")
                        .and_then(|v| v.as_u64())
                        .filter(|id| (1..=u64::from(MAX_STREAM)).contains(id))
                        .context("invalid runner_stream_done stream")?
                        as u32;
                    let work = self
                        .work
                        .get(&id)
                        .context("runner completed an unknown stream")?;
                    ensure!(
                        work.terminal || work.cancel_by.is_some(),
                        "runner omitted the stream terminal"
                    );
                    self.done(id);
                    Ok(())
                }
                "runner_stopped" => runner.stopped(&frame),
                _ => bail!("unexpected runner control"),
            }?;
            if kind == "runner_ready" && self.work.is_empty() {
                self.idle_at = Some(Instant::now() + self.idle_time);
            }
            return Ok(());
        }

        ensure!(self.ready(), "unexpected runner work frame");
        ensure!(
            !self.pipe.start_pending(id),
            "runner replied before dispatch"
        );
        let work = self
            .work
            .get_mut(&id)
            .context("runner replied to unknown stream")?;
        let terminal = work
            .operation
            .output(kind)
            .context("invalid runner output kind")?;
        if work.cancel_by.is_some() {
            return Ok(());
        }
        ensure!(!work.terminal, "runner output after stream terminal");
        if kind == "delta" {
            work.remember_delta(&frame);
        }
        if self.host.push(frame) {
            work.terminal = terminal;
        } else {
            self.overflow(id)?;
        }
        Ok(())
    }

    fn close_runner(&mut self) {
        self.pipe.enable_data(false);
        self.pipe.clear_priority();
        self.idle_at = None;
        if let Some(runner) = self.runner.take() {
            self.closing = Some(runner.close());
        }
    }

    fn failed(&mut self, error: &anyhow::Error) -> Result<()> {
        tracing::warn!("runner failure: {error}");
        let stopping = self
            .runner
            .as_ref()
            .is_some_and(|runner| matches!(runner.phase, Phase::Stopping | Phase::Stopped));
        self.close_runner();
        if !stopping {
            for (id, work) in std::mem::take(&mut self.work) {
                self.pipe.discard(id);
                if !work.terminal && work.cancel_by.is_none() {
                    // Previously queued output from this stream stays ahead of its terminal.
                    let error = work
                        .operation
                        .error(id, "child runner failed", &work.partial);
                    if !self.host.push(error) {
                        self.host.discard(id);
                        self.host_priority(work.operation.error(
                            id,
                            "child runner failed",
                            &work.partial,
                        ))?;
                    }
                }
            }
        }
        Ok(())
    }

    fn runner_event(&mut self, event: Result<Event>) -> Result<()> {
        let result = match event {
            Ok(Event::Read(Ok(Some(frame)))) => self.runner_frame(frame),
            Ok(Event::Read(Ok(None)))
                if self
                    .runner
                    .as_ref()
                    .is_some_and(|r| r.phase == Phase::Stopped) =>
            {
                self.close_runner();
                Ok(())
            }
            Ok(Event::Read(Ok(None))) => Err(anyhow::anyhow!("unexpected runner EOF")),
            Ok(Event::Read(Err(_))) => Err(anyhow::anyhow!("invalid or truncated runner record")),
            Ok(Event::WriteFailed) => Err(anyhow::anyhow!("runner write failed or timed out")),
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            self.failed(&error)?;
        }
        Ok(())
    }

    fn deadline(&self) -> Option<Instant> {
        self.idle_at
            .into_iter()
            .chain(self.runner.as_ref().and_then(|r| r.deadline))
            .chain(self.work.values().filter_map(|work| work.cancel_by))
            .min()
    }

    fn update(&mut self, now: Instant) -> Result<()> {
        if self
            .work
            .values()
            .any(|work| work.cancel_by.is_some_and(|at| now >= at))
        {
            self.failed(&anyhow::anyhow!("runner cancellation timed out"))?;
        }
        if let Some(runner) = &self.runner
            && runner.deadline.is_some_and(|at| now >= at)
        {
            self.failed(&anyhow::anyhow!("runner lifecycle timed out"))?;
        }
        if self.idle_at.is_some_and(|at| now >= at) {
            self.idle_at = None;
            if let Some(runner) = &mut self.runner
                && let Err(error) = runner.shutdown(&self.pipe, now)
            {
                self.failed(&error)?;
            }
        }
        if self.runner.is_none() && self.closing.is_none() && !self.work.is_empty() {
            match Runner::start(self.home, self.idle_time, &self.pipe) {
                Ok(runner) => self.runner = Some(runner),
                Err(error) => self.failed(&error)?,
            }
        }
        Ok(())
    }
}

pub struct SessionEnd {
    pub uptime: Duration,
    pub result: Result<()>,
}

pub async fn run(
    ws: Socket,
    home: &Path,
    idle: Duration,
    interval: Duration,
    stop: &mut watch::Receiver<bool>,
) -> SessionEnd {
    let started = Instant::now();
    let mut mux = Mux::new(home, idle);
    let (mut sink, mut source) = ws.split();
    let outbox = mux.host.clone();
    let (writer_stopped, mut failure) = oneshot::channel();
    let writer = tokio::task::spawn_local(async move {
        let result = loop {
            let frame = outbox.next().await;
            match timeout(
                write_timeout(frame.body.len()),
                sink.send(Message::Text(frame.body.into())),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => break link::ws_error(error),
                Err(_) => break anyhow::anyhow!("host socket write timed out"),
            }
        };
        let _ = writer_stopped.send(result);
    });
    let result = async {
        let mut send_at = Instant::now();
        let mut receive_by = send_at + interval * 3;
        let heartbeat = interval.min(Duration::from_secs(20));
        loop {
            let now = Instant::now();
            ensure!(now < receive_by, "host heartbeat timed out");
            if now >= send_at {
                mux.host_priority(Frame::new(0, "heartbeat", json!({})))?;
                send_at = now + heartbeat;
                if let Some(runner) = &mux.runner {
                    runner.reap_exited_descendants();
                }
            }
            mux.update(now)?;
            let tick = send_at
                .min(receive_by)
                .min(mux.deadline().unwrap_or(send_at));
            tokio::select! {
                _ = stop.wait_for(|stop| *stop) => return Ok(()),
                error = &mut failure => return Err(error.context("host writer stopped")?),
                _ = sleep_until(tick) => {},
                event = runner::next(mux.runner.as_mut()) => mux.runner_event(event)?,
                // 旧 Runner の子孫を回収する間も heartbeat と host の入力を処理する。
                result = async { mux.closing.as_mut().expect("runner cleanup task").await }, if mux.closing.is_some() => {
                    mux.closing = None;
                    result.context("runner cleanup task failed")?;
                },
                message = source.next() => match message {
                    None | Some(Ok(Message::Close(_))) => bail!("disconnected from host"),
                    Some(Err(error)) => return Err(link::ws_error(error)),
                    Some(Ok(Message::Text(body))) => {
                        let frame = link::parse_host_text(&body)?;
                        if frame.envelope.stream != 0 {
                            mux.host_frame(frame)?;
                        } else if frame.envelope.kind == "heartbeat" {
                            receive_by = Instant::now() + interval * 3;
                        } else if frame.envelope.kind == "reject" {
                            return Err(link::reject(&frame));
                        }
                    }
                    Some(Ok(_)) => {}
                }
            }
        }
    }
    .await;
    let uptime = started.elapsed();
    writer.abort();
    drop(source);
    mux.close_runner();
    if let Some(closing) = mux.closing
        && let Err(error) = closing.await
    {
        tracing::warn!("runner cleanup task failed: {error}");
    }
    SessionEnd { uptime, result }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_and_pre_dispatch_cancel() {
        let mut mux = Mux::new(Path::new("."), Duration::ZERO);
        for stream in 1..=33 {
            mux.host_frame(Frame::new(stream, "turn", json!({})))
                .unwrap();
        }
        assert_eq!(mux.work.len(), WORK_LIMIT);
        assert!(!mux.work.contains_key(&33));
        mux.host_frame(Frame::new(4, "cancel", json!({}))).unwrap();
        assert!(!mux.work.contains_key(&4));
        mux.host_frame(Frame::new(34, "quota", json!({}))).unwrap();
        assert!(mux.work.contains_key(&34));
        assert!(mux.runner.is_none());
    }

    #[tokio::test]
    async fn cleanup_keeps_the_mux_available_and_defers_starting_a_replacement() {
        let mut mux = Mux::new(Path::new("."), Duration::ZERO);
        let (finish, cleaning) = oneshot::channel();
        let closing = tokio::spawn(async {
            let _ = cleaning.await;
        });
        mux.closing = Some(closing);

        let now = Instant::now();
        mux.host_frame(Frame::new(1, "turn", json!({}))).unwrap();
        mux.update(now).unwrap();
        assert!(mux.runner.is_none());
        mux.host_priority(Frame::new(0, "heartbeat", json!({})))
            .unwrap();
        assert_eq!(mux.host.next().await.envelope.kind, "heartbeat");
        assert!(mux.pipe.start_pending(1));

        mux.host_frame(Frame::new(1, "cancel", json!({}))).unwrap();
        assert!(mux.work.is_empty());
        finish.send(()).unwrap();
        mux.closing.take().unwrap().await.unwrap();
    }

    #[tokio::test]
    async fn overflow_discards_only_the_affected_lane_and_prioritizes_cancel() {
        let mut mux = Mux::new(Path::new("."), Duration::ZERO);
        mux.pipe.enable_data(true);
        mux.host_frame(Frame::new(1, "login", json!({}))).unwrap();
        assert_eq!(mux.pipe.next().await.envelope.kind, "login");
        mux.host_frame(Frame::new(2, "quota", json!({}))).unwrap();
        assert!(mux.host.push(Frame::new(1, "login_output", json!({}))));
        assert!(mux.host.push(Frame::new(2, "quota_result", json!({}))));

        mux.overflow(1).unwrap();
        assert!(mux.work[&1].cancel_by.is_some());
        assert!(mux.work[&2].cancel_by.is_none());
        assert_eq!(mux.pipe.next().await.envelope.kind, "login_cancel");
        assert_eq!(mux.pipe.next().await.envelope.kind, "quota");
        let error = mux.host.next().await;
        assert_eq!(
            (error.envelope.stream, error.envelope.kind.as_str()),
            (1, "login_error")
        );
        assert_eq!(mux.host.next().await.envelope.kind, "quota_result");
    }
}
