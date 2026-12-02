use std::{io, path::Path, process::Stdio};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    task::JoinHandle,
};

use super::*;

const OUTPUT_LIMIT: u64 = 1024 * 1024;
const SAFE_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "LANG",
    "LC_ALL",
    "TERM",
    "USER",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "SYSTEMROOT",
    "SystemRoot",
    "WINDIR",
    "PATHEXT",
    "TEMP",
    "TMP",
];

fn command(req: &QuotaProbeRequest, args: &[&str], cwd: &Path) -> Command {
    // cwd の変更で相対パスの実行ファイルが見失われないよう、パス指定だけを解決する。
    let binary = if req.binary.is_relative() && req.binary.components().count() > 1 {
        std::env::current_dir()
            .map(|d| d.join(&req.binary))
            .unwrap_or_else(|_| req.binary.clone())
    } else {
        req.binary.clone()
    };
    #[cfg(windows)]
    let mut cmd = {
        let shim = binary
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("cmd") || s.eq_ignore_ascii_case("bat"));
        let mut cmd = if shim {
            let mut c = Command::new("cmd.exe");
            c.args(["/C"]).arg(&binary);
            c
        } else {
            Command::new(&binary)
        };
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x0800_0000);
        cmd
    };
    #[cfg(not(windows))]
    let mut cmd = Command::new(&binary);
    cmd.env_clear();
    for key in SAFE_ENV {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.envs(&req.env)
        .args(&req.prefix_args)
        .args(args)
        .current_dir(cwd)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

// 保存量を制限した後も排出し、stderr が満杯になって RPC が停止するのを防ぐ。
async fn read_output(mut pipe: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    (&mut pipe)
        .take(OUTPUT_LIMIT)
        .read_to_end(&mut bytes)
        .await?;
    tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await?;
    Ok(bytes)
}

async fn run(
    req: &QuotaProbeRequest,
    args: &[&str],
    cwd: &Path,
) -> io::Result<(String, String, bool)> {
    let mut child = command(req, args, cwd).spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Missing stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("Missing stderr"))?;
    let (out, err, status) =
        tokio::try_join!(read_output(stdout), read_output(stderr), child.wait())?;
    Ok((
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
        status.success(),
    ))
}

struct Rpc {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr: Option<JoinHandle<io::Result<Vec<u8>>>>,
}

impl Drop for Rpc {
    fn drop(&mut self) {
        if let Some(task) = &self.stderr {
            task.abort();
        }
    }
}

impl Rpc {
    fn spawn(req: &QuotaProbeRequest, args: &[&str], cwd: &Path) -> io::Result<Self> {
        let mut child = command(req, args, cwd).stdin(Stdio::piped()).spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("Missing stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("Missing stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("Missing stderr"))?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            stderr: Some(tokio::spawn(read_output(stderr))),
        })
    }

    async fn send(&mut self, value: Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(&value)?;
        line.push(b'\n');
        self.stdin.write_all(&line).await?;
        self.stdin.flush().await
    }

    async fn response(&mut self, id: u64) -> io::Result<Value> {
        let mut total = 0;
        loop {
            let mut line = Vec::new();
            let n = (&mut self.stdout)
                .take(OUTPUT_LIMIT + 1)
                .read_until(b'\n', &mut line)
                .await?;
            total += n as u64;
            if total > OUTPUT_LIMIT {
                return Err(io::Error::other("RPC output limit exceeded"));
            }
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "RPC closed"));
            }
            let Ok(v) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            // Codex は jsonrpc を省略する。通知は id の一致だけで除外する。
            let response_id = v.get("id").and_then(Value::as_u64);
            if response_id == Some(id) {
                return Ok(v);
            }
        }
    }

    async fn finish(&mut self) -> String {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
        if let Some(task) = self.stderr.take()
            && let Ok(Ok(bytes)) = task.await
        {
            return String::from_utf8_lossy(&bytes).into_owned();
        }
        String::new()
    }
}

