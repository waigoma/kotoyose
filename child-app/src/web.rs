use std::{io, path::PathBuf, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{
        DefaultBodyLimit, FromRequest, Path, Query, Request, State, rejection::QueryRejection,
    },
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use kotoyose_protocol::FolderListResult;
use kotoyose_runtime::folders::{self, FolderError};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use tokio::{
    net::TcpListener,
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::{Instant, sleep_until, timeout},
};

use crate::{
    VERSION, components,
    control::Control,
    desktop::{Action, ActionError, Request as Command},
    local_log, messages, policy,
    state::{self, InstallSource, Policy, SAVE_LOCK, Settings},
};

mod access;
mod confirmation;
mod declaration_routes;
mod login;
mod login_sessions;

use access::{Access, bearer_token, random_token, single};

const IDLE: Duration = Duration::from_secs(600);
const MAX_CONNECTIONS: usize = 16;
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

#[derive(Clone)]
struct Web {
    home: PathBuf,
    state: Arc<Control>,
    commands: mpsc::Sender<Command>,
    access: Arc<Access>,
    activity: watch::Sender<Instant>,
    confirmations: Arc<confirmation::Confirmations>,
    logins: Arc<login_sessions::Sessions>,
}

async fn guard(State(web): State<Web>, request: Request, next: Next) -> Response {
    let mut response = match web.access.check(&request) {
        Ok(authenticated) => {
            if authenticated {
                web.activity.send_replace(Instant::now());
            }
            let path = request.uri().path();
            let declarations = path.starts_with("/api/provider-declarations/")
                || path == "/api/provider-declarations";
            let running_installer = declarations
                && request.method() == Method::POST
                && (path.ends_with("/install") || path.ends_with("/update"));
            let deadline = Duration::from_secs(if running_installer {
                280
            } else if path.starts_with("/api/login/status/") {
                // 宣言の status コマンドには最大 120 秒が許可される。
                125
            } else if declarations {
                95
            } else {
                45
            });
            timeout(deadline, next.run(request))
                .await
                .unwrap_or_else(|_| {
                    ApiError::new(StatusCode::REQUEST_TIMEOUT, messages::WEB_TIMEOUT)
                        .into_response()
                })
        }
        Err(error) => error.into_response(),
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, CSP),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

const CONSOLE_MODULES: &[(&str, &str)] = &[
    (
        "/js/console/core/dom.js",
        include_str!("../../assets/console/js/core/dom.js"),
    ),
    (
        "/js/console/core/format.js",
        include_str!("../../assets/console/js/core/format.js"),
    ),
    (
        "/js/console/core/tag-view.js",
        include_str!("../../assets/console/js/core/tag-view.js"),
    ),
    (
        "/js/console/components/badge.js",
        include_str!("../../assets/console/js/components/badge.js"),
    ),
    (
        "/js/console/components/card.js",
        include_str!("../../assets/console/js/components/card.js"),
    ),
    (
        "/js/console/components/states.js",
        include_str!("../../assets/console/js/components/states.js"),
    ),
    (
        "/js/console/components/confirm.js",
        include_str!("../../assets/console/js/components/confirm.js"),
    ),
    (
        "/js/console/components/form.js",
        include_str!("../../assets/console/js/components/form.js"),
    ),
    (
        "/js/console/components/folder-browser.js",
        include_str!("../../assets/console/js/components/folder-browser.js"),
    ),
    (
        "/js/console/components/folder-dialog.js",
        include_str!("../../assets/console/js/components/folder-dialog.js"),
    ),
    (
        "/js/console/components/kv-editor.js",
        include_str!("../../assets/console/js/components/kv-editor.js"),
    ),
    (
        "/js/console/components/list-editor.js",
        include_str!("../../assets/console/js/components/list-editor.js"),
    ),
    (
        "/js/console/components/page.js",
        include_str!("../../assets/console/js/components/page.js"),
    ),
    (
        "/js/console/components/settings-parts.js",
        include_str!("../../assets/console/js/components/settings-parts.js"),
    ),
];

const CHILD_MODULES: &[(&str, &str)] = &[
    ("/js/main.js", include_str!("web/js/main.js")),
    ("/js/folders.js", include_str!("web/js/folders.js")),
    (
        "/js/providers/login.js",
        include_str!("web/js/providers/login.js"),
    ),
    (
        "/js/providers/declaration-card.js",
        include_str!("web/js/providers/declaration-card.js"),
    ),
    (
        "/js/pages/providers.js",
        include_str!("web/js/pages/providers.js"),
    ),
    (
        "/js/providers/detail.js",
        include_str!("web/js/providers/detail.js"),
    ),
    (
        "/js/providers/list.js",
        include_str!("web/js/providers/list.js"),
    ),
    (
        "/js/providers/status.js",
        include_str!("web/js/providers/status.js"),
    ),
    (
        "/js/providers/names.js",
        include_str!("web/js/providers/names.js"),
    ),
    (
        "/js/providers/store.js",
        include_str!("web/js/providers/store.js"),
    ),
    (
        "/js/pages/overview.js",
        include_str!("web/js/pages/overview.js"),
    ),
    ("/js/nav.js", include_str!("web/js/nav.js")),
    (
        "/js/pages/connection.js",
        include_str!("web/js/pages/connection.js"),
    ),
    (
        "/js/pages/settings.js",
        include_str!("web/js/pages/settings.js"),
    ),
    (
        "/js/pages/workspace.js",
        include_str!("web/js/pages/workspace.js"),
    ),
    ("/js/session.js", include_str!("web/js/session.js")),
    ("/js/status.js", include_str!("web/js/status.js")),
    ("/js/text.js", include_str!("web/js/text.js")),
    ("/js/view.js", include_str!("web/js/view.js")),
];

fn router(web: Web) -> Router {
    let mut app = Router::new();
    for &(path, source) in CHILD_MODULES.iter().chain(CONSOLE_MODULES) {
        app = app.route(
            path,
            get(async move || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    source,
                )
            }),
        );
    }
    app.route("/", get(async || Html(include_str!("web/index.html"))))
        .route(
            "/console.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    // assets/console/console.css の @import と同じ順に連結する (tests/console_css_bundle.mjs で照合)。
                    concat!(
                        include_str!("../../assets/console/css/tokens.css"),
                        include_str!("../../assets/console/css/base.css"),
                        include_str!("../../assets/console/css/components.css"),
                        include_str!("../../assets/console/css/pages/login.css"),
                        include_str!("../../assets/console/css/pages/dashboard.css"),
                        include_str!("../../assets/console/css/pages/providers.css"),
                        include_str!("../../assets/console/css/pages/endpoint.css"),
                        include_str!("../../assets/console/css/pages/usage.css"),
                        include_str!("../../assets/console/css/pages/executions.css"),
                        include_str!("../../assets/console/css/pages/chat.css"),
                        include_str!("../../assets/console/css/pages/chat-panels.css"),
                        include_str!("../../assets/console/css/pages/library.css"),
                        include_str!("../../assets/console/css/pages/sources.css"),
                        include_str!("../../assets/console/css/pages/updates.css"),
                    ),
                )
            }),
        )
        .route(
            "/favicon.svg",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../../assets/console/brand/kotoyose.svg"),
                )
            }),
        )
        .route(
            "/style.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("web/style.css"),
                )
            }),
        )
        .route("/api/status", get(status))
        .route("/api/session", post(exchange_session))
        .route("/api/policy", get(load_policy).post(save_policy))
        .route("/api/folders", get(list_folders))
        .route("/api/settings", get(settings).post(save_settings))
        .route("/api/host-mcp", get(host_mcps).post(edit_host_mcp))
        .route("/api/components", get(component_status))
        .route("/api/components/check", get(check_components))
        .merge(declaration_routes::routes())
        .route("/api/login/status/{provider}", post(login::check))
        .route(
            "/api/login/{provider}",
            get(login::progress)
                .post(login::start)
                .delete(login::cancel),
        )
        .route("/api/login/{provider}/code", post(login::submit_code))
        .route("/api/logs", get(logs))
        .route("/api/enroll", post(enroll))
        .route("/api/action", post(action))
        .route("/api/update", get(update_progress).post(update_app))
        .route("/api/autostart", post(autostart))
        .route("/api/open-logs", post(open_logs))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .layer(middleware::from_fn_with_state(web.clone(), guard))
        .with_state(web)
}

