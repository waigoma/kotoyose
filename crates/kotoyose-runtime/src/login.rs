//! CLI の対話ログイン定義と、秘密を外部へ配信しないための境界処理。
mod status;

pub use status::{
    StatusCheck, StatusError, StatusMode, builtin_status, classify_status, status_check,
    supports_login_status, verification_status,
};

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{io, path::Path, process::ExitStatus};

/// ブラウザー操作後に CLI が期待する入力形式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginFlowKind {
    PasteCode,
    DeviceCode,
    BrowserWait,
}

/// 組み込みプロバイダーの固定コマンドとブラウザーへ渡せるホスト。
#[derive(Clone, Debug)]
pub struct LoginSpec {
    pub provider: &'static str,
    pub flow: LoginFlowKind,
    pub command: &'static [&'static str],
    pub url_hosts: &'static [&'static str],
    pub user_code_regex: Option<&'static str>,
    pub status_command: &'static [&'static str],
    /// 呼び出し側も 600 秒以下に制限する。
    pub timeout_secs: u64,
}

/// 未対応の名前は None。setup_token は Claude の Host 秘密保存専用。
pub fn login_spec(provider: &str, setup_token: bool) -> Option<LoginSpec> {
    let (flow, command, url_hosts): (_, &[_], &[_]) = match provider {
        "claude" if setup_token => (
            LoginFlowKind::PasteCode,
            &["setup-token"],
            &["claude.com", "claude.ai", "platform.claude.com"],
        ),
        "claude" => (
            LoginFlowKind::PasteCode,
            &["auth", "login", "--claudeai"],
            &["claude.com", "claude.ai", "platform.claude.com"],
        ),
        "codex" => (
            LoginFlowKind::DeviceCode,
            &["login", "--device-auth"],
            &["auth.openai.com"],
        ),
        "grok" => (
            LoginFlowKind::DeviceCode,
            &["login", "--device-auth"],
            &["accounts.x.ai", "auth.x.ai", "x.ai", "grok.com"],
        ),
        "cursor" => (
            LoginFlowKind::BrowserWait,
            &["login"],
            &["cursor.com", "authenticator.cursor.sh", "www.cursor.com"],
        ),
        "antigravity" => (
            LoginFlowKind::PasteCode,
            status::ANTIGRAVITY_ARGV,
            &["accounts.google.com"],
        ),
        _ => return None,
    };
    Some(LoginSpec {
        provider: match provider {
            "claude" => "claude",
            "codex" => "codex",
            "grok" => "grok",
            "cursor" => "cursor",
            _ => "antigravity",
        },
        flow,
        command,
        url_hosts,
        status_command: if provider == "claude" && setup_token {
            &[]
        } else {
            status::status_check(provider)?.argv
        },
        user_code_regex: (flow == LoginFlowKind::DeviceCode)
            .then_some(r"(?i)\b([a-z0-9]{4}-[a-z0-9]{4,5})\b"),
        timeout_secs: 600,
    })
}

