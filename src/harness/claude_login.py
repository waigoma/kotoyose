"""Official Claude Code CLI PTY login and setup-token session manager."""

from __future__ import annotations

import asyncio
import codecs
from collections.abc import Awaitable, Callable
import contextlib
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone
import errno
import fcntl
import os
from pathlib import Path
import pty
import re
import shutil
import signal
import struct
import tempfile
import termios
from typing import Any, Literal
import uuid

import structlog

from .config import Connection, HarnessConfig, get_config
from .connection_state_store import ConnectionStateStore, get_connection_state_store
from .connections_probe import (
    classify_expiry_auth,
    probe_connection,
    resolve_connection_cli_binary,
    run_claude_auth_status,
)
from .secret_store import SecretStore, get_secret_store

log = structlog.get_logger()

DEFAULT_CLAUDE_LOGIN_TTL_SECONDS = 10 * 60
DEFAULT_START_TIMEOUT_SECONDS = 20.0
DEFAULT_SUBMIT_TIMEOUT_SECONDS = 60.0
_CLOSE_REAP_TIMEOUT_SECONDS = 2.0
_MAX_OUTPUT_BUFFER_CHARS = 4096
_ERROR_TEXT_MAX_LEN = 200
_URL_SETTLE_SECONDS = 0.15

_CLAUDE_SUBSCRIPTION_PROVIDERS = frozenset({"claude", "anthropic"})
_CLAUDE_COMMAND_LOGIN: tuple[str, ...] = ("auth", "login", "--claudeai")
_CLAUDE_COMMAND_SETUP_TOKEN: tuple[str, ...] = ("setup-token",)
_ALLOWED_CLAUDE_COMMANDS = frozenset({_CLAUDE_COMMAND_LOGIN, _CLAUDE_COMMAND_SETUP_TOKEN})
_PTY_ENV_KEYS = ("PATH", "HOME", "LANG", "TERM")

_ANSI_SEQUENCE_RE = re.compile(
    r"\x1b(?:\][^\x07\x1b]*(?:\x07|\x1b\\)|\[[0-?]*[ -/]*[@-~]|[@-Z\\-_])"
)
_CONTROL_CHARS_RE = re.compile(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]")
_OAUTH_URL_TERMINATED_RE = re.compile(
    r"(https://(?:claude\.com|claude\.ai|platform\.claude\.com)/[^\s<>\"'\x00-\x1f\x7f]+)(?=\s)"
)
_OAUTH_URL_RE = re.compile(
    r"https://(?:claude\.com|claude\.ai|platform\.claude\.com)/[^\s<>\"'\x00-\x1f\x7f]+"
)
_SETUP_TOKEN_RE = re.compile(r"sk-ant-oat[0-9A-Za-z_-]+")
_REDACT_TOKEN_RE = re.compile(r"sk-ant-[0-9A-Za-z_-]+")
_REDACT_URL_RE = re.compile(r"https?://\S+")


class ClaudeLoginConflictError(RuntimeError):
    """Raised when a Claude PTY login/setup-token session is already active for a connection."""


class ClaudeLoginNotSupportedError(ValueError):
    """Raised when Claude login/setup-token is requested for an incompatible connection or missing CLI."""


class ClaudeLoginInvalidCodeError(ValueError):
    """Raised when the pasted authorization code fails input validation."""


class ClaudeLoginSessionNotFoundError(KeyError):
    """Raised when a Claude login/setup-token session ID does not exist for the connection."""


class ClaudeLoginStartupError(RuntimeError):
    """Raised when the Claude CLI fails to start or exits before printing an OAuth URL."""


def strip_ansi(text: str) -> str:
    """Strip ANSI/OSC/CSI escape sequences and normalize carriage returns."""
    cleaned = _ANSI_SEQUENCE_RE.sub("", text)
    cleaned = cleaned.replace("\r\n", "\n").replace("\r", "\n")
    return _CONTROL_CHARS_RE.sub("", cleaned)


def extract_claude_oauth_url(text: str, *, require_terminated: bool = True) -> str | None:
    """Return the first official Claude OAuth URL from stripped PTY output."""
    cleaned = strip_ansi(text)
    pattern = _OAUTH_URL_TERMINATED_RE if require_terminated else _OAUTH_URL_RE
    match = pattern.search(cleaned)
    return match.group(1 if require_terminated else 0) if match is not None else None


