use std::{path::PathBuf, sync::Arc};

use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    control::{Connection, Control},
    enrollment, link, until_stopped, web,
};

pub enum Action {
    Enroll { name: String, code: String },
    Exit { restart: bool },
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
            ActionError::Busy => {
                "実行中の仕事があります。状態を確認して操作し直してください。".into()
            }
            ActionError::Unavailable => "アプリを操作できません。".into(),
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
    notify: impl Fn(Notice),
) -> bool {
    let mut server = None::<web::Server>;
    loop {
        let (stop, mut stopping) = watch::channel(false);
        let link_task = async {
            if let Err(error) = crate::run(&home, &mut stopping, Some(&state)).await
                && link::stop_reason(&error).is_none()
            {
                state.connection(&home, Connection::Stopped, Some(link::status_error(&error)));
            }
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
                () = &mut link_task, if !link_done => {
                    link_done = true;
                    continue;
                },
            };
            match request {
                None => break None,
                Some(Request::Open) => {
                    if server.as_ref().is_none_or(web::Server::finished) {
                        match web::Server::start(home.clone(), state.clone(), commands.clone())
                            .await
                        {
                            Ok(live) => server = Some(live),
                            Err(error) => {
                                notify(Notice::Error(format!("設定画面を開けません。{error}")));
                                continue;
                            }
                        }
                    }
                    match server.as_ref().expect("running settings server").open() {
                        Ok(url) => notify(Notice::Browser(url)),
                        Err(error) => {
                            notify(Notice::Error(format!("設定画面を開けません。{error}")))
                        }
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
                        break Some((action, reply));
                    }
                }
            }
        };
        let _ = stop.send(true);
        // Poll the link to completion before touching registration or releasing the instance lock.
        if !link_done {
            link_task.await;
        }
        let Some((action, reply)) = request else {
            return false;
        };
        match action {
            Action::Exit { restart } => {
                report(
                    reply,
                    Ok(if restart {
                        "アプリを再起動します。"
                    } else {
                        "アプリを終了します。"
                    }
                    .into()),
                    &notify,
                );
                if let Some(live) = server.take() {
                    live.finish().await;
                }
                return restart;
            }
            Action::Enroll { name, code } => {
                state.connection(&home, Connection::Trying, None);
                let result =
                    until_stopped(&mut shutdown, enrollment::attempt(&home, &name, &code)).await;
                let Some(result) = result else {
                    return false;
                };
                report(
                    reply,
                    result
                        .map(|name| format!("{name} を登録しました。"))
                        .map_err(|(error, _)| ActionError::Failed(format!("{error:#}"))),
                    &notify,
                );
            }
        }
    }
}
