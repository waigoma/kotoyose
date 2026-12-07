use std::{collections::HashMap, path::PathBuf};

use kotoyose_runtime::login::{LoginFlowKind, LoginSpec};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, mpsc, watch},
    task::JoinHandle,
};

#[derive(Default)]
pub(super) struct Sessions(Mutex<HashMap<&'static str, Session>>);

struct Session {
    view: watch::Sender<Value>,
    input: Option<mpsc::Sender<String>>,
    task: JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Sessions {
    pub(super) async fn start(
        &self,
        home: PathBuf,
        id: String,
        spec: LoginSpec,
        command: anyhow::Result<Vec<String>>,
        auth_failures: std::sync::Arc<crate::native_runner::auth_failures::AuthFailures>,
    ) -> Value {
        let mut sessions = self.0.lock().await;
        if let Some(session) = sessions.get(spec.provider) {
            let view = session.view.borrow();
            if view["state"] == "running" {
                return view.clone();
            }
        }
        let initial = json!({"state": "running"});
        let (view, _) = watch::channel(initial.clone());
        let update = view.clone();
        let (input, inputs) = mpsc::channel(1);
        let flow = spec.flow;
        let provider = spec.provider;
        let task = tokio::spawn(async move {
            let result = async {
                let command = command?;
                crate::native_runner::login::interact(
                    (&home, &auth_failures),
                    &spec,
                    &command,
                    inputs,
                    |url, device_code| {
                        update.send_replace(json!({
                            "state": "running", "url": url, "device_code": device_code,
                            "needs_code": flow == LoginFlowKind::PasteCode,
                        }));
                        std::future::ready(Ok(()))
                    },
                )
                .await
            }
            .await;
            let failure = match &result {
                Ok((_, true)) => None,
                Ok((code, false)) => Some(format!("exit code {code}, login not confirmed")),
                Err(error) => Some(crate::local_log::diagnostic(error)),
            };
            if let Some(reason) = failure {
                let reason = kotoyose_runtime::login::sanitize_login_error(&reason, "unknown");
                crate::local_log::record(
                    &home,
                    crate::local_log::Event::LoginFailed {
                        provider,
                        reason: &reason,
                    },
                );
            }
            update.send_replace(match result {
                Ok((_, true)) => json!({"state": "succeeded"}),
                _ => json!({
                    "state": "failed",
                    "message": crate::messages::LOGIN_FAILED,
                    "command": crate::native_runner::declaration_login_command(&home, &id).ok(),
                }),
            });
        });
        sessions.insert(
            provider,
            Session {
                view,
                input: Some(input),
                task,
            },
        );
        initial
    }

    pub(super) async fn progress(&self, provider: &str) -> Option<Value> {
        self.0
            .lock()
            .await
            .get(provider)
            .map(|session| session.view.borrow().clone())
    }

    pub(super) async fn cancel(&self, provider: &str) -> Option<Value> {
        let mut sessions = self.0.lock().await;
        let session = sessions.get_mut(provider)?;
        if session.view.borrow()["state"] == "running" {
            session.task.abort();
            let _ = (&mut session.task).await;
            // 終了処理が先に完了していた場合はその結果を保持する。
            if session.view.borrow()["state"] == "running" {
                session.view.send_replace(json!({"state": "cancelled"}));
                session.input = None;
            }
        }
        Some(session.view.borrow().clone())
    }

    pub(super) async fn submit(&self, provider: &str, code: String) -> Option<()> {
        let mut sessions = self.0.lock().await;
        let session = sessions.get_mut(provider)?;
        if session.view.borrow()["needs_code"] != true {
            return None;
        }
        session.input.take()?.try_send(code).ok()?;
        session.view.send_if_modified(|view| {
            if view["state"] != "running" {
                return false;
            }
            view["needs_code"] = json!(false);
            true
        });
        Some(())
    }
}
