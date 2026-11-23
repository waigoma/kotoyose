use std::{
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use subtle::{Choice, ConstantTimeEq};
use tokio::{
    net::TcpListener,
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::{Instant, sleep_until, timeout},
};

use crate::{
    VERSION,
    control::Control,
    desktop::{Action, ActionError, Request as Command},
    local_log, policy,
    state::{self, Policy, Settings},
};

const IDLE: Duration = Duration::from_secs(600);
const CODE_TTL: Duration = Duration::from_secs(120);
const MAX_CONNECTIONS: usize = 16;
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
static SAVE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Default)]
struct Credentials {
    codes: Vec<(String, Instant)>,
    sessions: Vec<String>,
}

struct Access {
    host: String,
    origin: String,
    credentials: Mutex<Option<Credentials>>,
}

fn random_token() -> io::Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Access {
    fn new(port: u16) -> Self {
        let host = format!("127.0.0.1:{port}");
        Self {
            origin: format!("http://{host}"),
            host,
            credentials: Mutex::new(Some(Credentials::default())),
        }
    }

    fn issue(&self, now: Instant) -> io::Result<String> {
        let code = random_token()?;
        let mut credentials = self.credentials.lock().expect("UI credentials");
        let credentials = credentials.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        credentials.codes.retain(|(_, expiry)| *expiry > now);
        credentials.codes.push((code.clone(), now + CODE_TTL));
        Ok(code)
    }

    fn exchange(&self, code: &str, now: Instant) -> io::Result<Option<String>> {
        let mut credentials = self.credentials.lock().expect("UI credentials");
        let Some(credentials) = credentials.as_mut() else {
            return Ok(None);
        };
        credentials.codes.retain(|(_, expiry)| *expiry > now);
        let Some(index) = credentials
            .codes
            .iter()
            .position(|(entry, _)| bool::from(code.as_bytes().ct_eq(entry.as_bytes())))
        else {
            return Ok(None);
        };
        let session = random_token()?;
        credentials.codes.swap_remove(index);
        credentials.sessions.push(session.clone());
        Ok(Some(session))
    }

    fn accepts(&self, token: &str) -> bool {
        self.credentials
            .lock()
            .expect("UI credentials")
            .as_ref()
            .is_some_and(|credentials| {
                bool::from(
                    credentials
                        .sessions
                        .iter()
                        .fold(Choice::from(0), |valid, session| {
                            valid | token.as_bytes().ct_eq(session.as_bytes())
                        }),
                )
            })
    }

    fn close(&self) {
        self.credentials.lock().expect("UI credentials").take();
    }

    fn check(&self, request: &Request) -> Result<bool, StatusCode> {
        let headers = request.headers();
        if single(headers, header::HOST) != Some(&self.host)
            || request
                .uri()
                .authority()
                .is_some_and(|host| host.as_str() != self.host)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let path = request.uri().path();
        if !path.starts_with("/api/") && path != "/api" {
            return (request.method() == Method::GET)
                .then_some(false)
                .ok_or(StatusCode::METHOD_NOT_ALLOWED);
        }
        let exchange = path == "/api/session";
        if exchange {
            if request.method() != Method::POST {
                return Err(StatusCode::METHOD_NOT_ALLOWED);
            }
        } else {
            let token = single(headers, header::AUTHORIZATION)
                .and_then(|header| header.strip_prefix("Bearer "));
            if !token.is_some_and(|token| self.accepts(token)) {
                return Err(StatusCode::UNAUTHORIZED);
            }
        }
        match *request.method() {
            Method::GET => Ok(true),
            Method::POST => {
                if single(headers, header::ORIGIN) != Some(&self.origin) {
                    return Err(StatusCode::FORBIDDEN);
                }
                let mime = single(headers, header::CONTENT_TYPE)
                    .and_then(|value| value.split(';').next())
                    .map(str::trim);
                if !mime.is_some_and(|value| value.eq_ignore_ascii_case("application/json")) {
                    return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
                }
                Ok(!exchange)
            }
            _ => Err(StatusCode::METHOD_NOT_ALLOWED),
        }
    }
}

fn single(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let all = headers.get_all(name);
    let mut values = all.iter();
    let value = values.next()?.to_str().ok();
    if values.next().is_none() { value } else { None }
}

#[derive(Clone)]
struct Web {
    home: PathBuf,
    state: Arc<Control>,
    commands: mpsc::Sender<Command>,
    access: Arc<Access>,
    activity: watch::Sender<Instant>,
}

