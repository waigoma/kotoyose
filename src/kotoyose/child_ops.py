"""Execute approved login and quota requests on a child link."""

from __future__ import annotations

import asyncio
from collections.abc import Awaitable, Callable
from contextlib import asynccontextmanager
from datetime import datetime, timezone
import os
from pathlib import Path
import sys
import tempfile
from typing import TYPE_CHECKING

from .child_identity import load_policy
from .child_pinned import (
    CLAUDE_LOGIN,
    CLAUDE_PROVIDERS,
    PinnedCommandRejected,
    login_spec,
    normalize_child_provider,
    pinned_profile,
    quota_command,
)
from .child_process_tree import TURN_PIDS, kill_pids, kill_process_group, new_turn_pids
from .child_protocol import Frame, LOGIN_CAP_SECONDS, LOGIN_MESSAGE_LIMIT, QUOTA_WINDOW_LIMIT, decode_frame, encode_frame
from .host_place import kill_session
from .print_cli_hooks import LoginFlowKind
from .print_cli_profiles import PrintCliLoginSpec, build_print_cli_env, resolve_print_cli_binary
from .runtime.claude_auth import _default_claude_config_dir, claude_dir_is_default

if TYPE_CHECKING:
    from .cli_login import PtyLoginSession

_REQUEST_LIMIT = 16
_QUOTA_TIMEOUT = 25
_ENV_KEYS = ("PATH", "HOME", "LANG", "TERM", "USERPROFILE", "SYSTEMROOT", "APPDATA", "LOCALAPPDATA")


def login_pty_supported() -> bool:
    return sys.platform == "linux"


def child_cli_env(provider: str, profile_id: str | None, *, login: bool = False) -> dict[str, str]:
    env = {key: os.environ[key] for key in _ENV_KEYS if key in os.environ}
    if provider in CLAUDE_PROVIDERS:
        explicit = (os.environ.get("CLAUDE_CONFIG_DIR") or "").strip()
        if explicit and not claude_dir_is_default(
            explicit, str(_default_claude_config_dir()), windows=sys.platform == "win32",
        ):
            env["CLAUDE_CONFIG_DIR"] = explicit
    elif provider == "codex":
        if os.environ.get("CODEX_HOME"):
            env["CODEX_HOME"] = os.environ["CODEX_HOME"]
    else:
        profile = pinned_profile(provider, profile_id)
        env.update(build_print_cli_env(profile, None))
        if login:
            env.update(profile.login_env)
    if login:
        env.setdefault("TERM", "xterm-256color")
        env.setdefault("BROWSER", "true")
    return env


def _windows_exe(binary: Path) -> Path:
    """Use an ``.exe``. A Windows shim must resolve to one before login or quota starts it."""
    if sys.platform != "win32" or binary.suffix.lower() not in {".cmd", ".bat"}:
        return binary
    from .child_windows import resolve_windows_shim

    executable, extra = resolve_windows_shim(str(binary), [])
    resolved = Path(executable)
    if extra or not resolved.is_absolute() or resolved.suffix.lower() != ".exe":
        raise FileNotFoundError(f"{binary.name} did not resolve to an .exe")
    return resolved


def resolve_child_binary(provider: str, profile_id: str | None, home: Path) -> Path:
    if provider in CLAUDE_PROVIDERS:
        from .claude_cli import child_claude_cli

        binary: Path | None = child_claude_cli(home)
    elif provider == "codex":
        from .child_components import providers, selected_cli

        row = next(row for row in providers() if row["id"] == "codex")
        default = "bundled" if Path(sys.executable).with_name("kotoyose-ready").is_file() else "system"
        binary = selected_cli(home, row, default=default)
    else:
        binary = resolve_print_cli_binary(pinned_profile(provider, profile_id))
    if binary is None:
        raise FileNotFoundError(provider)
    binary = Path(binary)
    if provider in CLAUDE_PROVIDERS or provider == "codex":
        binary = _windows_exe(binary)
    return binary


def _quota_argv(binary: Path, command: tuple[str, ...]) -> tuple[str, ...]:
    if sys.platform == "win32":
        from .child_windows import resolve_windows_shim

        executable, args = resolve_windows_shim(str(binary), list(command))
        return (executable, *args)
    return (str(binary), *command)