def extract_setup_token(text: str) -> str | None:
    """Extract the `sk-ant-oat...` setup-token from stripped CLI output."""
    cleaned = strip_ansi(text)
    for line in cleaned.splitlines():
        match = _SETUP_TOKEN_RE.search(line)
        if match is not None:
            return match.group(0)
    return None


def validate_claude_code(code: str) -> str:
    """Validate pasted OAuth code: 1-512 printable chars, no whitespace or newlines."""
    if not isinstance(code, str) or not (1 <= len(code) <= 512):
        raise ClaudeLoginInvalidCodeError("Code must be between 1 and 512 characters")
    if any(ch.isspace() or not ch.isprintable() for ch in code):
        raise ClaudeLoginInvalidCodeError("Code must contain only printable non-whitespace characters")
    return code


def _sanitize_error_line(text: str, *, fallback: str) -> str:
    """Extract a short, redacted error line without tokens or OAuth URLs."""
    cleaned = strip_ansi(text)
    lines = [line.strip() for line in cleaned.splitlines() if line.strip()]
    for line in reversed(lines):
        redacted = _REDACT_TOKEN_RE.sub("[redacted]", line)
        redacted = _REDACT_URL_RE.sub("[url]", redacted)
        collapsed = " ".join(redacted.split())
        if collapsed:
            return collapsed[:_ERROR_TEXT_MAX_LEN]
    return fallback[:_ERROR_TEXT_MAX_LEN]


def _resolve_claude_cli(
    cfg: HarnessConfig,
    conn_id: str,
    conn: Connection,
    execution_service: Any = None,
) -> Path | None:
    cli_binary = resolve_connection_cli_binary(cfg, conn_id, conn, execution_service)
    if cli_binary is not None:
        return cli_binary
    found = shutil.which("claude")
    return Path(found) if found else None


def _build_pty_env(config_dir: Path) -> dict[str, str]:
    """Build minimal PTY environment with `BROWSER=true` and no inherited API/OAuth tokens."""
    env = {k: os.environ[k] for k in _PTY_ENV_KEYS if k in os.environ}
    env.setdefault("TERM", "xterm-256color")
    env["BROWSER"] = "true"
    env["CLAUDE_CONFIG_DIR"] = str(config_dir)
    return env


def _ensure_config_dir_0700(path: Path) -> None:
    """Create `config_dir` with mode 0700 if missing, without opening files inside it."""
    if not path.exists():
        path.mkdir(parents=True, mode=0o700, exist_ok=True)
        os.chmod(path, 0o700)


@dataclass
class ClaudeLoginSession:
    """In-memory state for a single interactive Claude CLI PTY session."""

    session_id: str
    connection_id: str
    kind: Literal["login", "setup_token"]
    url: str
    expires_at: datetime
    cli_binary: Path
    config_dir: Path
    temp_config_dir: Path | None = None
    temp_cwd: Path | None = None
    state: Literal["waiting_for_code", "submitting", "completed", "failed", "expired", "cancelled"] = "waiting_for_code"
    error: str | None = None
    result: dict[str, Any] | None = None
    _process: asyncio.subprocess.Process | None = field(default=None, repr=False)
    _master_fd: int | None = field(default=None, repr=False)
    _loop: asyncio.AbstractEventLoop | None = field(default=None, repr=False)
    _decoder: Any = field(default=None, repr=False)
    _output_buf: str = field(default="", repr=False)
    _eof_event: asyncio.Event | None = field(default=None, repr=False)
    _data_event: asyncio.Event | None = field(default=None, repr=False)
    _expiry_task: asyncio.Task[None] | None = field(default=None, repr=False)
    _lock: asyncio.Lock = field(default_factory=asyncio.Lock, repr=False)

    def append_output_bytes(self, chunk: bytes) -> None:
        if not chunk:
            return
        if self._decoder is None:
            self._decoder = codecs.getincrementaldecoder("utf-8")("replace")
        text = self._decoder.decode(chunk, final=False)
        if text:
            combined = self._output_buf + text
            if len(combined) > _MAX_OUTPUT_BUFFER_CHARS:
                combined = combined[-_MAX_OUTPUT_BUFFER_CHARS:]
            self._output_buf = combined

    def wipe_buffers(self) -> None:
        self._output_buf = ""
        self._decoder = None

    def public_view(self) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "session_id": self.session_id,
            "connection_id": self.connection_id,
            "kind": self.kind,
            "state": self.state,
            "url": self.url if self.state == "waiting_for_code" else None,
            "expires_at": self.expires_at.isoformat(),
            "error": self.error,
        }
        if self.state == "completed" and self.result is not None:
            payload.update(self.result)
        return payload


