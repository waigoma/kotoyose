use super::*;
use axum::http::HeaderName;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::sync::Mutex;
use subtle::{Choice, ConstantTimeEq};

pub(super) const CODE_TTL: Duration = Duration::from_secs(120);

#[derive(Default)]
struct Credentials {
    codes: Vec<(String, Instant)>,
    sessions: Vec<String>,
}

pub(super) struct Access {
    pub(super) host: String,
    pub(super) origin: String,
    credentials: Mutex<Option<Credentials>>,
}

pub(super) fn random_token() -> io::Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Access {
    pub(super) fn new(port: u16) -> Self {
        let host = format!("127.0.0.1:{port}");
        Self {
            origin: format!("http://{host}"),
            host,
            credentials: Mutex::new(Some(Credentials::default())),
        }
    }

    pub(super) fn issue(&self, now: Instant) -> io::Result<String> {
        let code = random_token()?;
        let mut credentials = self.credentials.lock().expect("UI credentials");
        let credentials = credentials.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        credentials.codes.retain(|(_, expiry)| *expiry > now);
        credentials.codes.push((code.clone(), now + CODE_TTL));
        Ok(code)
    }

    pub(super) fn exchange(&self, code: &str, now: Instant) -> io::Result<Option<String>> {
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

    pub(super) fn accepts(&self, token: &str) -> bool {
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

    pub(super) fn close(&self) {
        self.credentials.lock().expect("UI credentials").take();
    }

    pub(super) fn check(&self, request: &Request) -> Result<bool, StatusCode> {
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
            if !bearer_token(headers).is_some_and(|token| self.accepts(token)) {
                return Err(StatusCode::UNAUTHORIZED);
            }
        }
        match *request.method() {
            Method::GET => Ok(true),
            Method::POST | Method::PUT | Method::DELETE => {
                if single(headers, header::ORIGIN) != Some(&self.origin) {
                    return Err(StatusCode::FORBIDDEN);
                }
                if request.method() == Method::DELETE {
                    return Ok(true);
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

pub(super) fn single(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let all = headers.get_all(name);
    let mut values = all.iter();
    let value = values.next()?.to_str().ok();
    if values.next().is_none() { value } else { None }
}

pub(super) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    single(headers, header::AUTHORIZATION)?.strip_prefix("Bearer ")
}