async fn guard(State(web): State<Web>, request: Request, next: Next) -> Response {
    let mut response = match web.access.check(&request) {
        Ok(authenticated) => {
            if authenticated {
                web.activity.send_replace(Instant::now());
            }
            timeout(Duration::from_secs(45), next.run(request))
                .await
                .unwrap_or_else(|_| {
                    ApiError::new(
                        StatusCode::REQUEST_TIMEOUT,
                        "設定画面の処理がタイムアウトしました。",
                    )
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

fn router(web: Web) -> Router {
    Router::new()
        .route("/", get(async || Html(include_str!("web/index.html"))))
        .route(
            "/console.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../../src/kotoyose/static/console/console.css"),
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
        .route(
            "/app.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("web/app.js"),
                )
            }),
        )
        .route("/api/status", get(status))
        .route("/api/session", post(exchange_session))
        .route("/api/policy", get(load_policy).post(save_policy))
        .route("/api/settings", get(settings).post(save_settings))
        .route("/api/logs", get(logs))
        .route("/api/enroll", post(enroll))
        .route("/api/action", post(action))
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

impl Server {
    pub async fn start(
        home: PathBuf,
        state: Arc<Control>,
        commands: mpsc::Sender<Command>,
    ) -> io::Result<Self> {
        let socket = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let access = Arc::new(Access::new(socket.local_addr()?.port()));
        let (activity, requests) = watch::channel(Instant::now());
        let (stop, stopped) = oneshot::channel();
        let web = Web {
            home,
            state,
            commands,
            access: access.clone(),
            activity: activity.clone(),
        };
        let task = tokio::spawn(serve(
            socket,
            router(web),
            access.clone(),
            requests,
            stopped,
        ));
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
            .map_err(|error| {
                ApiError::new(error.status(), "入力の形式またはサイズを確認してください。")
            })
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
        .map_err(|_| ApiError::internal("設定画面を開けません。"))?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "設定画面を開くコードが無効です。新しい URL で開き直してください。",
            )
        })?;
    web.activity.send_replace(now);
    let start_page = if crate::enrollment::needed(&web.home) {
        "enrollment"
    } else {
        "status"
    };
    Ok(Json(json!({ "token": token, "start_page": start_page })))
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
    Json(json!({ "link": state, "version": VERSION, "runner_bytes": bytes }))
}

async fn load_policy(State(web): State<Web>) -> Result<Json<policy::Versioned>, ApiError> {
    tokio::task::spawn_blocking(move || policy::load(&web.home))
        .await
        .map(Json)
        .map_err(|_| ApiError::internal("方針を読み込めません。"))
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
    let lock = SAVE_LOCK.lock().await;
    let home = web.home.clone();
    let expected = edit.revision.clone();
    let (contents, warnings) = tokio::task::spawn_blocking(move || {
        policy::check_revision(&home, &expected)?;
        policy::validate(&home, edit.policy)
    })
    .await
    .map_err(|_| ApiError::internal("方針を検証できません。"))?
    .map_err(|error| {
        let message = error.to_string();
        save_error(error, StatusCode::UNPROCESSABLE_ENTITY, message)
    })?;
    let applying = web.state.begin_policy_save();
    let revision = tokio::task::spawn_blocking(move || {
        // Keep the lock and publication with the write if the request goes away.
        let _lock = lock;
        let pending = applying;
        let revision = policy::save(&web.home, &edit.revision, &contents).map_err(|error| {
            save_error(
                error,
                StatusCode::INTERNAL_SERVER_ERROR,
                "policy.json を保存できません。".into(),
            )
        })?;
        pending.commit();
        local_log::record(&web.home, local_log::Event::PolicySaved);
        Ok::<_, ApiError>(revision)
    })
    .await
    .map_err(|_| ApiError::internal("policy.json を保存できません。"))??;
    Ok(Json(json!({ "revision": revision, "warnings": warnings })))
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
            "settings_error": settings.err().map(|_| "app.json を読み込めません。待機時間を入力して保存し直してください。"),
            "autostart": autostart,
            "autostart_error": autostart_error,
            "can_open_logs": cfg!(windows),
        }))
    })
    .await
    .map_err(|_| ApiError::internal("設定を読み込めません。"))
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
        let changed = previous.as_ref().ok().map(|s| s.runner_idle_seconds) != Some(seconds);
        let mut settings = previous.unwrap_or_default();
        settings.runner_idle_seconds = seconds;
        let revision = settings.save(&web.home, &edit.revision).map_err(|error| {
            save_error(
                error,
                StatusCode::INTERNAL_SERVER_ERROR,
                "app.json を保存できません。".into(),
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
    .map_err(|_| ApiError::internal("app.json を保存できません。"))?
}

async fn logs(State(web): State<Web>) -> Result<Json<Vec<String>>, ApiError> {
    let lines = tokio::task::spawn_blocking(move || local_log::tail(&web.home))
        .await
        .map_err(|_| ApiError::internal("ログを読み込めません。"))?
        .map_err(|_| ApiError::internal("ログを読み込めません。"))?;
    Ok(Json(lines))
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
struct Exit {
    restart: bool,
    #[serde(default)]
    interrupt: bool,
}

async fn action(
    State(web): State<Web>,
    Input(exit): Input<Exit>,
) -> Result<Json<serde_json::Value>, ApiError> {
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
    let (reply, result) = oneshot::channel();
    let result = match web.commands.try_send(Command::Action {
        action,
        interrupt,
        reply: Some(reply),
    }) {
        Ok(()) => result.await.unwrap_or(Err(ActionError::Unavailable)),
        Err(_) => Err(ActionError::Unavailable),
    };
    let message = result.map_err(|error| match error {
        ActionError::Busy => ApiError::new(
            StatusCode::CONFLICT,
            "実行中の仕事があります。状態を確認して操作し直してください。",
        ),
        ActionError::Unavailable => {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "アプリを操作できません。")
        }
        ActionError::Failed(error) => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error),
    })?;
    Ok(Json(json!({ "message": message })))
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
            .map_err(|_| ApiError::internal("自動起動を変更できません。"))?
            .map_err(|error| ApiError::internal(format!("{error:#}")))?;
        Ok(Json(json!({ "message": message.ui() })))
    }
    #[cfg(not(windows))]
    {
        let _ = setting.enabled;
        Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "自動起動は Windows で利用できます。",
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
            .map_err(|_| ApiError::internal("ログフォルダーを開けません。"))?
            .map_err(|error| ApiError::internal(format!("{error:#}")))?;
        Ok(Json(json!({})))
    }
    #[cfg(not(windows))]
    {
        let _ = web;
        Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "ログフォルダーは Windows で開けます。",
        ))
    }
}

#[cfg(test)]
mod tests;