_SESSIONS: dict[str, ClaudeLoginSession] = {}
_ACTIVE_BY_CONNECTION: dict[str, str] = {}
_SESSION_LOCK = asyncio.Lock()


def _close_master_fd(session: ClaudeLoginSession) -> None:
    fd = session._master_fd
    if fd is None:
        return
    session._master_fd = None
    if session._loop is not None:
        with contextlib.suppress(RuntimeError, ValueError):
            session._loop.remove_reader(fd)
    with contextlib.suppress(OSError):
        os.close(fd)


async def _terminate_pty_process(proc: asyncio.subprocess.Process | None) -> None:
    if proc is None:
        return
    if proc.returncode is None:
        pid = proc.pid
        with contextlib.suppress(ProcessLookupError, PermissionError, OSError):
            os.killpg(pid, signal.SIGTERM)
        try:
            await asyncio.wait_for(proc.wait(), timeout=0.4)
        except TimeoutError:
            with contextlib.suppress(ProcessLookupError, PermissionError, OSError):
                os.killpg(pid, signal.SIGKILL)
            with contextlib.suppress(ProcessLookupError):
                proc.kill()
            with contextlib.suppress(TimeoutError, BaseException):
                await asyncio.wait_for(proc.wait(), timeout=_CLOSE_REAP_TIMEOUT_SECONDS)


async def _cleanup_session_resources(
    session: ClaudeLoginSession,
    *,
    cancel_expiry_task: bool = True,
) -> None:
    if cancel_expiry_task and session._expiry_task is not None:
        current = asyncio.current_task()
        if session._expiry_task is not current and not session._expiry_task.done():
            session._expiry_task.cancel()
            with contextlib.suppress(asyncio.CancelledError, BaseException):
                await session._expiry_task
        session._expiry_task = None

    proc = session._process
    session._process = None
    await _terminate_pty_process(proc)
    _close_master_fd(session)
    session.wipe_buffers()

    if session.temp_config_dir is not None:
        shutil.rmtree(session.temp_config_dir, ignore_errors=True)
        session.temp_config_dir = None
    if session.temp_cwd is not None:
        shutil.rmtree(session.temp_cwd, ignore_errors=True)
        session.temp_cwd = None

    if _ACTIVE_BY_CONNECTION.get(session.connection_id) == session.session_id:
        _ACTIVE_BY_CONNECTION.pop(session.connection_id, None)


def _attach_pty_reader(session: ClaudeLoginSession, master_fd: int) -> None:
    loop = asyncio.get_running_loop()
    session._loop = loop
    session._master_fd = master_fd
    session._eof_event = asyncio.Event()
    session._data_event = asyncio.Event()
    os.set_blocking(master_fd, False)

    def _on_readable() -> None:
        if session._master_fd != master_fd:
            return
        while True:
            try:
                chunk = os.read(master_fd, 4096)
            except BlockingIOError:
                break
            except OSError as exc:
                if exc.errno in (errno.EIO, errno.EBADF):
                    _close_master_fd(session)
                    if session._eof_event is not None:
                        session._eof_event.set()
                    if session._data_event is not None:
                        session._data_event.set()
                    return
                _close_master_fd(session)
                if session._eof_event is not None:
                    session._eof_event.set()
                if session._data_event is not None:
                    session._data_event.set()
                return
            if not chunk:
                _close_master_fd(session)
                if session._eof_event is not None:
                    session._eof_event.set()
                if session._data_event is not None:
                    session._data_event.set()
                return
            session.append_output_bytes(chunk)
            if session._data_event is not None:
                session._data_event.set()

    loop.add_reader(master_fd, _on_readable)


