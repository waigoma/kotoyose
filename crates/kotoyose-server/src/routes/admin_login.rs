use super::{admin_providers, chat::require_admin_csrf};
use crate::{auth::RequireAdmin, child_hub::LoginRelay, error::AppError, state::AppState};
use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, request::Parts},
    response::{IntoResponse, Response},
};
use kotoyose_domain::{AuthConfig, Connection, Placement};
use kotoyose_runtime::login::{
    InteractiveLogin, LoginFlowKind, LoginSpec, extract_allowed_url, extract_claude_setup_token,
    extract_user_code, login_spec, sanitize_login_error, validate_login_code,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, mpsc, oneshot, watch};

const RETENTION: Duration = Duration::from_secs(600);

#[derive(Clone, Serialize)]
pub(crate) struct Snapshot {
    session_id: String,
    connection_id: String,
    flow: LoginFlowKind,
    status: String,
    url: Option<String>,
    user_code: Option<String>,
    message: Option<String>,
    error: Option<String>,
}
impl Snapshot {
    fn active(&self) -> bool {
        matches!(
            self.status.as_str(),
            "starting" | "awaiting_user" | "awaiting_code"
        )
    }
}

enum Input {
    Code(String, oneshot::Sender<bool>),
    Cancel(oneshot::Sender<()>),
}
pub(crate) struct LoginSession {
    snapshot: watch::Sender<Snapshot>,
    input: mpsc::Sender<Input>,
    created: Instant,
}
pub(crate) type LoginSessions = Mutex<HashMap<String, Arc<LoginSession>>>;

/// Admin + CSRF で接続ごとに 1 件の対話ログインを開始する。秘密値は応答に含めない。
pub async fn start(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    parts: Parts,
) -> Result<Response, AppError> {
    require_admin_csrf(&parts)?;
    let config = state.config.read().await;
    let conn = config.connections.get(&id).cloned().ok_or_else(not_found)?;
    let place = admin_providers::place(&config, &id, &conn);
    drop(config);
    if !matches!(conn.auth, AuthConfig::Subscription { .. }) || place == Placement::Isolated {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "interactive login requires a local or child subscription connection",
        ));
    }
    let provider = admin_providers::provider(&conn);
    let setup_token = place == Placement::Local
        && provider == "claude"
        && matches!(
            conn.auth,
            AuthConfig::Subscription {
                config_dir: None,
                home: None
            }
        );
    let spec = login_spec(provider, setup_token).ok_or_else(|| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsupported login provider",
        )
    })?;
    if setup_token && state.secrets.read().await.is_none() {
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "secret store unavailable",
        ));
    }
    let session_id = uuid::Uuid::new_v4().to_string();
    let (input, rx) = mpsc::channel(8);
    let (snapshot, _) = watch::channel(Snapshot {
        session_id: session_id.clone(),
        connection_id: id.clone(),
        flow: spec.flow,
        status: "starting".into(),
        url: None,
        user_code: None,
        message: None,
        error: None,
    });
    let session = Arc::new(LoginSession {
        snapshot,
        input,
        created: Instant::now(),
    });
    {
        let mut sessions = state.login_sessions.lock().await;
        sessions.retain(|_, s| s.snapshot.borrow().active() || s.created.elapsed() < RETENTION * 2);
        if let Some(existing) = sessions.values().find(|s| {
            let snapshot = s.snapshot.borrow();
            snapshot.connection_id == id && snapshot.active()
        }) {
            let existing_snapshot = existing.snapshot.borrow().clone();
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({"detail": "login already in progress", "session": existing_snapshot})),
            )
                .into_response());
        }
        sessions.insert(session_id.clone(), session.clone());
    }
    let weak = Arc::downgrade(&state);
    let worker_session = session.clone();
    tokio::spawn(async move {
        let result = tokio::time::timeout(
            Duration::from_secs(spec.timeout_secs.min(600)),
            run(
                &state,
                &worker_session,
                &conn,
                &place,
                &spec,
                setup_token,
                rx,
            ),
        )
        .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(reason)) => fail(&worker_session, &reason),
            Err(_) => fail(&worker_session, "Login timed out"),
        }
        if worker_session.snapshot.borrow().status == "succeeded" {
            state.auth_failures.write().await.remove(&id);
            state.provider_cache.write().await.invalidate(&id);
        }
        drop(state);
        tokio::time::sleep(RETENTION).await;
        if let Some(state) = weak.upgrade() {
            state.login_sessions.lock().await.remove(&session_id);
        }
    });
    let mut updates = session.snapshot.subscribe();
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if updates.borrow().status != "starting" {
                break;
            }
            if updates.changed().await.is_err() {
                break;
            }
        }
    })
    .await;
    Ok(Json(json!(session.snapshot.borrow().clone())).into_response())
}
fn not_found() -> AppError {
    AppError::new(
        StatusCode::NOT_FOUND,
        "login session or connection not found",
    )
}
async fn find(state: &AppState, id: &str, session_id: &str) -> Result<Arc<LoginSession>, AppError> {
    state
        .login_sessions
        .lock()
        .await
        .get(session_id)
        .filter(|s| s.snapshot.borrow().connection_id == id)
        .cloned()
        .ok_or_else(not_found)
}

