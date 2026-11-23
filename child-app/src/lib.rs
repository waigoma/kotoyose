#[cfg(windows)]
mod autostart;
mod control;
#[cfg(any(windows, test))]
mod desktop;
mod local_log;
#[cfg(windows)]
mod parts;
#[cfg(any(windows, test))]
mod policy;
#[cfg(windows)]
mod tray;
#[cfg(any(windows, test))]
mod web;

mod enrollment;
mod frame;
mod link;
mod outbox;
mod process;
mod runner;
mod session;
mod state;

use std::{ffi::OsString, future::Future, path::Path, time::Duration};

use anyhow::{Result, anyhow, bail};
use tokio::{sync::watch, time::sleep};
use tracing_subscriber::{
    filter::{LevelFilter, Targets},
    layer::SubscriberExt,
    util::SubscriberInitExt,
};

use crate::{
    control::{Connection, Control},
    link::Identity,
};

const VERSION: &str = env!("KOTOYOSE_PACKAGE_VERSION");

struct Backoff(Duration);

impl Backoff {
    fn new() -> Self {
        Self(Duration::from_millis(500))
    }

    fn next(&mut self, error: &anyhow::Error) -> Duration {
        let (floor, cap) = if error.is::<link::SlowRetry>() {
            (Duration::from_secs(5), Duration::from_secs(300))
        } else {
            (Duration::from_millis(500), Duration::from_secs(30))
        };
        let delay = self.0.clamp(floor, cap);
        self.0 = (delay * 2).min(cap);
        delay
    }

    fn session_ended(&mut self, uptime: Duration) {
        if uptime >= Duration::from_secs(30) {
            *self = Self::new();
        }
    }

    async fn wait(&mut self, error: &anyhow::Error, stopping: &mut watch::Receiver<bool>) -> bool {
        let delay = self.next(error);
        tracing::warn!(
            "host link: {error:#}; retrying in {:.1}s",
            delay.as_secs_f64()
        );
        until_stopped(stopping, sleep(delay)).await.is_some()
    }
}

async fn until_stopped<T>(
    stopping: &mut watch::Receiver<bool>,
    work: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        _ = stopping.wait_for(|stop| *stop) => None,
        result = work => Some(result),
    }
}

async fn signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
        tokio::select! {
            interrupt = tokio::signal::ctrl_c() => interrupt,
            _ = terminate.recv() => Ok(()),
            _ = hangup.recv() => Ok(()),
        }
    }
    #[cfg(windows)]
    {
        let mut console_break = tokio::signal::windows::ctrl_break()?;
        tokio::select! {
            interrupt = tokio::signal::ctrl_c() => interrupt,
            _ = console_break.recv() => Ok(()),
        }
    }
}

fn watch_stop() -> watch::Receiver<bool> {
    let (stop, stopping) = watch::channel(false);
    tokio::task::spawn_local(async move {
        if let Err(error) = signal().await {
            tracing::error!("cannot watch for stop signal: {error}");
        }
        let _ = stop.send(true);
    });
    stopping
}