/// CSI・OSC・一般 ESC シーケンスと制御文字を除去する。改行は単語の結合を防ぐため空白にする。
pub fn strip_ansi(text: &str) -> String {
    let mut chars = text.chars().peekable();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') | Some('P') | Some('X') | Some('^') | Some('_') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.peek() == Some(&'\\')) {
                            if c == '\u{1b}' {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some(c) if (' '..='/').contains(&c) => {
                    for c in chars.by_ref() {
                        if ('0'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\n' | '\r' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// https URL のみ抽出し、ホストを大文字小文字を無視した完全一致で検証する。
pub fn extract_allowed_url(text: &str, allowed_hosts: &[&str]) -> Option<String> {
    let text = strip_ansi(text);
    for (start, _) in text.match_indices("https://") {
        // 別 scheme や URL の値に埋め込まれた https を URL と誤認しない。
        if start > 0
            && text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || ":/=._-@".contains(c))
        {
            continue;
        }
        let candidate = text[start..]
            .split_whitespace()
            .next()?
            .trim_end_matches(['.', ',', ')', '>', ']', '"', '\'']);
        let Ok(url) = url::Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && url.host_str().is_some_and(|host| {
                allowed_hosts
                    .iter()
                    .any(|allowed| host.eq_ignore_ascii_case(allowed))
            })
        {
            return Some(url.as_str().to_owned());
        }
    }
    None
}

/// 正規表現の最初のキャプチャ (なければ全体) を返す。不正な式は None。
pub fn extract_user_code(text: &str, pattern: &str) -> Option<String> {
    let re = Regex::new(pattern).ok()?;
    let text = strip_ansi(text);
    let capture = re.captures(&text)?;
    Some(
        capture
            .get(1)
            .or_else(|| capture.get(0))?
            .as_str()
            .to_owned(),
    )
}

/// 1〜512 文字の空白・制御文字を含まないコードを受理する。値は trim しない。
pub fn validate_login_code(code: &str) -> Result<String, String> {
    if code.is_empty()
        || code.chars().count() > 512
        || code.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("code must contain 1 to 512 printable non-whitespace characters".into());
    }
    Ok(code.to_owned())
}

/// サーバー内の秘密保存専用。返り値をフレームや HTTP 応答へ含めない。
pub fn extract_claude_setup_token(text: &str) -> Option<String> {
    let re = Regex::new(r"sk-ant-oat[0-9A-Za-z_-]{20,}").expect("static token regex");
    re.find(&strip_ansi(text)).map(|m| m.as_str().to_owned())
}

/// 診断から ANSI・既知トークン・URL を除去し、最大 200 文字へ制限する。
pub fn sanitize_login_error(text: &str, fallback: &str) -> String {
    let text = strip_ansi(text);
    let text = crate::redact::redact(&text, &[]);
    let urls = Regex::new(r"(?i)[a-z][a-z0-9+.-]*://[^\s]+\b").expect("static URL regex");
    let text = urls.replace_all(&text, "[REDACTED]");
    let text = if text.trim().is_empty() {
        fallback
    } else {
        text.trim()
    };
    text.chars().take(200).collect()
}

/// ログインに許可する最小環境を返す。追加変数は保存先の設定に限定する。
pub fn login_environment(
    env: &[(String, String)],
) -> io::Result<std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString>> {
    let mut variables = std::collections::BTreeMap::new();
    for name in ["PATH", "HOME", "LANG"] {
        if let Some(value) = std::env::var_os(name) {
            variables.insert(name.into(), value);
        }
    }
    #[cfg(windows)]
    for name in [
        "SystemRoot",
        "WINDIR",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "PATHEXT",
    ] {
        if let Some(value) = std::env::var_os(name) {
            variables.insert(name.into(), value);
        }
    }
    for (name, value) in env {
        if !matches!(
            name.as_str(),
            "CLAUDE_CONFIG_DIR" | "CODEX_HOME" | "GROK_HOME" | "CURSOR_CONFIG_DIR" | "HOME"
        ) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported login environment",
            ));
        }
        variables.insert(name.into(), value.into());
    }
    variables.insert("TERM".into(), "xterm-256color".into());
    variables.insert("BROWSER".into(), "true".into());
    Ok(variables)
}

fn safe_command(binary: &Path, env: &[(String, String)]) -> io::Result<tokio::process::Command> {
    #[cfg(windows)]
    let mut command = {
        let shim = binary
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
        if shim {
            let mut command = tokio::process::Command::new("cmd.exe");
            command.arg("/D").arg("/C").arg(binary);
            command
        } else {
            tokio::process::Command::new(binary)
        }
    };
    #[cfg(not(windows))]
    let mut command = tokio::process::Command::new(binary);
    command
        .env_clear()
        .envs(login_environment(env)?)
        .kill_on_drop(true);
    Ok(command)
}