pub struct Server {
    access: Arc<Access>,
    activity: watch::Sender<Instant>,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

struct PublishedPort(PathBuf);

impl Drop for PublishedPort {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Server {
    pub(super) async fn start(
        home: PathBuf,
        state: Arc<Control>,
        commands: mpsc::Sender<Command>,
    ) -> io::Result<Self> {
        let socket = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let port = socket.local_addr()?.port();
        let port_file = home.join(state::SETTINGS_PORT_FILE);
        state::replace_checked(
            &port_file,
            port.to_string().as_bytes(),
            state::protect_secret,
            || Ok(()),
        )
        .map_err(io::Error::other)?;
        let published_port = PublishedPort(port_file);
        let access = Arc::new(Access::new(port));
        let (activity, requests) = watch::channel(Instant::now());
        let (stop, stopped) = oneshot::channel();
        let web = Web {
            home,
            state,
            commands,
            access: access.clone(),
            activity: activity.clone(),
            confirmations: Arc::default(),
            logins: Arc::default(),
        };
        let server_access = access.clone();
        let task = tokio::spawn(async move {
            let _published_port = published_port;
            serve(socket, router(web), server_access, requests, stopped).await;
        });
        Ok(Self {
            access,
            activity,
            stop: Some(stop),
            task,
        })
    }