async def _spawn_claude_pty(
    cli_binary: Path,
    command_args: tuple[str, ...],
    *,
    config_dir: Path,
    cwd: Path,
) -> tuple[asyncio.subprocess.Process, int]:
    """Start an allow-listed Claude CLI command inside a fresh PTY (never a shell)."""
    if command_args not in _ALLOWED_CLAUDE_COMMANDS:
        raise ValueError(f"Disallowed Claude CLI command: {command_args!r}")

    env = _build_pty_env(config_dir)
    master_fd, slave_fd = pty.openpty()
    try:
        with contextlib.suppress(OSError):
            fcntl.ioctl(slave_fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 1024, 0, 0))
        with contextlib.suppress(termios.error, OSError):
            attrs = termios.tcgetattr(slave_fd)
            attrs[3] &= ~termios.ECHO
            termios.tcsetattr(slave_fd, termios.TCSANOW, attrs)

        process = await asyncio.create_subprocess_exec(
            str(cli_binary),
            *command_args,
            stdin=slave_fd,
            stdout=slave_fd,
            stderr=slave_fd,
            cwd=str(cwd),
            env=env,
            start_new_session=True,
        )
    except BaseException:
        with contextlib.suppress(OSError):
            os.close(master_fd)
        raise
    finally:
        with contextlib.suppress(OSError):
            os.close(slave_fd)

    return process, master_fd


async def _wait_for_oauth_url(session: ClaudeLoginSession, *, timeout_seconds: float) -> str:
    """Wait until the PTY prints a Claude OAuth URL or fail fast if the CLI exits."""
    assert session._data_event is not None
    assert session._eof_event is not None
    loop = asyncio.get_running_loop()
    deadline = loop.time() + max(0.05, timeout_seconds)
    unterminated_since: float | None = None

    while True:
        terminated_url = extract_claude_oauth_url(session._output_buf, require_terminated=True)
        if terminated_url is not None:
            return terminated_url

        candidate_url = extract_claude_oauth_url(session._output_buf, require_terminated=False)
        if candidate_url is not None:
            if session._eof_event.is_set():
                return candidate_url
            now = loop.time()
            if unterminated_since is None:
                unterminated_since = now
            elif now - unterminated_since >= _URL_SETTLE_SECONDS:
                return candidate_url

        if session._eof_event.is_set():
            proc = session._process
            exit_code = None
            if proc is not None:
                with contextlib.suppress(TimeoutError):
                    exit_code = await asyncio.wait_for(proc.wait(), timeout=0.5)
            fallback = (
                f"Claude CLI exited with status {exit_code}"
                if exit_code is not None
                else "Claude CLI exited before printing sign-in URL"
            )
            raise ClaudeLoginStartupError(_sanitize_error_line(session._output_buf, fallback=fallback))

        remaining = deadline - loop.time()
        if remaining <= 0:
            raise ClaudeLoginStartupError("Timed out waiting for Claude CLI sign-in URL")

        wait_slice = remaining
        if unterminated_since is not None:
            wait_slice = min(wait_slice, max(0.01, _URL_SETTLE_SECONDS - (loop.time() - unterminated_since)))

        session._data_event.clear()
        with contextlib.suppress(TimeoutError):
            await asyncio.wait_for(session._data_event.wait(), timeout=wait_slice)


async def _expire_if_elapsed(session: ClaudeLoginSession, now: datetime | None = None) -> bool:
    ref = now or datetime.now(timezone.utc)
    if session.state == "waiting_for_code" and ref >= session.expires_at:
        session.state = "expired"
        session.error = "Login session expired"
        await _cleanup_session_resources(session)
        log.info("claude_login.failed", connection=session.connection_id, session_id=session.session_id)
        return True
    return False


async def _watch_expiry(session: ClaudeLoginSession) -> None:
    try:
        remaining = max(0.0, (session.expires_at - datetime.now(timezone.utc)).total_seconds())
        await asyncio.sleep(remaining)
        async with session._lock:
            if session.state == "waiting_for_code":
                session.state = "expired"
                session.error = "Login session expired"
                await _cleanup_session_resources(session, cancel_expiry_task=False)
                log.info(
                    "claude_login.failed",
                    connection=session.connection_id,
                    session_id=session.session_id,
                )
    except asyncio.CancelledError:
        return