/// 指定した接続に束縛されたログイン状態だけを返す。
pub async fn get(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((id, session_id)): Path<(String, String)>,
) -> Result<Json<Value>, AppError> {
    let session = find(&state, &id, &session_id).await?;
    Ok(Json(json!(session.snapshot.borrow().clone())))
}
#[derive(Deserialize)]
pub struct CodeBody {
    code: String,
}
/// Admin + CSRF とコード形式を検証し、待機中のプロセスへ配送する。
pub async fn code(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((id, session_id)): Path<(String, String)>,
    parts: Parts,
    Json(body): Json<CodeBody>,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let session = find(&state, &id, &session_id).await?;
    let code = validate_login_code(&body.code)
        .map_err(|e| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    if session.snapshot.borrow().status != "awaiting_code" {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            "login is not awaiting a code",
        ));
    }
    let (tx, rx) = oneshot::channel();
    session
        .input
        .send(Input::Code(code, tx))
        .await
        .map_err(|_| AppError::new(StatusCode::CONFLICT, "login is no longer active"))?;
    if !rx.await.unwrap_or(false) {
        return Err(AppError::new(StatusCode::CONFLICT, "code delivery failed"));
    }
    Ok(Json(json!(session.snapshot.borrow().clone())))
}
/// Admin + CSRF で実行プロセスの停止完了を待ち、セッションを取り消す。
pub async fn cancel(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path((id, session_id)): Path<(String, String)>,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    require_admin_csrf(&parts)?;
    let session = find(&state, &id, &session_id).await?;
    if session.snapshot.borrow().active() {
        let (tx, rx) = oneshot::channel();
        if session.input.send(Input::Cancel(tx)).await.is_ok() {
            let _ = rx.await;
        }
    }
    Ok(Json(json!({"status":"cancelled"})))
}
fn fail(session: &LoginSession, error: &str) {
    let connection_id = session.snapshot.borrow().connection_id.clone();
    tracing::warn!(connection_id, reason = error, "provider login failed");
    session.snapshot.send_modify(|s| {
        if s.active() {
            s.status = "failed".into();
            s.error = Some(error.into());
        }
    });
}
fn output(session: &LoginSession, spec: &LoginSpec, text: &str) {
    let Some(url) = extract_allowed_url(text, spec.url_hosts) else {
        return;
    };
    // トークンらしい値が URL に混入した場合も HTTP へ公開しない。
    if extract_claude_setup_token(&url).is_some() {
        return;
    }
    let user_code = spec
        .user_code_regex
        .and_then(|p| extract_user_code(text, p));
    if matches!(spec.flow, LoginFlowKind::DeviceCode) && user_code.is_none() {
        return;
    }
    session.snapshot.send_modify(|s| {
        s.url = Some(url);
        s.user_code = user_code;
        s.status = if matches!(spec.flow, LoginFlowKind::PasteCode) {
            "awaiting_code"
        } else {
            "awaiting_user"
        }
        .into();
    });
}
fn environment(conn: &Connection) -> Vec<(String, String)> {
    let AuthConfig::Subscription { config_dir, home } = &conn.auth else {
        return vec![];
    };
    let mut env = Vec::new();
    if let Some(dir) = config_dir {
        let key = match admin_providers::provider(conn) {
            "claude" => "CLAUDE_CONFIG_DIR",
            "codex" => "CODEX_HOME",
            "grok" => "GROK_HOME",
            "cursor" => "CURSOR_CONFIG_DIR",
            _ => "HOME",
        };
        env.push((
            key.into(),
            admin_providers::expand(dir).to_string_lossy().into_owned(),
        ));
    }
    if let Some(dir) = home.as_ref().or(config_dir.as_ref()) {
        env.push((
            "HOME".into(),
            admin_providers::expand(dir).to_string_lossy().into_owned(),
        ));
    }
    env
}
async fn run(
    state: &Arc<AppState>,
    session: &LoginSession,
    conn: &Connection,
    place: &Placement,
    spec: &LoginSpec,
    setup_token: bool,
    mut input: mpsc::Receiver<Input>,
) -> Result<(), String> {
    match place {
        Placement::Child(name) => {
            let mut relay = state
                .child_hub
                .start_login(
                    name,
                    json!({"provider":spec.provider,"command":spec.command}),
                )
                .await
                .map_err(|_| "child unavailable or disconnected".to_owned())?;
            run_child(session, spec, &mut relay, &mut input).await
        }
        Placement::Local => {
            run_host(
                state,
                session,
                spec,
                HostLogin {
                    bin: admin_providers::binary(spec.provider),
                    env: environment(conn),
                    setup_token,
                },
                input,
            )
            .await
        }
        Placement::Isolated => Err("interactive login unavailable for isolated connection".into()),
    }
}
struct HostLogin {
    bin: std::path::PathBuf,
    env: Vec<(String, String)>,
    setup_token: bool,
}
async fn run_host(
    state: &AppState,
    session: &LoginSession,
    spec: &LoginSpec,
    host: HostLogin,
    mut input: mpsc::Receiver<Input>,
) -> Result<(), String> {
    let mut runner = InteractiveLogin::spawn(&host.bin, spec, &host.env).map_err(|e| {
        format!(
            "cannot start {}: {}",
            host.bin.file_name().unwrap_or_default().to_string_lossy(),
            e.kind()
        )
    })?;
    let mut text = String::new();
    let mut eof = false;
    let mut last_output = Instant::now();
    let url_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        tokio::select! {
            command=input.recv()=>if let Some(command)=command {
                match command {
                    Input::Code(code,reply)=>{if session.snapshot.borrow().status != "awaiting_code" {let _=reply.send(false);continue;}let delivered=runner.submit_code(&code).await.is_ok();if delivered {session.snapshot.send_modify(|s|s.status="awaiting_user".into());}let _=reply.send(delivered);if !delivered {return Err("CLI code delivery failed".into());}},
                    Input::Cancel(reply)=>{let _=runner.cancel().await;session.snapshot.send_modify(|s|s.status="cancelled".into());let _=reply.send(());return Ok(());}
                }
            },
            chunk=runner.next_output(),if !eof=>match chunk {
                Some(chunk)=>{text.push_str(&chunk);last_output=Instant::now();if text.len()>128*1024 {return Err("CLI output too large".into());}},
                None=>eof=true,
            },
            _=tokio::time::sleep(Duration::from_millis(50))=>{}
        }
        if session.snapshot.borrow().url.is_none()
            && (eof || last_output.elapsed() >= Duration::from_millis(100))
        {
            output(session, spec, &text);
        }
        if session.snapshot.borrow().url.is_none() && tokio::time::Instant::now() >= url_deadline {
            let _ = runner.cancel().await;
            return Err("login URL not shown within 20 seconds".into());
        }
        if eof {
            let status = loop {
                tokio::select! {
                    status = runner.wait() => break status.map_err(|_| "cannot wait for CLI exit".to_owned())?,
                    command = input.recv() => match command {
                        Some(Input::Cancel(reply)) => {
                            let _ = runner.cancel().await;
                            session.snapshot.send_modify(|s| s.status = "cancelled".into());
                            let _ = reply.send(());
                            return Ok(());
                        }
                        Some(Input::Code(_, reply)) => { let _ = reply.send(false); }
                        None => return Err("login input closed".into()),
                    }
                }
            };
            // URL なしの正常終了 (既にログイン済み等) は従来どおり検証へ進む。
            if !status.success() {
                let phase = if session.snapshot.borrow().url.is_none() {
                    "before showing a login URL"
                } else {
                    "after login"
                };
                return Err(format!(
                    "CLI exited with code {} {phase}",
                    status
                        .code()
                        .map_or_else(|| "unknown (signal)".into(), |code| code.to_string())
                ));
            }
            if host.setup_token {
                let token =
                    extract_claude_setup_token(&text).ok_or("setup-token extraction failed")?;
                let connection_id = session.snapshot.borrow().connection_id.clone();
                store_token(state, &connection_id, &token).await?;
            } else {
                let verification = verify(&host.bin, spec, &host.env);
                tokio::pin!(verification);
                loop {
                    tokio::select! {
                        success = &mut verification => {success?;break;},
                        command = input.recv() => match command {
                            Some(Input::Cancel(reply)) => { session.snapshot.send_modify(|s|s.status="cancelled".into());let _=reply.send(());return Ok(()); },
                            Some(Input::Code(_,reply)) => {let _=reply.send(false);},
                            None => return Err("login input closed".into()),
                        }
                    }
                }
            }
            session
                .snapshot
                .send_modify(|s| s.status = "succeeded".into());
            return Ok(());
        }
    }
}
fn child_login_error(payload: &Value) -> String {
    sanitize_login_error(payload["message"].as_str().unwrap_or(""), "Login failed")
}
async fn run_child(
    session: &LoginSession,
    spec: &LoginSpec,
    relay: &mut LoginRelay,
    input: &mut mpsc::Receiver<Input>,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        tokio::select! {
            command=input.recv()=>if let Some(command)=command {
                match command {
                    Input::Code(code,reply)=>{if session.snapshot.borrow().status != "awaiting_code" {let _=reply.send(false);continue;}let ok=relay.submit_code(&code).await.is_ok();if ok {session.snapshot.send_modify(|s|s.status="awaiting_user".into());}let _=reply.send(ok);if !ok{return Err("child unavailable or disconnected".into());}},
                    Input::Cancel(reply)=>{let _=relay.cancel().await;session.snapshot.send_modify(|s|s.status="cancelled".into());let _=reply.send(());return Ok(());}
                }
            },
            frame=relay.recv()=>{
                let frame=frame.ok_or("child relay closed")?;
                match frame.kind.as_str(){
                    "login_output"=>{
                        let url=frame.payload["url"].as_str().ok_or("child login URL missing")?;
                        let code=frame.payload["user_code"].as_str().unwrap_or("");
                        output(session,spec,&format!("{url}\n{code}"));
                        if session.snapshot.borrow().url.is_none(){return Err("child login URL invalid".into());}
                    },
                    "login_exit"=>{if frame.payload["success"]!=true{return Err(format!("child login exited with code {}", frame.payload["returncode"].as_i64().map_or_else(|| "unknown".into(), |code| code.to_string())));}session.snapshot.send_modify(|s|s.status="succeeded".into());return Ok(());},
                    "login_error"=>return Err(child_login_error(&frame.payload)),
                    _=>{}
                }
            },
            _=tokio::time::sleep_until(deadline),if session.snapshot.borrow().url.is_none()=>{let _=relay.cancel().await;return Err("login URL not shown within 20 seconds".into());}
        }
    }
}
async fn verify(
    bin: &std::path::Path,
    spec: &LoginSpec,
    env: &[(String, String)],
) -> Result<(), String> {
    if spec.status_command.is_empty() {
        return Ok(());
    }
    let check = kotoyose_runtime::login::verification_status(spec.provider)
        .ok_or("verification failed: missing status check")?;
    let status_spec = LoginSpec {
        provider: spec.provider,
        flow: spec.flow,
        command: spec.status_command,
        url_hosts: spec.url_hosts,
        user_code_regex: None,
        status_command: &[],
        timeout_secs: 20,
    };
    let Ok(mut runner) = InteractiveLogin::spawn(bin, &status_spec, env) else {
        return Err("verification failed: status command did not report authenticated".into());
    };
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut text = String::new();
        while let Some(chunk) = runner.next_output().await {
            text.push_str(&chunk);
            if text.len() > 128 * 1024 {
                return Err(
                    "verification failed: status command did not report authenticated".into(),
                );
            }
        }
        if !runner.wait().await.is_ok_and(|s| s.success()) {
            return Err("verification failed: status command did not report authenticated".into());
        }
        let text = kotoyose_runtime::login::strip_ansi(&text);
        let authenticated = kotoyose_runtime::login::classify_status(
            true,
            text.trim().as_bytes(),
            b"",
            &check,
            kotoyose_runtime::login::StatusMode::Runner,
        )
        .is_ok_and(|state| state == kotoyose_protocol::LoginState::LoggedIn);
        if authenticated {
            Ok(())
        } else {
            Err("verification failed: status command did not report authenticated".into())
        }
    })
    .await
    .unwrap_or_else(|_| Err("verification timed out".into()))
}
async fn store_token(state: &AppState, id: &str, token: &str) -> Result<(), String> {
    let mut config = state.config.write().await;
    let mut next = config.clone();
    let reference = next
        .settings
        .get("migration_v1_subscription_secrets")
        .and_then(|m| m.get(id))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{id}-token"));
    if reference.starts_with("env:") {
        return Err("setup-token storage failed".into());
    }
    let name = reference.strip_prefix("secret:").unwrap_or(&reference);
    let secrets = state.secrets.read().await;
    secrets
        .as_ref()
        .ok_or("setup-token storage unavailable")?
        .set_async(name, token, Some("subscription login"))
        .await
        .map_err(|_| "setup-token storage failed".to_owned())?;
    let map = next
        .settings
        .entry("migration_v1_subscription_secrets".into())
        .or_insert_with(|| serde_yaml_ng::Value::Mapping(Default::default()));
    map.as_mapping_mut()
        .ok_or("setup-token storage unavailable")?
        .insert(
            serde_yaml_ng::Value::String(id.into()),
            serde_yaml_ng::Value::String(reference),
        );
    *config = state
        .commit_config(next)
        .await
        .map_err(|_| "setup-token storage failed".to_owned())?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    fn script(root: &std::path::Path, text: &str) -> PathBuf {
        let bin = root.join(uuid::Uuid::new_v4().to_string());
        std::fs::write(&bin, text).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        bin
    }
    fn session() -> (LoginSession, mpsc::Receiver<Input>) {
        let (input, rx) = mpsc::channel(4);
        let (snapshot, _) = watch::channel(Snapshot {
            session_id: "session".into(),
            connection_id: "claude-token".into(),
            flow: LoginFlowKind::PasteCode,
            status: "starting".into(),
            url: None,
            user_code: None,
            message: None,
            error: None,
        });
        (
            LoginSession {
                snapshot,
                input,
                created: Instant::now(),
            },
            rx,
        )
    }
    #[test]
    fn child_error_is_sanitized_and_surfaced() {
        assert_eq!(
            child_login_error(&json!({"message":"child unavailable"})),
            "child unavailable"
        );
        let reason =
            child_login_error(&json!({"message":"failed https://example.com/?token=secret"}));
        assert!(!reason.contains("secret"));
        assert!(!reason.contains("https://"));
    }

    #[tokio::test]
    async fn host_failures_include_start_or_exit_reason() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = AppState::new(
            Default::default(),
            None,
            kotoyose_storage::StoragePool::memory(),
            crate::auth::AdminAuthConfig::new("admin", None),
            None,
        );
        Arc::get_mut(&mut state).unwrap().declarations_dir = dir.path().join("declarations");
        for (bin, expected) in [
            (
                dir.path().join("missing-agent"),
                "cannot start missing-agent",
            ),
            (
                script(dir.path(), "#!/bin/sh\necho failure >&2\nexit 1\n"),
                "code 1 before showing a login URL",
            ),
        ] {
            let (session, rx) = session();
            let reason = run_host(
                &state,
                &session,
                &login_spec("claude", false).unwrap(),
                HostLogin {
                    bin,
                    env: vec![("HOME".into(), dir.path().to_string_lossy().into_owned())],
                    setup_token: false,
                },
                rx,
            )
            .await
            .unwrap_err();
            assert!(reason.contains(expected), "{reason}");
            fail(&session, &reason);
            assert_eq!(
                session.snapshot.borrow().error.as_deref(),
                Some(reason.as_str())
            );
        }
    }

    #[tokio::test]
    async fn cancel_after_pty_eof_does_not_wait_for_child_exit() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(
            dir.path(),
            "#!/bin/sh\necho 'https://claude.ai/oauth'\nexec 0<&- 1>&- 2>&-\nsleep 60\n",
        );
        let mut state = AppState::new(
            Default::default(),
            None,
            kotoyose_storage::StoragePool::memory(),
            crate::auth::AdminAuthConfig::new("admin", None),
            None,
        );
        Arc::get_mut(&mut state).unwrap().declarations_dir = dir.path().join("declarations");
        let (session, rx) = session();
        let spec = login_spec("claude", false).unwrap();
        let mut updates = session.snapshot.subscribe();
        let cancel = async {
            while updates.borrow().url.is_none() {
                updates.changed().await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            let (reply, done) = oneshot::channel();
            session.input.send(Input::Cancel(reply)).await.unwrap();
            done.await.unwrap();
        };
        let work = run_host(
            &state,
            &session,
            &spec,
            HostLogin {
                bin,
                env: vec![("HOME".into(), dir.path().to_string_lossy().into_owned())],
                setup_token: false,
            },
            rx,
        );
        let (result, ()) =
            tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(work, cancel) })
                .await
                .unwrap();
        result.unwrap();
        assert_eq!(session.snapshot.borrow().status, "cancelled");
    }

    #[tokio::test]
    async fn setup_token_is_saved_without_appearing_in_snapshot_and_failed_status_is_rejected() {
        use kotoyose_storage::{SecretStore, StoragePool};
        let dir = tempfile::tempdir().unwrap();
        let secrets = SecretStore::new(dir.path().join("secrets.json"), [8; 32]);
        let mut state = AppState::new(
            Default::default(),
            None,
            StoragePool::memory(),
            crate::auth::AdminAuthConfig::new("admin", None),
            Some(secrets),
        );
        let bin = script(
            dir.path(),
            "#!/bin/sh\n[ -t 0 ] && [ -t 1 ] || exit 1\necho 'https://claude.ai/oauth'\nread code\n[ \"$code\" = accepted ] || exit 1\nprintf 'sk-ant-oat%s\\n' abcdefghijklmnopqrstuvwxyz0123456789\n",
        );
        Arc::get_mut(&mut state).unwrap().declarations_dir = dir.path().join("declarations");
        let (session, rx) = session();
        let (reply, done) = oneshot::channel();
        let spec = login_spec("claude", true).unwrap();
        let mut updates = session.snapshot.subscribe();
        let send_code = async {
            while updates.borrow().status != "awaiting_code" {
                updates.changed().await.unwrap();
            }
            session
                .input
                .send(Input::Code("accepted".into(), reply))
                .await
                .unwrap();
        };
        let work = run_host(
            &state,
            &session,
            &spec,
            HostLogin {
                bin,
                env: vec![("HOME".into(), dir.path().to_string_lossy().into_owned())],
                setup_token: true,
            },
            rx,
        );
        let (result, ()) = tokio::join!(work, send_code);
        result.unwrap();
        assert!(done.await.unwrap());
        let snapshot = json!(session.snapshot.borrow().clone());
        assert_eq!(snapshot["status"], "succeeded");
        assert!(!snapshot.to_string().contains("sk-ant-oat"));
        let reference =
            state.config.read().await.settings["migration_v1_subscription_secrets"]["claude-token"]
                .as_str()
                .unwrap()
                .to_owned();
        assert_eq!(reference, "claude-token-token");
        let token = state
            .secrets
            .read()
            .await
            .as_ref()
            .unwrap()
            .get_async(&reference)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            token,
            concat!("sk-ant-oat", "abcdefghijklmnopqrstuvwxyz0123456789")
        );
        for (provider, body) in [
            ("claude", "{\"loggedIn\":false}"),
            ("cursor", "{\"isAuthenticated\":false}"),
        ] {
            let bin = script(dir.path(), &format!("#!/bin/sh\nprintf '%s' '{body}'\n"));
            assert!(
                verify(&bin, &login_spec(provider, false).unwrap(), &[])
                    .await
                    .is_err()
            );
        }
    }
    #[tokio::test]
    async fn verify_antigravity_requires_success_json() {
        let dir = tempfile::tempdir().unwrap();
        let spec = login_spec("antigravity", false).unwrap();
        for (status, authenticated) in [("SUCCESS", true), ("ERROR", false)] {
            let body = json!({"status": status});
            let bin = script(
                dir.path(),
                &format!(
                    "#!/bin/sh\n[ \"$*\" = '-p /usage --output-format json' ] || exit 2\nprintf '%s' '{body}'\n"
                ),
            );
            assert_eq!(verify(&bin, &spec, &[]).await.is_ok(), authenticated);
        }
    }
}