    pub fn open(&self) -> io::Result<String> {
        let now = Instant::now();
        let code = self.access.issue(now)?;
        self.activity.send_replace(now);
        Ok(format!("{}/#{code}", self.access.origin))
    }

    pub fn finished(&self) -> bool {
        self.task.is_finished()
    }

    pub async fn wait(&mut self) {
        let _ = (&mut self.task).await;
    }

    pub async fn finish(mut self) {
        let _ = self.stop.take().expect("UI stop sender").send(());
        self.wait().await;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.access.close();
        self.task.abort();
    }
}

async fn serve(
    socket: TcpListener,
    app: Router,
    access: Arc<Access>,
    mut activity: watch::Receiver<Instant>,
    mut stopping: oneshot::Receiver<()>,
) {
    let mut clients = JoinSet::new();
    let graceful = loop {
        let deadline = *activity.borrow_and_update() + IDLE;
        tokio::select! {
            biased;
            _ = &mut stopping => break true,
            _ = activity.changed() => {},
            _ = sleep_until(deadline) => break false,
            _ = clients.join_next(), if !clients.is_empty() => {},
            client = socket.accept(), if clients.len() < MAX_CONNECTIONS => {
                let Ok((stream, _)) = client else { break false };
                let service = TowerToHyperService::new(app.clone());
                clients.spawn(async move {
                    let _ = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(5))
                        .max_buf_size(16 * 1024)
                        .keep_alive(false)
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        }
    };
    access.close();
    drop(socket);
    if graceful {
        let _ = timeout(Duration::from_secs(1), async {
            while clients.join_next().await.is_some() {}
        })
        .await;
    }
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

struct Input<T>(T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for Input<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        Json::<T>::from_request(request, state)
            .await
            .map(|Json(value)| Self(value))
            .map_err(|error| ApiError::new(error.status(), messages::INVALID_INPUT))
    }
}

#[derive(Deserialize)]
struct SessionCode {
    code: String,
}

async fn exchange_session(
    State(web): State<Web>,
    Input(input): Input<SessionCode>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let now = Instant::now();
    let token = web
        .access
        .exchange(&input.code, now)
        .map_err(|_| ApiError::internal(messages::SETTINGS_OPEN))?
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, messages::INVALID_CODE))?;
    web.activity.send_replace(now);
    Ok(Json(json!({ "token": token })))
}

async fn status(State(web): State<Web>) -> Json<serde_json::Value> {
    let state = web.state.status();
    let bytes = match state.memory.clone() {
        Some(probe) => tokio::task::spawn_blocking(move || probe())
            .await
            .ok()
            .flatten(),
        None => (!state.runner).then_some(0),
    };
    let update = web.state.update.view();
    let restart_needed = update.phase == crate::update::Phase::Deferred
        || crate::update::installed_change().is_some();
    let name = state::Host::load(&web.home).ok().map(|host| host.name);
    Json(json!({
        "name": name, "link": state, "version": VERSION, "runner_bytes": bytes,
        "build_id": crate::update::build_id(), "update": update,
        "can_update": crate::update::can_update(), "restart_needed": restart_needed,
        "enrolled": !crate::enrollment::needed(&web.home),
    }))
}

async fn policy_adapters(
    home: &std::path::Path,
) -> Result<(Vec<String>, Option<String>), ApiError> {
    let (mut adapters, warning) = match state::available_adapters(home).await {
        Ok(adapters) => (adapters, None),
        Err(components::AvailabilityError::Busy) => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                messages::COMPONENT_BUSY,
            ));
        }
    };
    adapters.extend(
        crate::declarations::installed_providers(home.to_owned())
            .await
            .iter()
            .filter_map(|row| row["provider"].as_str().map(str::to_owned)),
    );
    Ok((adapters, warning))
}