def _validate_claude_connection(
    cfg: HarnessConfig,
    conn_id: str,
    kind: Literal["login", "setup_token"],
) -> Connection:
    conn = cfg.connections.get(conn_id)
    if conn is None:
        raise KeyError(conn_id)
    if conn.kind != "subscription" or conn.provider.lower() not in _CLAUDE_SUBSCRIPTION_PROVIDERS:
        raise ClaudeLoginNotSupportedError(
            "Claude CLI login is only supported for Claude subscription connections"
        )
    if kind == "login":
        if conn.config_dir is None:
            raise ClaudeLoginNotSupportedError(
                "Claude auth login requires a connection with config_dir"
            )
    elif kind == "setup_token":
        if conn.config_dir is not None or conn.secret_name is None:
            raise ClaudeLoginNotSupportedError(
                "Claude setup-token requires a secret-backed Claude subscription connection"
            )
    return conn


async def start_claude_login_session(
    conn_id: str,
    *,
    kind: Literal["login", "setup_token"],
    cfg: HarnessConfig | None = None,
    execution_service: Any = None,
    ttl_seconds: float | None = None,
    start_timeout: float | None = None,
) -> dict[str, Any]:
    """Start an interactive Claude CLI PTY session (`auth login --claudeai` or `setup-token`)."""
    active_cfg = cfg or get_config()
    conn = _validate_claude_connection(active_cfg, conn_id, kind)
    cli_binary = _resolve_claude_cli(active_cfg, conn_id, conn, execution_service)
    if cli_binary is None:
        raise ClaudeLoginNotSupportedError("Claude CLI binary is not configured or on PATH")

    async with _SESSION_LOCK:
        active_id = _ACTIVE_BY_CONNECTION.get(conn_id)
        if active_id is not None:
            existing = _SESSIONS.get(active_id)
            if existing is not None:
                await _expire_if_elapsed(existing)
                if existing.state in {"waiting_for_code", "submitting"}:
                    raise ClaudeLoginConflictError(
                        f"Claude login already in progress for connection '{conn_id}'"
                    )
            _ACTIVE_BY_CONNECTION.pop(conn_id, None)

        temp_config_dir: Path | None = None
        temp_cwd = Path(tempfile.mkdtemp(prefix="ahs-claude-pty-cwd-"))
        if kind == "login":
            assert conn.config_dir is not None
            config_dir = conn.config_dir
            _ensure_config_dir_0700(config_dir)
            cmd_args = _CLAUDE_COMMAND_LOGIN
        else:
            temp_config_dir = Path(tempfile.mkdtemp(prefix="ahs-claude-setup-token-"))
            os.chmod(temp_config_dir, 0o700)
            config_dir = temp_config_dir
            cmd_args = _CLAUDE_COMMAND_SETUP_TOKEN

        effective_ttl = DEFAULT_CLAUDE_LOGIN_TTL_SECONDS if ttl_seconds is None else ttl_seconds
        effective_start_timeout = DEFAULT_START_TIMEOUT_SECONDS if start_timeout is None else start_timeout
        session = ClaudeLoginSession(
            session_id=uuid.uuid4().hex,
            connection_id=conn_id,
            kind=kind,
            url="",
            expires_at=datetime.now(timezone.utc) + timedelta(seconds=effective_ttl),
            cli_binary=cli_binary,
            config_dir=config_dir,
            temp_config_dir=temp_config_dir,
            temp_cwd=temp_cwd,
        )

        try:
            proc, master_fd = await _spawn_claude_pty(
                cli_binary,
                cmd_args,
                config_dir=config_dir,
                cwd=temp_cwd,
            )
            session._process = proc
            _attach_pty_reader(session, master_fd)
            url = await _wait_for_oauth_url(session, timeout_seconds=effective_start_timeout)
            session.url = url
        except BaseException:
            await _cleanup_session_resources(session, cancel_expiry_task=False)
            raise

        _SESSIONS[session.session_id] = session
        _ACTIVE_BY_CONNECTION[conn_id] = session.session_id
        session._expiry_task = asyncio.create_task(_watch_expiry(session))
        log.info("claude_login.started", connection=conn_id, session_id=session.session_id)
        return {
            "session_id": session.session_id,
            "url": session.url,
            "expires_at": session.expires_at.isoformat(),
        }


