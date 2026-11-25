use crate::messages;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    components,
    control::{Connection, Control},
    enrollment, link, local_log, state, until_stopped, web,
};

#[derive(Clone, Copy)]
pub enum Mode {
    #[cfg(any(windows, test))]
    Tray,
    Terminal,
    Preview,
}

impl Mode {
    pub fn request_initial_page(self, home: &Path, commands: &mpsc::Sender<Request>) {
        if matches!(self, Self::Preview) || enrollment::needed(home) {
            let _ = commands.try_send(Request::Open);
        }
    }
}

pub enum Action {
    Enroll { name: String, code: String },
    Exit { restart: bool },
    Components(Box<components::Job>),
}

#[derive(Debug)]
pub enum ActionError {
    Busy,
    Unavailable,
    Failed(String),
}

type ActionResult = Result<String, ActionError>;

pub enum Request {
    Open,
    Action {
        action: Action,
        interrupt: bool,
        reply: Option<oneshot::Sender<ActionResult>>,
    },
}

// Kept separate from link status so that the GUI only receives messages it renders.
pub enum Notice {
    Browser(String),
    Error(String),
}

fn report(
    reply: Option<oneshot::Sender<ActionResult>>,
    result: ActionResult,
    notify: &impl Fn(Notice),
) {
    if let Some(reply) = reply {
        let _ = reply.send(result);
    } else if let Err(error) = result {
        let message = match error {
            ActionError::Busy => "app is busy".into(),
            ActionError::Unavailable => "app is unavailable".into(),
            ActionError::Failed(message) => message,
        };
        notify(Notice::Error(message));
    }
}

pub async fn run(
    home: PathBuf,
    state: Arc<Control>,
    commands: mpsc::Sender<Request>,
    mut inbox: mpsc::Receiver<Request>,
    mut shutdown: watch::Receiver<bool>,
    mode: Mode,
    notify: impl Fn(Notice),
) -> Result<bool> {
    match std::fs::remove_file(home.join(state::SETTINGS_PORT_FILE)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut server = None::<web::Server>;
    let login = web::LoginJobs::default();
    loop {
        let (stop, mut stopping) = watch::channel(false);
        let link_task = async {
            let result = crate::run(&home, &mut stopping, &state).await;
            if let Err(error) = &result
                && !matches!(state.status().connection, Connection::Stopped)
            {
                state.connection(&home, Connection::Stopped, Some(link::status_error(error)));
            }
            if !matches!(mode, Mode::Terminal) && result.is_err() {
                tracing::warn!(
                    "connection stopped: {}",
                    state.status().error.as_deref().unwrap_or("link failed")
                );
            }
            result
        };
        tokio::pin!(link_task);
        let mut link_done = false;
        let request = loop {
            let request = tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => None,
                request = inbox.recv() => request,
                _ = async { server.as_mut().expect("running settings server").wait().await }, if server.is_some() => {
                    server = None;
                    continue;
                },
                result = &mut link_task, if !link_done => {
                    if matches!(mode, Mode::Terminal) {
                        result?;
                    }
                    link_done = true;
                    continue;
                },
            };
            match request {
                None => break (Action::Exit { restart: false }, None),
                Some(Request::Open) => {
                    if server.as_ref().is_none_or(web::Server::finished) {
                        match web::Server::start(
                            home.clone(),
                            state.clone(),
                            commands.clone(),
                            login.clone(),
                        )
                        .await
                        {
                            Ok(live) => server = Some(live),
                            Err(error) => {
                                notify(Notice::Error(format!(
                                    "settings open failed: {}",
                                    error.kind()
                                )));
                                continue;
                            }
                        }
                    }
                    match server.as_ref().expect("running settings server").open() {
                        Ok(url) => notify(Notice::Browser(url)),
                        Err(error) => notify(Notice::Error(format!(
                            "settings open failed: {}",
                            error.kind()
                        ))),
                    }
                }
                Some(Request::Action {
                    action,
                    interrupt,
                    reply,
                }) => {
                    if reply.as_ref().is_some_and(oneshot::Sender::is_closed) {
                        continue;
                    }
                    if !interrupt && state.status().work != 0 {
                        report(reply, Err(ActionError::Busy), &notify);
                    } else {
                        let reply = if matches!(action, Action::Components(_)) {
                            // Acknowledge before reaping the runner so the progress stream can open.
                            report(reply, Ok(String::new()), &notify);
                            None
                        } else {
                            reply
                        };
                        break (action, reply);
                    }
                }
            }
        };
        let _ = stop.send(true);
        // Poll the link to completion before touching registration or releasing the instance lock.
        if !link_done {
            let _ = link_task.await;
        }
        let (action, reply) = request;
        match action {
            Action::Components(job) => job.run(&home).await,
            Action::Exit { restart } => {
                report(
                    reply,
                    Ok(if restart {
                        messages::APP_RESTART
                    } else {
                        messages::APP_EXIT
                    }
                    .into()),
                    &notify,
                );
                if let Some(live) = server.take() {
                    live.finish().await;
                }
                return Ok(restart);
            }
            Action::Enroll { name, code } => {
                state.connection(&home, Connection::Trying, None);
                let result =
                    until_stopped(&mut shutdown, enrollment::attempt(&home, &name, &code)).await;
                let Some(result) = result else {
                    return Ok(false);
                };
                report(
                    reply,
                    result
                        .map(|name| messages::enrolled(&name))
                        .map_err(|(error, _)| ActionError::Failed(local_log::diagnostic(&error))),
                    &notify,
                );
            }
        }
    }
}