async fn load_policy(State(web): State<Web>) -> Result<Json<policy::Versioned>, ApiError> {
    let (available, warning) = policy_adapters(&web.home).await?;
    tokio::task::spawn_blocking(move || {
        let mut policy = policy::load(&web.home, available);
        policy.warnings.extend(warning);
        policy
    })
    .await
    .map(Json)
    .map_err(|_| ApiError::internal(messages::POLICY_LOAD))
}

#[derive(Deserialize)]
struct PolicyEdit {
    revision: String,
    policy: Policy,
}

fn save_error(error: anyhow::Error, status: StatusCode, message: String) -> ApiError {
    if error.is::<state::Conflict>() {
        ApiError::new(StatusCode::CONFLICT, error.to_string())
    } else {
        ApiError::new(status, message)
    }
}

async fn save_policy(
    State(web): State<Web>,
    Input(edit): Input<PolicyEdit>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (available, warning) = policy_adapters(&web.home).await?;
    let lock = SAVE_LOCK.lock().await;
    let home = web.home.clone();
    let expected = edit.revision.clone();
    let (contents, mut warnings) = tokio::task::spawn_blocking(move || {
        policy::check_revision(&home, &expected)?;
        policy::validate(&home, edit.policy, available)
    })
    .await
    .map_err(|_| ApiError::internal(messages::POLICY_VALIDATE))?
    .map_err(|error| {
        let message = error.to_string();
        save_error(error, StatusCode::UNPROCESSABLE_ENTITY, message)
    })?;
    warnings.extend(warning);
    let applying = web.state.begin_policy_save();
    let revision = tokio::task::spawn_blocking(move || {
        // Keep the lock and publication with the write if the request goes away.
        let _lock = lock;
        let pending = applying;
        let revision = policy::save(&web.home, &edit.revision, &contents).map_err(|error| {
            save_error(
                error,
                StatusCode::INTERNAL_SERVER_ERROR,
                messages::POLICY_SAVE.into(),
            )
        })?;
        pending.commit();
        local_log::record(&web.home, local_log::Event::PolicySaved);
        Ok::<_, ApiError>(revision)
    })
    .await
    .map_err(|_| ApiError::internal(messages::POLICY_SAVE))??;
    Ok(Json(json!({ "revision": revision, "warnings": warnings })))
}

async fn host_mcps(State(web): State<Web>) -> Result<Json<serde_json::Value>, ApiError> {
    tokio::task::spawn_blocking(move || {
        let catalog = crate::host_mcp::catalog(&web.home);
        let approved = crate::host_mcp::approved(&web.home, &catalog.fingerprint);
        Json(
            json!({"enabled": cfg!(target_os = "linux"), "catalog": catalog, "approved": approved}),
        )
    })
    .await
    .map_err(|_| ApiError::internal("Could not load host MCP publications."))
}

async fn edit_host_mcp(
    State(web): State<Web>,
    Input(edit): Input<crate::host_mcp::Edit>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let lock = SAVE_LOCK.lock().await;
    tokio::task::spawn_blocking(move || {
        let _lock = lock;
        crate::host_mcp::edit(&web.home, edit)
    })
    .await
    .map_err(|_| ApiError::internal("Could not save MCP approval."))?
    .map_err(|error| ApiError::new(StatusCode::CONFLICT, error.to_string()))?;
    Ok(Json(json!({"saved": true})))
}