async fn run(
    home: &Path,
    stopping: &mut watch::Receiver<bool>,
    monitor: Option<&Control>,
) -> Result<()> {
    process::prepare()?;
    let mut changes = monitor.map(Control::changes);
    let mut backoff = Backoff::new();
    loop {
        let applied = control::current(&mut changes);
        if let Some(monitor) = monitor {
            if matches!(home.join("host.json").try_exists(), Ok(false))
                && !enrollment::is_pending(home)
            {
                monitor.connection(home, Connection::Unregistered, None);
                return Ok(());
            }
            monitor.connection(home, Connection::Trying, None);
        }
        let registration = async {
            let idle = state::idle(home).map_err(link::invalid_state)?;
            let python = state::python().ok();
            enrollment::recover(home, python.as_deref()).await?;
            let host = state::Host::load(home).map_err(link::invalid_state)?;
            let identity = Identity::load(home).map_err(link::invalid_state)?;
            let hello = link::hello_frame(home, python.as_deref()).map_err(link::invalid_state)?;
            let (ws, interval) = link::hello(&host, identity, hello).await?;
            Ok((ws, interval, idle))
        };
        let Some(connected) = until_stopped(stopping, registration).await else {
            return Ok(());
        };
        let failure = match connected {
            Ok((ws, interval, idle)) => {
                tracing::info!("connected to host");
                if let Some(monitor) = monitor {
                    monitor.connection(home, Connection::Connected, None);
                }
                let ended =
                    session::run(ws, home, idle, interval, stopping, monitor, applied).await;
                control::current(&mut changes);
                backoff.session_ended(ended.uptime);
                if ended.reconnect {
                    backoff = Backoff::new();
                    continue;
                }
                match ended.result {
                    Ok(()) => return Ok(()),
                    Err(error) => error,
                }
            }
            Err(error) => error,
        };
        if link::stop_reason(&failure).is_some() {
            if let Some(monitor) = monitor {
                monitor.connection(
                    home,
                    Connection::Stopped,
                    Some(link::status_error(&failure)),
                );
            }
            return Err(failure);
        }
        if let Some(monitor) = monitor {
            let reason = link::status_error(&failure);
            let delay = backoff.next(&failure);
            tracing::warn!(
                "host link: {reason}; retrying in {:.1}s",
                delay.as_secs_f64()
            );
            monitor.connection(home, Connection::Waiting, Some(reason));
            local_log::record(home, local_log::Event::Reconnecting(delay));
            tokio::select! {
                waiting = until_stopped(stopping, sleep(delay)) => {
                    if waiting.is_none() {
                        return Ok(());
                    }
                }
                _ = control::changed(&mut changes) => backoff = Backoff::new(),
            }
        } else if !backoff.wait(&failure, stopping).await {
            return Ok(());
        }
    }
}

enum Command {
    Enroll { code: String, name: String },
    Run { no_tray: bool },
    Status,
    Autostart(Autostart),
    Repair,
}

enum Autostart {
    On,
    Off,
    Status,
}

const USAGE: &str = "Usage: kotoyose-child-app enroll <code> --name <name> | run [--no-tray] | status | autostart on|off|status | repair";

fn arguments(args: &[OsString]) -> Result<Option<Command>> {
    match args {
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            Ok(None)
        }
        [flag] if flag == "--version" || flag == "-V" => {
            println!("kotoyose-child-app {VERSION}");
            Ok(None)
        }
        [command] if command == "run" => Ok(Some(Command::Run { no_tray: false })),
        [command, flag] if command == "run" && flag == "--no-tray" => {
            Ok(Some(Command::Run { no_tray: true }))
        }
        [command, action] if command == "autostart" => {
            let action = match action.to_str() {
                Some("on") => Autostart::On,
                Some("off") => Autostart::Off,
                Some("status") => Autostart::Status,
                _ => bail!("{USAGE}"),
            };
            Ok(Some(Command::Autostart(action)))
        }
        [command] if command == "status" => Ok(Some(Command::Status)),
        [command] if command == "repair" => Ok(Some(Command::Repair)),
        [command, code, flag, name] if command == "enroll" && flag == "--name" => {
            Ok(Some(Command::Enroll {
                code: code
                    .to_str()
                    .ok_or_else(|| anyhow!("invalid enrollment code"))?
                    .to_owned(),
                name: name
                    .to_str()
                    .ok_or_else(|| anyhow!("invalid child name"))?
                    .to_owned(),
            }))
        }
        _ => bail!("{USAGE}"),
    }
}