class ChildOps:
    def __init__(self, home: Path, send: Callable[[int, str, dict], Awaitable[None]]) -> None:
        self._home = home
        self._send_frame = send
        self._tasks: dict[int, asyncio.Task] = {}
        self._inputs: dict[int, asyncio.Future[str]] = {}
        self._login_homes: set[str] = set()
        self._down = False

    def begin_shutdown(self) -> None:
        if self._down:
            return
        self._down = True
        for task in self._tasks.values():
            if not task.cancelling():
                task.cancel()

    async def finish(self) -> None:
        self.begin_shutdown()
        await asyncio.gather(*self._tasks.values(), return_exceptions=True)

    async def handle(self, frame: Frame) -> asyncio.Task | None:
        """Handle a validated operation frame and reply immediately when at capacity."""
        if self._down:
            return
        stream = frame.stream
        task = self._tasks.get(stream)
        if frame.kind in {"login_cancel", "quota_cancel"}:
            if task is not None and not task.cancelling():
                task.cancel()
            return
        if frame.kind == "login_input":
            code = self._inputs.get(stream)
            if code is not None and not code.done():
                code.set_result(frame.payload["code"])
            return
        if task is not None:
            return
        if len(self._tasks) >= _REQUEST_LIMIT:
            await self._send(stream, f"{frame.kind}_error", {"message": "child busy"})
            return
        task = asyncio.create_task(self._run(frame))
        self._tasks[stream] = task
        task.add_done_callback(lambda _: self._tasks.pop(stream, None))
        return task

    async def _send(self, stream: int, kind: str, payload: dict) -> bool:
        try:
            decode_frame(encode_frame(stream, kind, payload))
        except ValueError:
            operation = kind.split("_", 1)[0]
            await self._send_frame(stream, f"{operation}_error", {"message": f"{operation} failed"})
            return False
        await self._send_frame(stream, kind, payload)
        return True

    def _provider_allowed(self, provider: str) -> bool:
        try:
            allowed = load_policy(self._home / "policy.json").logins
        except ValueError:
            return False
        return any(normalize_child_provider(name) == provider for name in allowed)

    async def _run(self, frame: Frame) -> None:
        stream, payload = frame.stream, frame.payload
        kind = frame.kind
        try:
            if kind == "login":
                async with asyncio.timeout(LOGIN_CAP_SECONDS):
                    await self._login(stream, payload)
            else:
                async with asyncio.timeout(_QUOTA_TIMEOUT):
                    await self._quota(stream, payload)
        except PinnedCommandRejected:
            await self._send(stream, f"{kind}_error", {"message": f"{kind} command does not match the pinned profile"})
        except TimeoutError:
            await self._send(stream, f"{kind}_error", {"message": f"{kind} timed out"})
        except FileNotFoundError:
            await self._send(stream, f"{kind}_error", {"message": "official CLI is unavailable"})
        except Exception:
            await self._send(stream, f"{kind}_error", {"message": f"{kind} failed"})

    async def _login(self, stream: int, payload: dict) -> None:
        if not login_pty_supported():
            message = (
                "Windows child does not support login relay yet"
                if sys.platform == "win32" else "Login relay requires a Linux child"
            )
            await self._send(stream, "login_error", {"message": message})
            return
        provider, profile_id = normalize_child_provider(payload["provider"]), payload.get("profile")
        if not self._provider_allowed(provider):
            await self._send(stream, "login_error", {"message": "login refused by child policy"})
            return
        spec, flow = login_spec(provider, profile_id)
        if tuple(payload["command"]) != spec.command or payload["flow"] != flow:
            raise PinnedCommandRejected
        if provider in self._login_homes:
            await self._send(stream, "login_error", {"message": "login already in progress for this child provider"})
            return
        self._login_homes.add(provider)
        try:
            await self._relay_login(stream, provider, profile_id, spec, flow)
        finally:
            self._login_homes.discard(provider)
            self._inputs.pop(stream, None)

    async def _relay_login(
        self, stream: int, provider: str, profile_id: str | None, spec: PrintCliLoginSpec, flow: LoginFlowKind,
    ) -> None:
        from .cli_login import (
            CliLoginStartupError, PtyLoginSession, _check_login_success, _wait_for_login_command, wait_for_pty_url,
        )

        binary = resolve_child_binary(provider, profile_id, self._home)
        env = child_cli_env(provider, profile_id, login=True)
        with tempfile.TemporaryDirectory(prefix="kotoyose-child-login-") as cwd:
            session = PtyLoginSession("", "", "", datetime.now(timezone.utc), binary, temp_cwd=Path(cwd))
            async with self._pty(session, spec.command, env):
                try:
                    url = await wait_for_pty_url(
                        session, spec.url_pattern, timeout_seconds=min(20, LOGIN_CAP_SECONDS), login_spec=spec,
                        code_prompt_pattern=spec.code_prompt_pattern if flow == "paste_code" else None,
                        user_code_pattern=spec.user_code_pattern if flow == "device_code" else None,
                    )
                except CliLoginStartupError as exc:
                    await self._send(stream, "login_error", {"message": str(exc)})
                    return
                if flow == "paste_code":
                    self._inputs[stream] = asyncio.get_running_loop().create_future()
                output = {"url": url, "user_code": session.user_code}
                if not await self._send(stream, "login_output", output):
                    return
                session.wipe_buffers()
                if flow == "paste_code":
                    await self._paste(stream, session)
                returncode = await _wait_for_login_command(session)
                success = not spec.status_command and _check_login_success(spec, returncode, session._output_buf)
            if provider not in CLAUDE_PROVIDERS and provider != "codex":
                if pinned_profile(provider, profile_id).classify_exit_code(returncode) == "timeout":
                    raise TimeoutError
            if spec.status_command and (flow != "paste_code" or returncode == 0):
                session.wipe_buffers()
                status_env = child_cli_env(provider, profile_id)
                async with self._pty(session, spec.status_command, status_env):
                    status = await _wait_for_login_command(session)
                    success = _check_login_success(spec, status, session._output_buf)
            await self._send(stream, "login_exit", {"returncode": returncode, "success": success})

    async def _paste(self, stream: int, session: PtyLoginSession) -> None:
        from .cli_login import write_pty_line

        code = self._inputs[stream]
        eof = asyncio.create_task(session._eof_event.wait())
        try:
            done, _ = await asyncio.wait((code, eof), return_when=asyncio.FIRST_COMPLETED)
            if code in done and not session._eof_event.is_set():
                await write_pty_line(session, code.result())
        finally:
            self._inputs.pop(stream, None)
            eof.cancel()
            await asyncio.gather(eof, return_exceptions=True)

    @staticmethod
    @asynccontextmanager
    async def _pty(session: PtyLoginSession, command: tuple[str, ...], env: dict[str, str]):
        from .cli_login import attach_pty_reader, close_master_fd, spawn_pty_process

        spawn = asyncio.create_task(spawn_pty_process(session.cli_binary, command, env=env, cwd=session.temp_cwd))
        cancelled = None
        # 起動が完了するまで、後始末に必要なプロセスと fd を受け取れるようにする。
        while True:
            try:
                proc, fd = await asyncio.shield(spawn)
                break
            except asyncio.CancelledError as exc:
                if spawn.cancelled():
                    raise
                cancelled = exc
            except Exception as exc:
                if cancelled is not None:
                    raise cancelled from exc
                raise
        if cancelled is not None:
            try:
                ChildOps._kill_process_session(proc)
            finally:
                os.close(fd)
            await proc.wait()
            raise cancelled
        session._process = proc
        try:
            attach_pty_reader(session, fd)
            yield
        finally:
            close_master_fd(session)
            ChildOps._kill_process_session(proc)
            await proc.wait()

    @staticmethod
    def _kill_process_session(process: asyncio.subprocess.Process) -> None:
        if process.returncode is not None:
            return
        kill_process_group(process.pid)
        kill_session(process.pid)

    async def _quota(self, stream: int, payload: dict) -> None:
        provider, profile_id = normalize_child_provider(payload["provider"]), payload.get("profile")
        if not self._provider_allowed(provider):
            await self._send(stream, "quota_error", {"message": "quota refused by child policy"})
            return
        command = quota_command(provider, profile_id)
        if command != tuple(payload["command"]):
            raise PinnedCommandRejected
        binary = resolve_child_binary(provider, profile_id, self._home)
        pids = new_turn_pids()
        tracking = TURN_PIDS.set(pids)
        try:
            if provider in CLAUDE_PROVIDERS:
                result = await self._claude_quota(binary, provider, command)
            elif provider == "codex":
                result = await self._codex_quota(binary)
            else:
                result = await self._print_quota(binary, provider, profile_id, command)
        finally:
            TURN_PIDS.reset(tracking)
            kill_pids(pids)
        await self._send(stream, "quota_result", _public_quota(result))

    @staticmethod
    async def _exec(binary: Path, command: tuple[str, ...], env: dict[str, str]) -> tuple[bytes, bytes, int]:
        from .connections_probe import _drain_probe_output, _stop_probe_process

        with tempfile.TemporaryDirectory(prefix="kotoyose-child-quota-") as cwd:
            proc = await asyncio.create_subprocess_exec(
                *_quota_argv(binary, command), cwd=cwd, env=env,
                stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
                start_new_session=sys.platform != "win32",
            )
            stdout, stderr = bytearray(), bytearray()
            try:
                await asyncio.gather(
                    _drain_probe_output(proc.stdout, stdout, 1024 * 1024),
                    _drain_probe_output(proc.stderr, stderr, 16 * 1024),
                )
                return bytes(stdout), bytes(stderr), await proc.wait()
            finally:
                if proc.returncode is None:
                    if sys.platform != "win32":
                        ChildOps._kill_process_session(proc)
                    await _stop_probe_process(proc)

    async def _claude_quota(self, binary: Path, provider: str, command: tuple[str, ...]) -> dict:
        from .connections_probe import classify_expiry_auth, parse_claude_auth_status, parse_claude_usage_output

        env = child_cli_env(provider, None)
        stdout, _, _ = await self._exec(binary, CLAUDE_LOGIN.status_command, env)
        status = parse_claude_auth_status(stdout)
        if status is not None and not status["logged_in"]:
            result = {"auth": "logged_out", "quota": [], "quota_source": "claude_cli_usage"}
        else:
            stdout, stderr, _ = await self._exec(binary, command, env)
            result = parse_claude_usage_output(stdout, stderr=stderr)
        if status is not None:
            if result["auth"] != "login_required":
                result["auth"] = classify_expiry_auth(
                    status["expires_dt"], logged_in=status["logged_in"], now=datetime.now(timezone.utc),
                )
            result["plan"] = status["plan"]
            result["expires_at"] = status["expires_dt"]
        return result

    async def _print_quota(self, binary: Path, provider: str, profile_id: str | None, command: tuple[str, ...]) -> dict:
        from .connections_probe import _QUOTA_RPC_LINE_LIMIT, _exchange_quota_rpc
        from .print_cli_hooks import get_quota_parser

        profile = pinned_profile(provider, profile_id)
        env = child_cli_env(provider, profile_id)
        rpc = profile.quota_rpc
        if rpc is not None:
            with tempfile.TemporaryDirectory(prefix="kotoyose-child-quota-") as cwd:
                proc = await asyncio.create_subprocess_exec(
                    *_quota_argv(binary, command), cwd=cwd, env=env,
                    stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
                    start_new_session=sys.platform != "win32", limit=_QUOTA_RPC_LINE_LIMIT,
                )
                result = await _exchange_quota_rpc(proc, rpc, rpc.timeout_seconds)
        else:
            stdout, stderr, code = await self._exec(binary, command, env)
            result = get_quota_parser(profile.parse_quota)(stdout, stderr=stderr)
            if code != 0 and result["auth"] == "ok":
                result = {"auth": "unknown", "quota": [], "last_error": "quota command failed"}
        result.setdefault("quota_source", profile.quota_source or "print_cli_usage")
        return result

    @staticmethod
    async def _codex_quota(binary: Path) -> dict:
        from .config import Connection
        from .connection_state_store import ConnectionStateStore
        from .connections_probe import probe_codex_connection

        conn = Connection(provider="codex", kind="subscription", data_policy="no_training")
        return await probe_codex_connection(
            "child", conn, cli_binary=binary, store=ConnectionStateStore(), inspect_expiry=False,
            fixed_env=child_cli_env("codex", None),
        )


def _public_quota(result: dict) -> dict:
    from .connection_state_store import normalize_quota_list

    expires = result.get("expires_at")
    quota = normalize_quota_list(result.get("quota") or [], default_source=result.get("quota_source"))
    for item in quota:
        item["window"] = item["window"][:QUOTA_WINDOW_LIMIT]
        if "label" in item:
            item["label"] = item["label"][:LOGIN_MESSAGE_LIMIT]
    return {
        "auth": result["auth"],
        "quota": quota,
        "quota_source": result.get("quota_source"),
        "plan": result.get("plan"),
        "expires_at": expires.isoformat() if isinstance(expires, datetime) else expires,
        "last_error": "quota unavailable" if result.get("last_error") else None,
    }
