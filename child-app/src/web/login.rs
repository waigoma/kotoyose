use kotoyose_protocol::LoginState;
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

fn local_spec(home: &Path, provider: &str) -> Option<kotoyose_runtime::login::LoginSpec> {
    components::provider(provider)
        .and_then(|entry| entry.login_spec())
        .or_else(|| {
            crate::declarations::has_approval_file(home, provider)
                .then(|| native_runner::login::declaration_spec(provider))
                .flatten()
        })
}

fn terminal(home: &Path, provider: &str) -> Result<Json<Value>, ApiError> {
    if components::provider(provider).is_none()
        && !crate::declarations::has_approval_file(home, provider)
    {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            messages::COMPONENT_UNKNOWN,
        ));
    }
    let command = native_runner::declaration_login_command(home, provider).ok();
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
    if let Some(spec) = local_spec(&web.home, &provider) {
        let session = web.logins.progress(spec.provider).await;
        if let Some(view) = &session
            && view["state"] == "running"
        {
            return Ok(Json(view.clone()));
        }
        let state = if web
            .state
            .auth_failures
            .requires_login(&web.home, spec.provider)
        {
            LoginState::LoginRequired
        } else if !native_runner::login::supports_local_status(&spec) {
            if session.is_some_and(|view| view["state"] == "succeeded") {
                LoginState::LoggedIn
            } else {
                LoginState::Unknown
            }
        } else {
            native_runner::login::check_local(&web.home, &provider, &spec)
                .await
                .unwrap_or(LoginState::Unknown)
        };
        return Ok(Json(json!({"state": state})));
    }

    let mut view = terminal(&web.home, &provider)?;
    if let Ok((argv, spec)) = native_runner::declaration_login_status(&web.home, &provider)
        && let Ok(state) = native_runner::login_status(&argv, &spec).await
    {
        view["state"] = json!(state);
        view.0.as_object_mut().unwrap().remove("message");
    }
    if web.state.auth_failures.requires_login(&web.home, &provider) {
        view["state"] = json!(LoginState::LoginRequired);
    }
    Ok(view)
}

pub(super) async fn start(
    State(web): State<Web>,
    RoutePath(provider): RoutePath<String>,
    Input(_): Input<Start>,
) -> Result<Json<Value>, ApiError> {
    if let Some(spec) = local_spec(&web.home, &provider) {
        let command = native_runner::login::local_command(&web.home, &provider, &spec);
        return Ok(Json(
            web.logins
                .start(
                    web.home,
                    provider,
                    spec,
                    command,
                    web.state.auth_failures.clone(),
                )
                .await,
        ));
    }
    terminal(&web.home, &provider)
}

pub(super) async fn progress(
    State(web): State<Web>,
    RoutePath(provider): RoutePath<String>,
) -> Result<Json<Value>, ApiError> {
    if let Some(spec) = local_spec(&web.home, &provider) {
        return Ok(Json(
            web.logins
                .progress(spec.provider)
                .await
                .unwrap_or_else(|| json!({"state": LoginState::Unknown})),
        ));
    }
    terminal(&web.home, &provider)
}

pub(super) async fn cancel(
    State(web): State<Web>,
    RoutePath(provider): RoutePath<String>,
) -> Result<Json<Value>, ApiError> {
    if let Some(spec) = local_spec(&web.home, &provider) {
        return Ok(Json(
            web.logins
                .cancel(spec.provider)
                .await
                .unwrap_or_else(|| json!({"state": LoginState::Unknown})),
        ));
    }
    terminal(&web.home, &provider)
}

pub(super) async fn submit_code(
    State(web): State<Web>,
    RoutePath(provider): RoutePath<String>,
    Input(input): Input<Code>,
) -> Result<Json<()>, ApiError> {
    if input.code.is_empty()
        || input.code.len() > 512
        || !input.code.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            messages::LOGIN_CODE_INVALID,
        ));
    }
    if let Some(spec) = local_spec(&web.home, &provider)
        && web.logins.submit(spec.provider, input.code).await.is_some()
    {
        return Ok(Json(()));
    }
    Err(ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        messages::LOGIN_NOT_WAITING,
    ))
}