async fn settings(State(web): State<Web>) -> Result<Json<serde_json::Value>, ApiError> {
    tokio::task::spawn_blocking(move || {
        let (revision, settings) = state::settings_revision(&web.home);
        #[cfg(windows)]
        let (autostart, autostart_error) = match crate::autostart::enabled() {
            Ok(enabled) => (Some(enabled), None),
            Err(error) => (None, Some(error.to_string())),
        };
        #[cfg(not(windows))]
        let (autostart, autostart_error): (Option<bool>, Option<String>) = (None, None);
        Json(json!({
            "revision": revision,
            "runner_idle_seconds": settings.as_ref().ok().map(|s| s.runner_idle_seconds),
            "settings_error": settings.err().map(|_| messages::SETTINGS_READ),
            "autostart": autostart,
            "autostart_error": autostart_error,
            "can_open_logs": cfg!(windows),
        }))
    })
    .await
    .map_err(|_| ApiError::internal(messages::SETTINGS_LOAD))
}

#[derive(Deserialize)]
struct SettingsEdit {
    revision: String,
    #[serde(flatten)]
    settings: Settings,
}

async fn save_settings(
    State(web): State<Web>,
    Input(edit): Input<SettingsEdit>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let lock = SAVE_LOCK.lock().await;
    tokio::task::spawn_blocking(move || {
        let _lock = lock;
        let (current, previous) = state::settings_revision(&web.home);
        if current != edit.revision {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                state::Conflict.to_string(),
            ));
        }
        let seconds = edit.settings.runner_idle_seconds;
        let mut settings = previous.map_err(|_| {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, messages::SETTINGS_READ)
        })?;
        let changed = settings.runner_idle_seconds != seconds;
        settings.runner_idle_seconds = seconds;
        let revision = settings.save(&web.home, &edit.revision).map_err(|error| {
            save_error(
                error,
                StatusCode::INTERNAL_SERVER_ERROR,
                messages::SETTINGS_SAVE.into(),
            )
        })?;
        if changed {
            web.state.update_idle(Duration::from_secs(seconds.into()));
            local_log::record(&web.home, local_log::Event::IdleSaved);
        }
        Ok(Json(
            json!({ "revision": revision, "runner_idle_seconds": seconds }),
        ))
    })
    .await
    .map_err(|_| ApiError::internal(messages::SETTINGS_SAVE))?
}

async fn component_status(State(web): State<Web>) -> Json<components::Status> {
    Json(components::status(&web.home, components::ProbeMode::Status).await)
}

async fn check_components(State(web): State<Web>) -> Json<components::Status> {
    Json(components::status(&web.home, components::ProbeMode::Check).await)
}

async fn logs(State(web): State<Web>) -> Result<Json<Vec<String>>, ApiError> {
    let lines = tokio::task::spawn_blocking(move || local_log::tail(&web.home))
        .await
        .map_err(|_| ApiError::internal(messages::LOGS_LOAD))?
        .map_err(|_| ApiError::internal(messages::LOGS_LOAD))?;
    Ok(Json(lines))
}

#[derive(Deserialize)]
struct FolderQuery {
    path: Option<PathBuf>,
}

async fn list_folders(
    query: Result<Query<FolderQuery>, QueryRejection>,
) -> Result<Json<FolderListResult>, ApiError> {
    let Query(query) =
        query.map_err(|error| ApiError::new(error.status(), messages::INVALID_INPUT))?;
    let result = tokio::task::spawn_blocking(move || {
        let path = query
            .path
            .or_else(std::env::home_dir)
            .ok_or_else(|| ApiError::internal(messages::FOLDERS_HOME_UNAVAILABLE))?;
        let raw = path.as_os_str().to_string_lossy();
        if raw.starts_with("//") || raw.starts_with(r"\\") {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                messages::FOLDERS_UNC_UNSUPPORTED,
            ));
        }
        #[cfg(windows)]
        if !matches!(
            path.components().next(),
            Some(std::path::Component::Prefix(prefix))
                if matches!(prefix.kind(), std::path::Prefix::Disk(_))
        ) {
            return Err(folder_api_error(FolderError::NotAbsolute));
        }
        let root = path
            .ancestors()
            .last()
            .filter(|root| root.is_absolute())
            .ok_or_else(|| folder_api_error(FolderError::NotAbsolute))?;
        folders::list_dir(Some(&path), &[root.to_path_buf()]).map_err(folder_api_error)
    })
    .await
    .map_err(|_| ApiError::internal(messages::FOLDERS_TASK_FAILED))??;
    Ok(Json(result))
}