async fn codex_expiry(req: &QuotaProbeRequest) -> Option<String> {
    let path = req.auth_file.clone().or_else(|| {
        req.env
            .get("CODEX_HOME")
            .map(|p| Path::new(p).join("auth.json"))
    })?;
    let f = tokio::fs::File::open(path).await.ok()?;
    let mut bytes = Vec::new();
    f.take(OUTPUT_LIMIT).read_to_end(&mut bytes).await.ok()?;
    let p: Value = serde_json::from_slice(&bytes).ok()?;
    let mut latest = None;
    for key in ["id_token", "access_token"] {
        let Some(token) = p
            .get("tokens")
            .and_then(|t| t.get(key))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(segment) = token.split('.').nth(1) else {
            continue;
        };
        let Ok(bytes) = URL_SAFE_NO_PAD.decode(segment.trim_end_matches('=')) else {
            continue;
        };
        let Ok(claim) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if let Some(exp) = claim.get("exp").and_then(timestamp) {
            latest = Some(latest.map_or(exp, |previous: chrono::DateTime<Utc>| previous.max(exp)));
        }
    }
    latest.map(|exp| exp.to_rfc3339())
}

async fn codex(req: &QuotaProbeRequest, cwd: &Path, r: &mut QuotaResult) -> io::Result<()> {
    r.expires_at = codex_expiry(req).await;
    if r.expires_at
        .as_deref()
        .is_some_and(|s| expiry_auth(Some(s), true, Utc::now()) == "expired")
    {
        r.auth = "expired".into();
    }
    let refresh_token = r.expires_at.as_deref().is_some_and(|s| {
        DateTime::parse_from_rfc3339(s)
            .is_ok_and(|expiry| expiry <= Utc::now() + chrono::Duration::days(3))
    });
    let mut rpc = Rpc::spawn(req, pinned_quota_command("codex").unwrap(), cwd)?;
    rpc.send(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"kotoyose-quota-probe","version":env!("CARGO_PKG_VERSION")}}})).await?;
    let init = rpc.response(1).await?;
    if init.get("error").is_some() {
        return Err(io::Error::other("RPC initialize failed"));
    }
    rpc.send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}))
        .await?;
    rpc.send(
        json!({"jsonrpc":"2.0","id":2,"method":"account/read","params":{"refreshToken":refresh_token}}),
    )
    .await?;
    let account = rpc.response(2).await?;
    if account.get("error").is_some() {
        return Err(io::Error::other("RPC account failed"));
    }
    let account = account
        .get("result")
        .and_then(|v| v.get("account"))
        .ok_or_else(|| io::Error::other("Invalid account response"))?;
    let logged_in = !account.is_null();
    if logged_in && refresh_token {
        r.expires_at = codex_expiry(req).await.or(r.expires_at.take());
    }
    r.auth = expiry_auth(r.expires_at.as_deref(), logged_in, Utc::now()).into();
    r.plan = plan(account);
    if logged_in && req.fetch_quota {
        rpc.send(json!({"jsonrpc":"2.0","id":3,"method":"account/rateLimits/read","params":{}}))
            .await?;
        let rates = rpc.response(3).await?;
        if rates.get("error").is_some() {
            return Err(io::Error::other("RPC quota failed"));
        }
        r.auth = expiry_auth(r.expires_at.as_deref(), true, Utc::now()).into();
        if r.auth == "expired" {
            r.auth = "ok".into();
            r.expires_at = None;
        }
        let parsed = parse_codex_rate_limits(&rates);
        r.quota = parsed.quota;
        r.plan = r.plan.take().or(parsed.plan);
    }
    rpc.finish().await;
    Ok(())
}