async def _write_pty_line(session: ClaudeLoginSession, line: str) -> None:
    fd = session._master_fd
    if fd is None:
        raise OSError("PTY is closed")
    data = (line + "\r").encode("utf-8")
    view = memoryview(data)
    written = 0
    while written < len(view):
        try:
            n = os.write(fd, view[written:])
            if n <= 0:
                raise OSError("Short write to PTY")
            written += n
        except BlockingIOError:
            await asyncio.sleep(0.01)


async def submit_claude_login_code(
    conn_id: str,
    session_id: str,
    code: str,
    *,
    kind: Literal["login", "setup_token"],
    cfg: HarnessConfig | None = None,
    execution_service: Any = None,
    state_store: ConnectionStateStore | None = None,
    secret_store: SecretStore | None = None,
    save_secret: Callable[[str, str], Awaitable[dict[str, Any]]] | None = None,
    submit_timeout: float | None = None,
) -> dict[str, Any]:
    """Send the pasted OAuth code to the PTY and wait up to 60s for completion."""
    validated_code = validate_claude_code(code)
    session = _SESSIONS.get(session_id)
    if session is None or session.connection_id != conn_id or session.kind != kind:
        raise ClaudeLoginSessionNotFoundError(session_id)

    active_cfg = cfg or get_config()
    conn = active_cfg.connections.get(conn_id)
    if conn is None:
        raise KeyError(conn_id)

    async with session._lock:
        if await _expire_if_elapsed(session):
            return {"state": "failed", "error": session.error or "Login session expired"}
        if session.state != "waiting_for_code":
            raise ClaudeLoginConflictError(f"Login session is already {session.state}")

        session.state = "submitting"
        # Wipe initial banner / OAuth URL before reading post-code CLI output.
        session.wipe_buffers()

        proc = session._process
        if proc is None or session._master_fd is None:
            session.state = "failed"
            session.error = "Claude CLI process is no longer running"
            await _cleanup_session_resources(session)
            log.info("claude_login.failed", connection=conn_id, session_id=session_id)
            return {"state": "failed", "error": session.error}

        try:
            await _write_pty_line(session, validated_code)
        except OSError as exc:
            session.state = "failed"
            session.error = f"Failed to send code to Claude CLI: {type(exc).__name__}"
            await _cleanup_session_resources(session)
            log.info("claude_login.failed", connection=conn_id, session_id=session_id)
            return {"state": "failed", "error": session.error}
        finally:
            validated_code = ""

        effective_timeout = DEFAULT_SUBMIT_TIMEOUT_SECONDS if submit_timeout is None else submit_timeout
        try:
            await asyncio.wait_for(proc.wait(), timeout=effective_timeout)
            if session._eof_event is not None and not session._eof_event.is_set():
                with contextlib.suppress(TimeoutError):
                    await asyncio.wait_for(session._eof_event.wait(), timeout=0.5)
        except TimeoutError:
            session.state = "failed"
            session.error = "Claude CLI timed out waiting for authentication"
            await _cleanup_session_resources(session)
            log.info("claude_login.failed", connection=conn_id, session_id=session_id)
            return {"state": "failed", "error": session.error}

        if session.state == "cancelled":
            await _cleanup_session_resources(session)
            return {"state": "failed", "error": "Login cancelled"}

        returncode = proc.returncode
        raw_output = session._output_buf
        session.wipe_buffers()

        try:
            if returncode != 0:
                sanitized = _sanitize_error_line(
                    raw_output,
                    fallback=f"Claude CLI exited with status {returncode}",
                )
                session.state = "failed"
                session.error = sanitized
                log.info("claude_login.failed", connection=conn_id, session_id=session_id)
                return {"state": "failed", "error": sanitized}

            if kind == "login":
                raw_output = ""
                status_env = _build_pty_env(session.config_dir)
                status_env.pop("CLAUDE_CONFIG_DIR", None)
                status_info, _ = await run_claude_auth_status(
                    session.cli_binary,
                    session.config_dir,
                    extra_env=status_env,
                )
                if status_info is None or not status_info["logged_in"]:
                    session.state = "failed"
                    session.error = "Claude login did not complete"
                    log.info("claude_login.failed", connection=conn_id, session_id=session_id)
                    return {"state": "failed", "error": session.error}

                target_store = state_store or get_connection_state_store()
                now = datetime.now(timezone.utc)
                auth_state = classify_expiry_auth(status_info["expires_dt"], logged_in=True, now=now)
                await target_store.upsert(
                    conn_id,
                    auth=auth_state,
                    expires_at=status_info["expires_dt"],
                    plan=status_info["plan"],
                    last_error=None,
                    checked_at=now,
                )
                try:
                    await probe_connection(
                        conn_id,
                        cfg=active_cfg,
                        execution_service=execution_service,
                        store=target_store,
                    )
                except Exception:
                    pass

                result = {
                    "state": "completed",
                    "logged_in": True,
                    "login_expires_at": status_info["login_expires_at"],
                    "plan": status_info["plan"],
                    "email": status_info["email"],
                }
                session.state = "completed"
                session.error = None
                session.result = result
                log.info("claude_login.completed", connection=conn_id, session_id=session_id)
                return result

            # setup_token flow
            token = extract_setup_token(raw_output)
            raw_output = ""
            if not token:
                session.state = "failed"
                session.error = "No setup-token found in Claude CLI output"
                log.info("claude_login.failed", connection=conn_id, session_id=session_id)
                return {"state": "failed", "error": session.error}

            secret_name = conn.secret_name
            if not secret_name:
                token = ""
                session.state = "failed"
                session.error = "Connection has no secret store target"
                log.info("claude_login.failed", connection=conn_id, session_id=session_id)
                return {"state": "failed", "error": session.error}

            try:
                if save_secret is not None:
                    meta = await save_secret(secret_name, token)
                else:
                    target_secret_store = secret_store or get_secret_store()
                    meta = await target_secret_store.set(
                        secret_name,
                        token,
                        purpose="Claude subscription OAuth token",
                    )
            finally:
                token = ""

            target_store = state_store or get_connection_state_store()
            await target_store.upsert(
                conn_id,
                auth="ok",
                last_error=None,
                checked_at=datetime.now(timezone.utc),
            )

            result = {
                "state": "completed",
                "secret": meta["name"],
                "updated_at": meta["updated_at"],
            }
            session.state = "completed"
            session.error = None
            session.result = result
            log.info("claude_login.completed", connection=conn_id, session_id=session_id)
            return result
        finally:
            raw_output = ""
            await _cleanup_session_resources(session)