/// 分離された cwd と最小環境で CLI を実行する。Drop でもプロセスを停止・回収する。
pub struct InteractiveLogin {
    child: tokio::process::Child,
    _directory: tempfile::TempDir,
    #[cfg(unix)]
    master: tokio::io::unix::AsyncFd<std::fs::File>,
    #[cfg(unix)]
    pgid: Option<i32>,
    #[cfg(windows)]
    input: tokio::process::ChildStdin,
    #[cfg(windows)]
    output: tokio::sync::mpsc::Receiver<String>,
    #[cfg(windows)]
    readers: Vec<tokio::task::JoinHandle<()>>,
}

impl InteractiveLogin {
    /// 固定 spec のコマンドを実行する。任意の環境変数の注入は拒否する。
    pub fn spawn(binary: &Path, spec: &LoginSpec, env: &[(String, String)]) -> io::Result<Self> {
        Self::spawn_command(&[binary.to_string_lossy().into_owned()], spec, env)
    }

    /// 管理済みアーティファクトの実行 prefix に、固定 spec の引数を付けて開始する。
    pub fn spawn_command(
        prefix: &[String],
        spec: &LoginSpec,
        env: &[(String, String)],
    ) -> io::Result<Self> {
        let binary = prefix
            .first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
        let mut command = safe_command(Path::new(binary), env)?;
        command.args(&prefix[1..]).args(spec.command);
        let directory = tempfile::tempdir()?;
        command.current_dir(directory.path());
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd, FromRawFd};
            let master =
                unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
            if master == -1 {
                return Err(io::Error::last_os_error());
            }
            let master = unsafe { std::fs::File::from_raw_fd(master) };
            if unsafe { libc::grantpt(master.as_raw_fd()) } == -1
                || unsafe { libc::unlockpt(master.as_raw_fd()) } == -1
            {
                return Err(io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            let slave = {
                let mut name = [0 as libc::c_char; 4096];
                let error =
                    unsafe { libc::ptsname_r(master.as_raw_fd(), name.as_mut_ptr(), name.len()) };
                if error != 0 {
                    return Err(io::Error::from_raw_os_error(error));
                }
                unsafe {
                    libc::open(
                        name.as_ptr(),
                        libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
                    )
                }
            };
            #[cfg(not(target_os = "linux"))]
            let slave = {
                // ptsname の静的バッファが上書きされないよう、名前の取得から open まで直列化する。
                static PTY_NAME: std::sync::Mutex<()> = std::sync::Mutex::new(());
                let _guard = PTY_NAME
                    .lock()
                    .map_err(|_| io::Error::other("PTY name lock poisoned"))?;
                let name = unsafe { libc::ptsname(master.as_raw_fd()) };
                if name.is_null() {
                    return Err(io::Error::last_os_error());
                }
                unsafe { libc::open(name, libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) }
            };
            if slave == -1 {
                return Err(io::Error::last_os_error());
            }
            let slave = unsafe { std::fs::File::from_raw_fd(slave) };
            if unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
                return Err(io::Error::last_os_error());
            }
            let slave_fd = slave.as_raw_fd();
            unsafe {
                command.pre_exec(move || {
                    if libc::setsid() == -1 || libc::ioctl(slave_fd, libc::TIOCSCTTY as _, 0) == -1
                    {
                        return Err(io::Error::last_os_error());
                    }
                    // コードを PTY echo から再露出させず、端末での CR/LF 二重変換も避ける。
                    let mut settings = std::mem::zeroed();
                    if libc::tcgetattr(slave_fd, &mut settings) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    settings.c_lflag &= !libc::ECHO;
                    settings.c_iflag &= !(libc::ICRNL | libc::INLCR);
                    settings.c_iflag |= libc::IGNCR;
                    if libc::tcsetattr(slave_fd, libc::TCSANOW, &settings) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    for fd in 0..=2 {
                        if libc::dup2(slave_fd, fd) == -1 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                    Ok(())
                });
            }
            // File はこの AsyncFd が所有し、登録中に FD を交換・閉鎖しない。
            let master =
                unsafe { tokio::io::unix::AsyncFd::register(master) }.map_err(io::Error::from)?;
            let child = command.spawn()?;
            let pgid = child.id().map(|pid| pid as i32);
            drop(slave);
            Ok(Self {
                child,
                _directory: directory,
                master,
                pgid,
            })
        }
        #[cfg(windows)]
        {
            use std::process::Stdio;
            command
                .creation_flags(0x08000000)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = command.spawn()?;
            let input = child.stdin.take().expect("piped stdin");
            let (tx, output) = tokio::sync::mpsc::channel(32);
            let readers = vec![
                read_pipe(child.stdout.take().expect("piped stdout"), tx.clone()),
                read_pipe(child.stderr.take().expect("piped stderr"), tx),
            ];
            Ok(Self {
                child,
                _directory: directory,
                input,
                output,
                readers,
            })
        }
    }