async fn entry(command: Command) -> Result<()> {
    if let Command::Autostart(action) = command {
        #[cfg(windows)]
        {
            match action {
                Autostart::On => println!("{}", autostart::set(true)?),
                Autostart::Off => println!("{}", autostart::set(false)?),
                Autostart::Status => {
                    println!("{}", if autostart::enabled()? { "on" } else { "off" })
                }
            }
            return Ok(());
        }
        #[cfg(not(windows))]
        {
            let _ = action;
            bail!("autostart is available on Windows");
        }
    }
    let home = state::home()?;
    if matches!(command, Command::Repair) {
        #[cfg(windows)]
        return parts::repair(&home);
        #[cfg(not(windows))]
        bail!("repair is available on Windows");
    }
    if matches!(command, Command::Status) {
        println!("kotoyose-child-app {VERSION}");
        if enrollment::is_pending(&home) {
            println!("enrollment pending");
        } else if let Ok(host) = state::Host::load(&home) {
            println!("enrolled as {} at {}", host.name, host.address);
        } else {
            println!("child is not enrolled");
        }
        if home.is_dir() {
            let running = state::lock(&home)?.is_none();
            println!("instance lock: {}", if running { "held" } else { "free" });
        }
        return Ok(());
    }
    let mut stopping = watch_stop();
    let mut backoff = Backoff::new();
    let _lock = loop {
        let lock = state::private_dir(&home)
            .map_err(anyhow::Error::from)
            .and_then(|()| state::lock(&home))
            .map_err(link::invalid_state);
        match lock {
            Ok(Some(lock)) => break lock,
            Ok(None) => bail!("child is already running"),
            Err(error) => {
                if !backoff.wait(&error, &mut stopping).await {
                    return Ok(());
                }
            }
        }
    };
    match command {
        Command::Run { no_tray } => {
            let _ = no_tray;
            run(&home, &mut stopping, None).await
        }
        Command::Enroll { code, name } => {
            if let Some(name) = enrollment::enroll(&home, &name, &code, &mut stopping).await? {
                println!("enrolled {name}");
            }
            Ok(())
        }
        Command::Status | Command::Autostart(_) | Command::Repair => unreachable!(),
    }
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn tracing() {
    let level = std::env::var("RUST_LOG")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(LevelFilter::INFO);
    tracing_subscriber::registry()
        .with(
            Targets::new()
                .with_default(LevelFilter::INFO)
                .with_target(env!("CARGO_CRATE_NAME"), level),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .without_time()
                .with_ansi(false)
                .with_target(false)
                .with_writer(std::io::stderr),
        )
        .init();
}

#[cfg(windows)]
pub fn background() -> std::process::ExitCode {
    tracing();
    if let Err(error) = tray::run(true) {
        tray::error(&format!("{error:#}"));
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

pub fn cli() -> std::process::ExitCode {
    tracing();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = (|| {
        if let Some(command) = arguments(&args)? {
            #[cfg(windows)]
            if matches!(command, Command::Run { no_tray: false }) {
                return tray::run(false);
            }
            runtime()?.block_on(tokio::task::LocalSet::new().run_until(entry(command)))?;
        }
        Ok::<(), anyhow::Error>(())
    })();
    if let Err(error) = result {
        tracing::error!("connection stopped: {error:#}");
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps_for_transport_and_state() {
        let mut backoff = Backoff::new();
        let transport = anyhow!("host closed the connection");
        for millis in [500, 1000, 2000, 4000, 8000, 16000, 30000, 30000] {
            assert_eq!(backoff.next(&transport), Duration::from_millis(millis));
        }

        let mut backoff = Backoff::new();
        let state = link::invalid_state(anyhow!("cannot read policy.json"));
        for seconds in [5, 10, 20, 40, 80, 160, 300, 300] {
            assert_eq!(backoff.next(&state), Duration::from_secs(seconds));
        }
        assert_eq!(backoff.next(&transport), Duration::from_secs(30));
    }

    #[test]
    fn only_a_stable_session_resets_backoff() {
        let mut backoff = Backoff::new();
        let transport = anyhow!("host closed the connection");
        assert_eq!(backoff.next(&transport), Duration::from_millis(500));
        backoff.session_ended(Duration::from_millis(29_999));
        assert_eq!(backoff.next(&transport), Duration::from_secs(1));
        backoff.session_ended(Duration::from_secs(30));
        assert_eq!(backoff.next(&transport), Duration::from_millis(500));
    }
}