fn folder_api_error(error: FolderError) -> ApiError {
    let status = match error {
        FolderError::NotAbsolute | FolderError::ParentSegment | FolderError::NotDirectory => {
            StatusCode::BAD_REQUEST
        }
        FolderError::OutsideRoots => StatusCode::FORBIDDEN,
        FolderError::NotFound => StatusCode::NOT_FOUND,
        FolderError::Io => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError::new(status, error.to_string())
}

#[derive(Deserialize)]
struct Enrollment {
    code: String,
    name: String,
    #[serde(default)]
    interrupt: bool,
}

async fn enroll(
    State(web): State<Web>,
    Input(edit): Input<Enrollment>,
) -> Result<Json<serde_json::Value>, ApiError> {
    request_action(
        &web,
        Action::Enroll {
            name: edit.name.trim().to_owned(),
            code: edit.code.trim().to_owned(),
        },
        edit.interrupt,
    )
    .await
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Update {
    Download { sha256: String, defer: bool },
    Interrupt,
    Acknowledge,
}

async fn update_progress(State(web): State<Web>) -> Response {
    update_stream(web.state, StatusCode::OK)
}

fn update_stream(state: Arc<Control>, status: StatusCode) -> Response {
    use crate::update::Phase;
    use tokio::sync::broadcast::error::RecvError;

    let views = state.update.views();
    let initial = Some(state.update.view());
    let stream = futures_util::stream::unfold(
        (views, initial, false),
        |(mut views, initial, done)| async move {
            if done {
                return None;
            }
            let view = match initial {
                Some(view) => view,
                None => loop {
                    match views.recv().await {
                        Ok(view) => break view,
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => return None,
                    }
                },
            };
            let done =
                matches!(view.phase, Phase::Idle | Phase::Deferred) || view.expected_shutdown;
            let mut line = serde_json::to_vec(&view).expect("serializable update status");
            line.push(b'\n');
            Some((Ok::<_, io::Error>(Bytes::from(line)), (views, None, done)))
        },
    );
    (
        status,
        [(header::CONTENT_TYPE, "application/x-ndjson; charset=utf-8")],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn update_app(
    State(web): State<Web>,
    headers: HeaderMap,
    Input(request): Input<Update>,
) -> Result<Response, ApiError> {
    let accepted = match request {
        Update::Download { sha256, defer } => web.state.update.request(&web.home, &sha256, defer),
        Update::Interrupt => web.state.update.activate(true),
        Update::Acknowledge => {
            web.state.update.acknowledge_shutdown();
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
    };
    if !accepted {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            messages::UPDATE_UNAVAILABLE,
        ));
    }
    if single(&headers, header::ACCEPT) == Some("application/x-ndjson") {
        return Ok(update_stream(web.state, StatusCode::ACCEPTED));
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

#[derive(Deserialize)]
struct Exit {
    restart: bool,
    #[serde(default)]
    interrupt: bool,
}

async fn action(
    State(web): State<Web>,
    Input(exit): Input<Exit>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if exit.restart
        && web.state.update.view().phase != crate::update::Phase::Deferred
        && crate::update::installed_change().is_none()
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            messages::RESTART_UNNEEDED,
        ));
    }
    request_action(
        &web,
        Action::Exit {
            restart: exit.restart,
        },
        exit.interrupt,
    )
    .await
}

async fn request_action(
    web: &Web,
    action: Action,
    interrupt: bool,
) -> Result<Json<serde_json::Value>, ApiError> {
    let message = desktop_action(web, action, interrupt).await?;
    Ok(Json(json!({ "message": message })))
}

async fn desktop_action(web: &Web, action: Action, interrupt: bool) -> Result<String, ApiError> {
    let (reply, result) = oneshot::channel();
    let result = match web.commands.try_send(Command::Action {
        action,
        interrupt,
        reply: Some(reply),
    }) {
        Ok(()) => result.await.unwrap_or(Err(ActionError::Unavailable)),
        Err(_) => Err(ActionError::Unavailable),
    };
    result.map_err(|error| match error {
        ActionError::Busy => ApiError::new(StatusCode::CONFLICT, messages::WORK_ACTIVE),
        ActionError::Unavailable => {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, messages::APP_UNAVAILABLE)
        }
        ActionError::Failed(error) => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error),
    })
}