    /// 生出力をサーバー内部へ返す。API へ転送せず、抽出 helper を適用すること。
    pub async fn next_output(&mut self) -> Option<String> {
        #[cfg(unix)]
        {
            use std::io::Read;
            loop {
                let mut ready = self.master.readable().await.ok()?;
                let mut buffer = [0u8; 4096];
                match ready.try_io(|fd| fd.get_ref().read(&mut buffer)) {
                    Ok(Ok(0)) => return None,
                    Ok(Ok(n)) => return Some(String::from_utf8_lossy(&buffer[..n]).into_owned()),
                    Ok(Err(_)) => return None, // Linux PTY は slave 終了を EIO で通知する。
                    Err(_) => continue,
                }
            }
        }
        #[cfg(windows)]
        self.output.recv().await
    }

    /// 検証済みコードのみを CRLF 付きで送る。ログや出力フレームには残さない。
    pub async fn submit_code(&mut self, code: &str) -> io::Result<()> {
        let code = validate_login_code(code)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let data = format!("{code}\r\n");
        #[cfg(unix)]
        {
            use std::io::Write;
            let mut remaining = data.as_bytes();
            while !remaining.is_empty() {
                let mut ready = self.master.writable().await?;
                match ready.try_io(|fd| fd.get_ref().write(remaining)) {
                    Ok(Ok(0)) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(Ok(n)) => remaining = &remaining[n..],
                    Ok(Err(e)) => return Err(e),
                    Err(_) => continue,
                }
            }
            Ok(())
        }
        #[cfg(windows)]
        {
            use tokio::io::AsyncWriteExt;
            self.input.write_all(data.as_bytes()).await?;
            self.input.flush().await
        }
    }

    /// 終了済みならステータスを返して回収する。
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    /// 終了を待って回収する。呼び出し側は spec.timeout_secs 以下の期限を設定する。
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait().await
    }

    /// Unix は子孫を含むプロセスグループを SIGKILL し、直接の子を回収する。
    pub async fn cancel(&mut self) -> io::Result<()> {
        self.kill_group();
        let _ = self.child.start_kill();
        self.child.wait().await.map(|_| ())
    }

    fn kill_group(&mut self) {
        #[cfg(unix)]
        // リーダーの回収後も、保存したグループ ID で残る子孫を停止する。
        if let Some(pgid) = self.pgid.take() {
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
}

impl Drop for InteractiveLogin {
    fn drop(&mut self) {
        self.kill_group();
        let _ = self.child.start_kill();
        #[cfg(windows)]
        for reader in &self.readers {
            reader.abort();
        }
        // tokio Child の kill_on_drop が wait/reap を runtime に引き継ぐ。
    }
}

#[cfg(windows)]
fn read_pipe<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    mut pipe: R,
    tx: tokio::sync::mpsc::Sender<String>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut buffer = [0u8; 4096];
        while let Ok(n) = pipe.read(&mut buffer).await {
            if n == 0
                || tx
                    .send(String::from_utf8_lossy(&buffer[..n]).into_owned())
                    .await
                    .is_err()
            {
                break;
            }
        }
    })
}