async fn grok(req: &QuotaProbeRequest, cwd: &Path, r: &mut QuotaResult) -> io::Result<()> {
    let mut rpc = Rpc::spawn(req, pinned_quota_command("grok").unwrap(), cwd)?;
    rpc.send(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}}})).await?;
    let init = rpc.response(1).await;
    if init.as_ref().is_err() || init.as_ref().is_ok_and(|v| v.get("error").is_some()) {
        let stderr = rpc.finish().await;
        if login_required(&stderr) {
            r.auth = "logged_out".into();
            return Ok(());
        }
        let init = init?;
        if let Some(error) = init.get("error") {
            if login_required(&error.to_string()) {
                r.auth = "logged_out".into();
                return Ok(());
            }
            return Err(io::Error::other("RPC initialize failed"));
        }
    }
    rpc.send(json!({"jsonrpc":"2.0","id":2,"method":"_x.ai/billing","params":{}}))
        .await?;
    let response = rpc.response(2).await;
    let stderr = rpc.finish().await;
    if login_required(&stderr) {
        r.auth = "logged_out".into();
        return Ok(());
    }
    let response = response?;
    if let Some(error) = response.get("error") {
        if login_required(&error.to_string()) {
            r.auth = "logged_out".into();
            return Ok(());
        }
        return Err(io::Error::other("RPC billing failed"));
    }
    *r = parse_grok_billing(response.get("result").unwrap_or(&Value::Null));
    Ok(())
}

async fn claude(req: &QuotaProbeRequest, cwd: &Path, r: &mut QuotaResult) -> io::Result<()> {
    let status = tokio::time::timeout(
        req.timeout.min(Duration::from_secs(15)),
        run(req, &["auth", "status"], cwd),
    )
    .await;
    let status = match status {
        Ok(Ok((out, _, _))) => parse_claude_auth_status(&out),
        _ => None,
    };
    if let Some(status) = &status {
        *r = status.clone();
        if status.auth == "logged_out" || !req.fetch_quota {
            return Ok(());
        }
    }
    if !req.fetch_quota {
        return Ok(());
    }
    let (out, err, success) = tokio::time::timeout(
        req.timeout,
        run(req, pinned_quota_command("claude").unwrap(), cwd),
    )
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Probe timed out"))??;
    let mut usage = parse_claude_usage_output(&out, &err, Utc::now());
    if !success && usage.auth == "ok" {
        usage = unavailable("claude_cli_usage");
    }
    if let Some(status) = status {
        usage.plan = status.plan;
        usage.expires_at = status.expires_at;
        if usage.auth != "login_required" {
            usage.auth = status.auth;
        }
    }
    *r = usage;
    Ok(())
}

async fn execute(
    req: &QuotaProbeRequest,
    provider: &str,
    cwd: &Path,
    r: &mut QuotaResult,
) -> io::Result<()> {
    match provider {
        "codex" => codex(req, cwd, r).await,
        "grok" if req.fetch_quota => grok(req, cwd, r).await,
        "claude" => claude(req, cwd, r).await,
        "antigravity" if req.fetch_quota => {
            let (out, err, success) =
                run(req, pinned_quota_command(provider).unwrap(), cwd).await?;
            *r = parse_antigravity_usage_output(&out, &err);
            if !success && r.auth == "ok" {
                *r = unavailable("agy_cli_usage");
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(super) async fn probe(req: &QuotaProbeRequest) -> QuotaResult {
    let provider = normalize_provider(&req.provider);
    let source = match provider.as_str() {
        "codex" => "official_rpc",
        "claude" => "claude_cli_usage",
        "grok" => "grok_acp_billing",
        "antigravity" => "agy_cli_usage",
        _ => {
            let mut r = result(None);
            r.last_error = Some("Unsupported quota provider".into());
            return r;
        }
    };
    let mut r = result(Some(source));
    let Ok(cwd) = tempfile::tempdir() else {
        r.last_error = Some("Cannot create quota probe directory".into());
        return r;
    };
    // Claude は auth status と usage にそれぞれ上限を持つ。外側にも全体上限を設ける。
    let budget = if provider == "claude" {
        req.timeout
            .saturating_add(req.timeout.min(Duration::from_secs(15)))
    } else {
        req.timeout
    };
    match tokio::time::timeout(budget, execute(req, &provider, cwd.path(), &mut r)).await {
        Err(_) => r.last_error = Some("Quota probe timed out".into()),
        Ok(Err(e)) => {
            r.last_error = Some(
                if e.kind() == io::ErrorKind::TimedOut {
                    "Quota probe timed out"
                } else {
                    "Quota probe failed"
                }
                .into(),
            )
        }
        Ok(Ok(())) => {}
    }
    r.quota = normalize_quota_windows(r.quota, Some(source));
    r
}