#[derive(Deserialize)]
struct Autostart {
    enabled: bool,
}

async fn autostart(Input(setting): Input<Autostart>) -> Result<Json<serde_json::Value>, ApiError> {
    #[cfg(windows)]
    {
        let message = tokio::task::spawn_blocking(move || crate::autostart::set(setting.enabled))
            .await
            .map_err(|_| ApiError::internal(messages::AUTOSTART_CHANGE))?
            .map_err(|error| ApiError::internal(format!("{error:#}")))?;
        Ok(Json(json!({ "message": message.ui() })))
    }
    #[cfg(not(windows))]
    {
        let _ = setting.enabled;
        Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            messages::AUTOSTART_WINDOWS,
        ))
    }
}

async fn open_logs(
    State(web): State<Web>,
    Input(_): Input<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    #[cfg(windows)]
    {
        let folder = local_log::folder(&web.home);
        tokio::task::spawn_blocking(move || crate::tray::open_folder(&folder))
            .await
            .map_err(|_| ApiError::internal(messages::LOGS_OPEN))?
            .map_err(|error| ApiError::internal(format!("{error:#}")))?;
        Ok(Json(json!({})))
    }
    #[cfg(not(windows))]
    {
        let _ = web;
        Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            messages::LOGS_WINDOWS,
        ))
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[tokio::test]
async fn declaration_routes_require_local_session_and_source_updates_policy() {
    use tower::ServiceExt;

    let home = tempfile::tempdir().unwrap();
    let access = Arc::new(Access::new(43210));
    let state = Arc::new(Control::new(|| {}));
    let (commands, _) = mpsc::channel(1);
    let (activity, _) = watch::channel(Instant::now());
    let app = router(Web {
        home: home.path().to_owned(),
        state: state.clone(),
        commands,
        access: access.clone(),
        activity,
        confirmations: Arc::default(),
        logins: Arc::default(),
    });
    let now = Instant::now();
    let token = access
        .exchange(&access.issue(now).unwrap(), now)
        .unwrap()
        .unwrap();
    for (method, action, body, expected) in [
        (
            Method::PUT,
            "source",
            json!({"source":"pinned"}),
            StatusCode::OK,
        ),
        (Method::POST, "check", json!({}), StatusCode::OK),
        (
            Method::POST,
            "install",
            json!({"sha256":"ab".repeat(32), "mode":"official"}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            Method::POST,
            "update",
            json!({"sha256":"ab".repeat(32)}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        for (authorization, origin, status) in [
            (
                "Bearer invalid".into(),
                access.origin.as_str(),
                StatusCode::UNAUTHORIZED,
            ),
            (
                format!("Bearer {token}"),
                "http://elsewhere.invalid",
                StatusCode::FORBIDDEN,
            ),
            (format!("Bearer {token}"), access.origin.as_str(), expected),
        ] {
            let request = Request::builder()
                .method(method.clone())
                .uri(format!("/api/provider-declarations/codex-cli/{action}"))
                .header(header::HOST, &access.host)
                .header(header::AUTHORIZATION, authorization)
                .header(header::ORIGIN, origin)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            assert_eq!(app.clone().oneshot(request).await.unwrap().status(), status);
        }
    }
    assert_eq!(
        Settings::load(home.path()).unwrap().provider_installs["codex-cli"].source,
        InstallSource::Pinned
    );
    assert_eq!(state.changes().borrow().policy, 1);
}