async def get_claude_login_status(
    conn_id: str,
    session_id: str,
    *,
    kind: Literal["login", "setup_token"],
) -> dict[str, Any]:
    """Return current session status (`waiting_for_code`/`submitting`/`completed`/`failed`/`expired`/`cancelled`)."""
    session = _SESSIONS.get(session_id)
    if session is None or session.connection_id != conn_id or session.kind != kind:
        raise ClaudeLoginSessionNotFoundError(session_id)
    await _expire_if_elapsed(session)
    return session.public_view()


async def cancel_claude_login_session(
    conn_id: str,
    session_id: str,
    *,
    kind: Literal["login", "setup_token"],
) -> dict[str, Any]:
    """Cancel an active Claude PTY login/setup-token session and kill its process."""
    session = _SESSIONS.get(session_id)
    if session is None or session.connection_id != conn_id or session.kind != kind:
        raise ClaudeLoginSessionNotFoundError(session_id)
    if session.state in {"waiting_for_code", "submitting"}:
        session.state = "cancelled"
        session.error = "Login cancelled"
        await _cleanup_session_resources(session)
        log.info("claude_login.cancelled", connection=conn_id, session_id=session_id)
    return session.public_view()


async def shutdown_claude_login_sessions() -> None:
    """Kill and clean up all active Claude PTY sessions during app shutdown."""
    for session in list(_SESSIONS.values()):
        await _cleanup_session_resources(session)
    _ACTIVE_BY_CONNECTION.clear()
    _SESSIONS.clear()
