use std::path::Path;

use super::{ApiError, Input, Web};
use crate::{components, messages, native_runner};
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
            .map(|(argv, spec)| (argv, spec, None))
    } else {
        native_runner::declaration_login_status(&web.home, &provider)
            .ok()
            .map(|(argv, spec, login)| (argv, spec, Some(login)))
    };
    if let Some((argv, spec, login)) = status {
        if let Some(login) = login {
            view["command"] = json!(login);
        }
        if let Ok(state) = native_runner::login_status(&argv, &spec).await {
            view["state"] = json!(state);
            view.0
                .as_object_mut()
                .expect("login instructions object")
                .remove("message");
        }
    }
    if native_runner::auth_failures::requires_login(&web.home, &provider) {
        view["state"] = json!("login_required");
    }
    Ok(view)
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
