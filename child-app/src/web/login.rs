use std::{path::Path, process::Stdio, time::Duration};

use super::{ApiError, Input, Web};
use crate::{components, messages};
use axum::{
    Json,
    extract::{Path as RoutePath, State},
    http::StatusCode,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Start {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Code {
    code: String,
}

fn instructions(home: &Path, provider: &str) -> Result<Json<Value>, ApiError> {
    if components::provider(provider).is_none()
        && !crate::declarations::has_approval_file(home, provider)
    {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            messages::COMPONENT_UNKNOWN,
        ));
    }
    let command = match provider {
        "claude" => Some("claude auth login"),
        "codex" => Some("codex login"),
        "grok" => Some("grok login"),
        "cursor" => Some("agent login"),
        _ => None,
    };
    Ok(Json(json!({
        "state": "unsupported",
        "message": "Log in using the provider CLI in a terminal, then retry.",
        "command": command,
    })))
}

pub(super) async fn check(
    State(web): State<Web>,
    RoutePath(provider): RoutePath<String>,
    Input(_): Input<Start>,
) -> Result<Json<Value>, ApiError> {
    let mut view = instructions(&web.home, &provider)?;
    let status = if let Some(entry) = components::provider(&provider) {
        entry
            .login_status(&web.home)
            .map(|(argv, deadline)| (argv, deadline, None))
    } else {
        crate::native_runner::declaration_login_status(&web.home, &provider)
            .ok()
            .map(|(argv, deadline, login)| (argv, deadline, Some(login)))
    };
    if let Some((argv, deadline, login)) = status {
        if let Some(login) = login {
            view["command"] = json!(login);
        }
        if let Some(state) = checked_state(&argv, deadline).await {
            view["state"] = json!(state);
            view.0
                .as_object_mut()
                .expect("login instructions object")
                .remove("message");
        }
    }
    Ok(view)
}

async fn checked_state(argv: &[String], deadline: Duration) -> Option<&'static str> {
    let (binary, args) = argv.split_first()?;
    let mut command = components::command(Path::new(binary));
    command
        .args(args)
        .env_clear()
        .envs(crate::native_runner::probe_env())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let exit = tokio::time::timeout(deadline, command.status())
        .await
        .ok()?
        .ok()?;
    exit.code()
        .map(|code| if code == 0 { "logged_in" } else { "logged_out" })
}

pub(super) async fn start(
    State(web): State<Web>,
    RoutePath(provider): RoutePath<String>,
    Input(_): Input<Start>,
) -> Result<Json<Value>, ApiError> {
    instructions(&web.home, &provider)
}

pub(super) async fn progress(
    State(web): State<Web>,
    RoutePath(provider): RoutePath<String>,
) -> Result<Json<Value>, ApiError> {
    instructions(&web.home, &provider)
}

pub(super) async fn cancel(
    State(web): State<Web>,
    RoutePath(provider): RoutePath<String>,
) -> Result<Json<Value>, ApiError> {
    instructions(&web.home, &provider)
}

pub(super) async fn submit_code(Input(input): Input<Code>) -> Result<Json<()>, ApiError> {
    let message = if input.code.is_empty()
        || input.code.len() > 512
        || !input.code.bytes().all(|byte| byte.is_ascii_graphic())
    {
        messages::LOGIN_CODE_INVALID
    } else {
        messages::LOGIN_NOT_WAITING
    };
    Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, message))
}
