"""systemd scope と bubblewrap で host command を隔離実行する worker。"""

from __future__ import annotations

import asyncio
import errno
import inspect
import math
import os
import select
import shutil
import time
import textwrap
from pathlib import Path
from typing import Literal

from .execution_jobs import CommandJob, WorkerResult


StopConfirmation = Literal["confirmed", "unconfirmed"]
_FIXED_PATH = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
_CREDENTIAL_KEYS = frozenset(
    {"CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"}
)
_FORBIDDEN_ENV_KEYS = _CREDENTIAL_KEYS | frozenset(
    {"HOME", "PATH", "DOCKER_HOST", "DOCKER_CONTEXT", "ANTHROPIC_BASE_URL",
     "OPENAI_API_KEY", "OPENAI_BASE_URL", "CODEX_HOME", "AHS_NATIVE_CODEX_BINARY"}
)
_CONTROL_OUTPUT_LIMIT = 64 * 1024
_CONTROL_TIMEOUT = 15.0
_READ_CHUNK_SIZE = 64 * 1024
_TMPFS_BYTES = 64 * 1024 * 1024
_MAX_REAP_SECONDS = 5.0
_SUPERVISOR_RELEASE_WAIT_SECONDS = 1.0
_SUPERVISOR_PYTHON = "/usr/bin/python3"


def _controller_environment() -> dict[str, str]:
    """user systemd 接続に必要な値だけを制御プロセスへ渡す。"""
    environment = {"PATH": _FIXED_PATH, "LANG": "C.UTF-8"}
    for key in ("XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"):
        if key in os.environ:
            environment[key] = os.environ[key]
    return environment


_SCOPE_WRAPPER_SCRIPT = textwrap.dedent(
    """
    import os
    import select
    import signal
    import subprocess
    import sys
    import time

    status_fd = int(sys.argv[1])
    release_fd = int(sys.argv[2])
    command = sys.argv[3:]

    def keep_scope_alive(_signum, _frame):
        pass

    # systemd の TERM が bwrap を終了させても、外側の controller が scope に
    # 残ることで、cgroup.events の終了通知を観測する時間を確保する。
    signal.signal(signal.SIGTERM, keep_scope_alive)
    try:
        env = {"PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/tmp", "LANG": "C.UTF-8"}
        child = subprocess.Popen(command, close_fds=True, env=env)
        code = child.wait()
    except OSError:
        code = 127
    os.write(status_fd, (str(code) + "\\n").encode("ascii"))
    os.close(status_fd)
    # fd 移譲中に release pipe が閉じられても、停止の観測時間を確保する。
    try:
        readable, _, _ = select.select([release_fd], [], [], 1.0)
        released = os.read(release_fd, 1) if readable else b""
    except OSError:
        released = b""
    os.close(release_fd)
    if not released:
        time.sleep(1.0)
    else:
        time.sleep(0.1)
    """
).strip()


class _OutputLimitExceeded(Exception):
    """command output が設定済みの上限を超えた。"""


class _OutputCollector:
    def __init__(self, limit: int) -> None:
        self.limit = limit
        self.total = 0
        self.stdout = bytearray()
        self.stderr = bytearray()

    def append(self, stream: str, chunk: bytes) -> None:
        if self.total + len(chunk) > self.limit:
            raise _OutputLimitExceeded
        self.total += len(chunk)
        (self.stdout if stream == "stdout" else self.stderr).extend(chunk)


def _validate_identifier(value: str, field: str) -> None:
    if not isinstance(value, str) or not value or any(
        char not in "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.-"
        for char in value
    ) or not value[0].isalnum():
        raise ValueError(f"invalid {field}")


def _validate_workspace(workspace: Path) -> Path:
    if not isinstance(workspace, Path) or workspace == Path("/") or workspace.is_symlink():
        raise ValueError("workspace must be a non-root canonical directory")
    try:
        resolved = workspace.resolve(strict=True)
    except (OSError, RuntimeError) as exc:
        raise ValueError("workspace must resolve to an existing directory") from exc
    if resolved == Path("/") or not resolved.is_dir():
        raise ValueError("workspace must be a non-root directory")
    if any(char in str(resolved) for char in (",", "\r", "\n")):
        raise ValueError("workspace path contains an unsupported character")
    return resolved


def _validate_cwd(workspace: Path, cwd: str) -> str:
    if not isinstance(cwd, str) or not cwd or Path(cwd).is_absolute() or ".." in Path(cwd).parts:
        raise ValueError("cwd must be a relative path inside workspace")
    candidate = workspace / cwd
    current = workspace
    for part in Path(cwd).parts:
        current /= part
        if current.is_symlink():
            raise ValueError("cwd must not traverse a symlink")
    try:
        resolved = candidate.resolve(strict=False)
    except (OSError, RuntimeError) as exc:
        raise ValueError("cwd could not be resolved") from exc
    if not resolved.is_relative_to(workspace):
        raise ValueError("cwd resolves outside workspace")
    if candidate.exists() and not candidate.is_dir():
        raise ValueError("cwd must be a directory")
    return "." if cwd == "." else Path(cwd).as_posix()


def _validate_native_env(env: dict[str, str]) -> None:
    if not isinstance(env, dict):
        raise ValueError("env must be a dict")
    for key, value in env.items():
        if not isinstance(key, str) or not key.isidentifier() or "\x00" in key:
            raise ValueError("invalid environment key")
        if key in _FORBIDDEN_ENV_KEYS:
            raise ValueError(f"environment key {key!r} is reserved")
        if not isinstance(value, str) or "\x00" in value:
            raise ValueError(f"invalid environment value for {key!r}")


def _safe_cgroup_path(control_group: str) -> Path | None:
    if not control_group.startswith("/") or "\x00" in control_group:
        return None
    relative = Path(control_group.lstrip("/"))
    if ".." in relative.parts:
        return None
    root = Path("/sys/fs/cgroup")
    return root / relative


class NativeLocalWorker:
    """host binary を user systemd scope と bwrap namespace 内で実行する。

    `job.workspace` は既存の非 root directory でなければならず、実行対象へ渡す環境変数は
    credential と制御変数を除く `job.env` のみ。systemd または bwrap が使えない場合は
    裸の subprocess にフォールバックせず、`worker_lost/unconfirmed` を返す。
    """

    def __init__(
        self,
        *,
        systemd_run_binary: str = "systemd-run",
        systemctl_binary: str = "systemctl",
        bwrap_binary: str = "bwrap",
    ) -> None:
        self.systemd_run_binary = systemd_run_binary
        self.systemctl_binary = systemctl_binary
        self.bwrap_binary = bwrap_binary
        self._release_fds: dict[str, int] = {}

    def _unit(self, attempt_id: str, generation: int) -> str:
        _validate_identifier(attempt_id, "attempt_id")
        if isinstance(generation, bool) or not isinstance(generation, int) or generation < 0:
            raise ValueError("generation must be a non-negative integer")
        return f"ahs-native-{attempt_id}-{generation}.scope"

    def _bwrap_argv(self, job: CommandJob, workspace: Path) -> list[str]:
        cwd = _validate_cwd(workspace, job.cwd)
        _validate_native_env(job.env)
        command = [
            self.bwrap_binary,
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--cap-drop",
            "ALL",
            # 空の root を先に作り、実行に必要な read-only tree だけを公開する。
            "--tmpfs",
            "/",
        ]
        for path in ("/usr", "/bin", "/lib", "/lib64"):
            if os.path.lexists(path):
                command.extend(("--ro-bind", path, path))
        command.extend(
            (
                "--size",
                str(_TMPFS_BYTES),
                "--tmpfs",
                "/tmp",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--bind",
                str(workspace),
                "/workspace",
                "--clearenv",
                "--setenv",
                "HOME",
                "/tmp",
                "--setenv",
                "PATH",
                _FIXED_PATH,
                "--setenv",
                "LANG",
                "C.UTF-8",
            )
        )
        for key in sorted(job.env):
            command.extend(("--setenv", key, job.env[key]))
        command.extend(("--chdir", "/workspace" if cwd == "." else f"/workspace/{cwd}", "--"))
        command.extend(job.argv)
        return command

    def _systemd_argv(
        self,
        job: CommandJob,
        workspace: Path,
        supervisor_fds: tuple[int, int],
    ) -> list[str]:
        workspace = _validate_workspace(workspace)
        cpu_quota = f"{job.cpus * 100:g}%"
        return [
            self.systemd_run_binary,
            "--user",
            "--scope",
            "--quiet",
            f"--unit=ahs-native-{job.attempt_id}-{job.generation}",
            f"--property=MemoryMax={job.memory_bytes}",
            "--property=MemorySwapMax=0",
            f"--property=TasksMax={job.pids_limit}",
            f"--property=CPUQuota={cpu_quota}",
            "--",
            _SUPERVISOR_PYTHON,
            "-I",
            "-c",
            _SCOPE_WRAPPER_SCRIPT,
            str(supervisor_fds[0]),
            str(supervisor_fds[1]),
            *self._bwrap_argv(job, workspace),
        ]

    async def execute(self, job: CommandJob, cancel) -> WorkerResult:
        """一つの deterministic scope を一度だけ実行し、終了の cgroup 証跡を確認する。"""
        if not isinstance(job, CommandJob):
            raise TypeError("job must be a CommandJob")
        if not hasattr(cancel, "is_set"):
            raise TypeError("cancel must provide is_set()")
        workspace = _validate_workspace(job.workspace)
        _validate_native_env(job.env)
        unit = self._unit(job.attempt_id, job.generation)
        if cancel.is_set():
            return WorkerResult("cancelled", None, b"", b"", "confirmed", "cancel requested before scope creation")
        if not self._available():
            return WorkerResult("worker_lost", None, b"", b"", "unconfirmed", "systemd and bwrap are unavailable")
        status_read, status_write = os.pipe()
        release_read, release_write = os.pipe()
        for fd in (status_write, release_read):
            os.set_inheritable(fd, True)
        try:
            process = await asyncio.create_subprocess_exec(
                *self._systemd_argv(job, workspace, (status_write, release_read)),
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
                pass_fds=(status_write, release_read),
                env=_controller_environment(),
            )
        except (OSError, RuntimeError) as exc:
            for fd in (status_read, status_write, release_read, release_write):
                os.close(fd)
            return WorkerResult("worker_lost", None, b"", b"", "unconfirmed", f"native scope could not start: {exc}")
        os.close(status_write)
        os.close(release_read)
        self._release_fds[unit] = release_write

        collector = _OutputCollector(job.output_limit_bytes)
        wait_task = asyncio.create_task(process.wait())
        output_task = asyncio.create_task(self._collect_output(process, collector))
        status_task = asyncio.create_task(self._read_supervisor_status(status_read))
        cancel_task = asyncio.create_task(self._wait_cancel(cancel))
        timeout_task = asyncio.create_task(asyncio.sleep(job.timeout_seconds))
        cgroup: str | None = None
        events_fd: int | None = None
        events_watch: asyncio.Task | None = None
        status: str | None = None
        reason = ""
        child_exit_code: int | None = None
        try:
            # collector と deadline は起動直後から動かし、cgroup の起動 race で pipe が詰まる
            # ことや hard timeout の開始が遅れることを防ぐ。
            cgroup = await self._capture_cgroup_until_active(unit)
            events_fd = self._open_cgroup_events(cgroup)
            pending = {wait_task, output_task, status_task, cancel_task, timeout_task}
            while status is None:
                done, _ = await asyncio.wait(pending, return_when=asyncio.FIRST_COMPLETED)
                if output_task in done:
                    pending.discard(output_task)
                    try:
                        output_task.result()
                    except _OutputLimitExceeded:
                        status, reason = "failed", "native command output exceeded output_limit_bytes"
                    except Exception as exc:
                        status, reason = "worker_lost", f"native output collection failed: {exc}"
                if status is None and cancel_task in done:
                    pending.discard(cancel_task)
                    if cancel.is_set():
                        status, reason = "cancelled", "cancel requested"
                if status is None and timeout_task in done:
                    pending.discard(timeout_task)
                    status, reason = "timeout", f"execution exceeded {job.timeout_seconds:g} seconds"
                if status is None and status_task in done:
                    pending.discard(status_task)
                    try:
                        child_exit = status_task.result()
                    except Exception as exc:
                        status, reason = "worker_lost", f"native supervisor status was unknown: {exc}"
                    else:
                        child_exit_code = child_exit
                        events_watch = await self._create_cgroup_watch(events_fd)
                        try:
                            os.write(release_write, b"1")
                        except OSError as exc:
                            status, reason = "worker_lost", f"native supervisor release failed: {exc}"
                        finally:
                            os.close(release_write)
                            release_write = -1
                            self._release_fds.pop(unit, None)
                        if status is None:
                            try:
                                await asyncio.wait_for(asyncio.shield(wait_task), _MAX_REAP_SECONDS)
                                await asyncio.wait_for(asyncio.shield(output_task), _MAX_REAP_SECONDS)
                            except (asyncio.TimeoutError, OSError, RuntimeError) as exc:
                                status, reason = "worker_lost", f"native scope reap was unknown: {exc}"
                            else:
                                status = "succeeded" if child_exit == 0 else "failed"
                                reason = "command_completed"
                        pending.discard(wait_task)
                        pending.discard(output_task)
                if status is None and wait_task in done:
                    pending.discard(wait_task)
                    try:
                        await wait_task
                    except Exception as exc:
                        status, reason = "worker_lost", f"native scope wait failed: {exc}"
                    if status is None and output_task in pending:
                        try:
                            await output_task
                        except _OutputLimitExceeded:
                            status, reason = "failed", "native command output exceeded output_limit_bytes"
                        except Exception as exc:
                            status, reason = "worker_lost", f"native output collection failed: {exc}"
                        pending.discard(output_task)
                    if status is None:
                        status, reason = "worker_lost", "native supervisor status was unavailable"
            needs_stop = status in {"cancelled", "timeout", "worker_lost"} or "output exceeded" in reason
            confirmation = "unconfirmed"
            if needs_stop:
                confirmation = await self._stop_unit(unit, job.grace_seconds, cgroup)
                if confirmation == "confirmed":
                    try:
                        await asyncio.wait_for(asyncio.shield(wait_task), _MAX_REAP_SECONDS)
                    except (asyncio.TimeoutError, OSError, RuntimeError):
                        confirmation = "unconfirmed"
            else:
                confirmation = await self._finish_cgroup_watch(events_watch, events_fd, cgroup)
                if confirmation != "confirmed" and events_fd is not None and wait_task.done():
                    # 既知の cgroup inode が先に ENODEV になった場合だけ、child 終了と
                    # controller 完了に systemd の明示的な終了状態を合わせて照合する。
                    confirmation = await self._confirm_scope_inactive(unit)
            if confirmation != "confirmed" and status == "succeeded":
                status, reason = "worker_lost", "native scope termination was not confirmed"
            return WorkerResult(
                status=status or "worker_lost",
                exit_code=child_exit_code,
                stdout=bytes(collector.stdout),
                stderr=bytes(collector.stderr),
                stop_confirmation=confirmation,
                reason=reason,
            )
        except asyncio.CancelledError:
            for task in (wait_task, output_task, status_task, cancel_task, timeout_task, events_watch):
                if task is None:
                    continue
                if not task.done():
                    task.cancel()
            await asyncio.gather(
                *(task for task in (wait_task, output_task, status_task, cancel_task, timeout_task, events_watch) if task is not None),
                return_exceptions=True,
            )
            await asyncio.shield(self._stop_unit(unit, job.grace_seconds, cgroup))
            raise
        finally:
            for task in (wait_task, output_task, status_task, cancel_task, timeout_task, events_watch):
                if task is None:
                    continue
                if not task.done():
                    task.cancel()
            await asyncio.gather(
                *(task for task in (wait_task, output_task, status_task, cancel_task, timeout_task, events_watch) if task is not None),
                return_exceptions=True,
            )
            for fd in (status_read, events_fd):
                if fd is not None and fd >= 0:
                    os.close(fd)
            if release_write >= 0:
                os.close(release_write)
            self._release_fds.pop(unit, None)

    async def stop(self, attempt_id: str, generation: int, grace_seconds: float) -> StopConfirmation:
        """deterministic scope を停止し、cgroup.events の populated=0 を確認する。"""
        if isinstance(grace_seconds, bool) or not isinstance(grace_seconds, (int, float)) or not math.isfinite(grace_seconds) or grace_seconds < 0:
            raise ValueError("grace_seconds must be a non-negative finite number")
        unit = self._unit(attempt_id, generation)
        cgroup = await self._capture_cgroup(unit)
        return await self._stop_unit(unit, float(grace_seconds), cgroup)

    async def probe(self) -> bool:
        """provider API を呼ばず、実際の systemd+bwrap scope を bounded に試す。"""
        if not all(shutil.which(binary) for binary in (self.systemd_run_binary, self.systemctl_binary, self.bwrap_binary)):
            return False
        command = [
            self.bwrap_binary,
            "--unshare-all", "--die-with-parent", "--new-session", "--cap-drop", "ALL",
            "--tmpfs", "/",
        ]
        for path in ("/usr", "/bin", "/lib", "/lib64"):
            if os.path.lexists(path):
                command.extend(("--ro-bind", path, path))
        command.extend(
            (
                "--size", str(_TMPFS_BYTES), "--tmpfs", "/tmp", "--proc", "/proc", "--dev", "/dev",
                "--clearenv", "--setenv", "HOME", "/tmp", "--setenv", "PATH", _FIXED_PATH,
                "--setenv", "LANG", "C.UTF-8", "--chdir", "/tmp", "--", "/usr/bin/true",
            )
        )
        arguments = [
            self.systemd_run_binary, "--user", "--scope", "--quiet", "--unit=ahs-native-probe",
            "--property=MemoryMax=64M", "--property=MemorySwapMax=0", "--property=TasksMax=16",
            "--property=CPUQuota=100%", "--", *command,
        ]
        try:
            process = await asyncio.create_subprocess_exec(
                *arguments, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
                env=_controller_environment(),
            )
            stdout, stderr = await asyncio.wait_for(process.communicate(), _CONTROL_TIMEOUT)
            return process.returncode == 0 and len(stdout) + len(stderr) <= _CONTROL_OUTPUT_LIMIT
        except asyncio.TimeoutError:
            await self._reap_controller(process)
            return False
        except (OSError, RuntimeError):
            return False

    def _available(self) -> bool:
        return all(shutil.which(binary) for binary in (self.systemd_run_binary, self.systemctl_binary, self.bwrap_binary))

    async def _capture_cgroup(self, unit: str) -> str | None:
        result = await self._control("show", unit, "-p", "ActiveState", "-p", "ControlGroup")
        if result is None or result[0] != 0:
            return None
        values = dict(line.split("=", 1) for line in result[1].decode(errors="replace").splitlines() if "=" in line)
        group = values.get("ControlGroup")
        return group if _safe_cgroup_path(group or "") is not None else None

    async def _capture_cgroup_until_active(self, unit: str) -> str | None:
        """scope の起動直後の race を吸収するが、終了後の不存在は成功扱いにしない。"""
        deadline = asyncio.get_running_loop().time() + 0.5
        while True:
            group = await self._capture_cgroup(unit)
            if group is not None:
                return group
            remaining = deadline - asyncio.get_running_loop().time()
            if remaining <= 0:
                return None
            await asyncio.sleep(min(0.01, remaining))

    async def _confirm_cgroup_empty(self, cgroup: str | None) -> StopConfirmation:
        if cgroup is None:
            return "unconfirmed"
        path = _safe_cgroup_path(cgroup)
        if path is None:
            return "unconfirmed"
        try:
            values = path.joinpath("cgroup.events").read_text(encoding="ascii").splitlines()
        except (OSError, UnicodeError):
            return "unconfirmed"
        return "confirmed" if "populated 0" in values else "unconfirmed"

    def _open_cgroup_events(self, cgroup: str | None) -> int | None:
        """unit 消失前に events inode を開き、削除後も最終状態を読めるようにする。"""
        if cgroup is None:
            return None
        path = _safe_cgroup_path(cgroup)
        if path is None:
            return None
        try:
            return os.open(path / "cgroup.events", os.O_RDONLY | os.O_CLOEXEC)
        except OSError:
            return None

    async def _confirm_cgroup_events_fd(self, events_fd: int | None, cgroup: str | None) -> StopConfirmation:
        if events_fd is None:
            return await self._confirm_cgroup_empty(cgroup)
        try:
            data = os.pread(events_fd, 4096, 0)
        except OSError:
            return "unconfirmed"
        values = data.decode("ascii", errors="strict").splitlines()
        return "confirmed" if "populated 0" in values else "unconfirmed"

    async def _confirm_scope_inactive(
        self, unit: str, wait_seconds: float = _MAX_REAP_SECONDS
    ) -> StopConfirmation:
        """systemd の terminal state を cgroup 証跡の補助証拠として確認する。"""
        deadline = asyncio.get_running_loop().time() + max(0.0, wait_seconds)
        while True:
            result = await self._control("show", unit, "-p", "ActiveState", "-p", "ControlGroup")
            if result is not None and result[0] == 0:
                values = dict(
                    line.split("=", 1)
                    for line in result[1].decode(errors="replace").splitlines()
                    if "=" in line
                )
                if values.get("ActiveState") == "inactive" and values.get("ControlGroup") == "":
                    return "confirmed"
            remaining = deadline - asyncio.get_running_loop().time()
            if remaining <= 0:
                return "unconfirmed"
            await asyncio.sleep(min(0.02, remaining))

    async def _watch_cgroup_events(self, events_fd: int, wait_seconds: float = _MAX_REAP_SECONDS) -> bool:
        """cgroup 削除前の populated=0 通知を poll で観測する。"""
        owned_fd = os.dup(events_fd)
        loop = asyncio.get_running_loop()
        future = loop.run_in_executor(
            None, self._watch_cgroup_events_blocking, owned_fd, loop, None, wait_seconds
        )
        # close は blocking worker 自身が担当する。cancel で asyncio task が終わっても
        # thread が fd を使い続けるため、親側の fd close/reuse と競合しない。
        return await asyncio.shield(future)

    async def _create_cgroup_watch(
        self, events_fd: int | None, wait_seconds: float = _MAX_REAP_SECONDS
    ) -> asyncio.Task | None:
        if events_fd is None:
            return None
        started = asyncio.Event()
        task = asyncio.create_task(self._watch_cgroup_events_ready(events_fd, started, wait_seconds))
        try:
            await asyncio.wait_for(started.wait(), 1.0)
        except (asyncio.TimeoutError, RuntimeError):
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)
            return None
        return task

    async def _watch_cgroup_events_ready(
        self, events_fd: int, started: asyncio.Event, wait_seconds: float
    ) -> bool:
        owned_fd = os.dup(events_fd)
        loop = asyncio.get_running_loop()
        future = loop.run_in_executor(
            None, self._watch_cgroup_events_blocking, owned_fd, loop, started, wait_seconds
        )
        return await asyncio.shield(future)

    @staticmethod
    def _watch_cgroup_events_blocking(
        events_fd: int,
        loop: asyncio.AbstractEventLoop,
        started: asyncio.Event | None,
        wait_seconds: float = _MAX_REAP_SECONDS,
    ) -> bool:
        try:
            poller = select.poll()
            poller.register(events_fd, select.POLLPRI | select.POLLERR | select.POLLHUP)
            if started is not None:
                loop.call_soon_threadsafe(started.set)
            deadline = time.monotonic() + wait_seconds
            observed_live = False

            def removed(notifications: list[tuple[int, int]]) -> bool:
                return any(
                    fd == events_fd and mask & select.POLLHUP and not mask & select.POLLNVAL
                    for fd, mask in notifications
                )

            while True:
                try:
                    data = os.pread(events_fd, 4096, 0)
                except OSError as exc:
                    try:
                        notifications = poller.poll(0)
                    except (OSError, ValueError):
                        return False
                    if removed(notifications):
                        return True
                    # Linux kernfs は削除した inode を ENODEV と PRI|ERR で通知する。
                    # 生存中に読んだ同じ保持 FD だけを使い、一般の読取エラーや
                    # unit/path の不在から停止を補完しない。
                    return observed_live and exc.errno == errno.ENODEV and any(
                        fd == events_fd and not mask & select.POLLNVAL
                        and mask & (select.POLLPRI | select.POLLERR) == (select.POLLPRI | select.POLLERR)
                        for fd, mask in notifications
                    )
                try:
                    values = data.decode("ascii", errors="strict").splitlines()
                    empty = "populated 0" in values
                    observed_live = observed_live or "populated 1" in values
                except UnicodeError:
                    return False
                if empty:
                    return True
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    return False
                notifications = poller.poll(max(1, int(min(remaining, 0.05) * 1000)))
                if removed(notifications):
                    # cgroup v2 は live process が残る cgroup を削除できないため、
                    # 既知 inode の HUP は path 消失そのものではなく削除完了の kernel
                    # 通知として扱える。単なる systemctl の unit 不在とは異なる。
                    return True
        finally:
            os.close(events_fd)

    async def _finish_cgroup_watch(
        self,
        events_watch: asyncio.Task | None,
        events_fd: int | None,
        cgroup: str | None,
        *,
        wait_seconds: float = _MAX_REAP_SECONDS,
    ) -> StopConfirmation:
        if events_watch is not None:
            try:
                if events_watch.done():
                    if events_watch.result():
                        return "confirmed"
                elif wait_seconds > 0 and await asyncio.wait_for(
                    asyncio.shield(events_watch), wait_seconds
                ):
                    return "confirmed"
            except (asyncio.TimeoutError, OSError, RuntimeError, asyncio.CancelledError):
                pass
        return await self._confirm_cgroup_events_fd(events_fd, cgroup)

    async def _stop_unit(self, unit: str, grace_seconds: float, cgroup: str | None) -> StopConfirmation:
        if cgroup is None:
            return "unconfirmed"
        events_fd = self._open_cgroup_events(cgroup)
        if events_fd is None:
            # 終了観測用 inode がない場合も停止を要求するが、不在を停止証明にしない。
            await self._control("kill", "--kill-whom=all", "--signal=KILL", unit)
            return "unconfirmed"
        watch_seconds = max(
            _MAX_REAP_SECONDS,
            grace_seconds + _SUPERVISOR_RELEASE_WAIT_SECONDS + 1.0,
        )
        events_watch = await self._create_cgroup_watch(events_fd, watch_seconds)
        try:
            return await self._stop_unit_with_events(unit, grace_seconds, cgroup, events_fd, events_watch)
        finally:
            if events_watch is not None and not events_watch.done():
                events_watch.cancel()
            if events_watch is not None:
                await asyncio.gather(events_watch, return_exceptions=True)
            if events_fd is not None:
                os.close(events_fd)

    async def _stop_unit_with_events(
        self,
        unit: str,
        grace_seconds: float,
        cgroup: str,
        events_fd: int | None,
        events_watch: asyncio.Task | None,
    ) -> StopConfirmation:
        term = await self._control("kill", "--kill-whom=all", "--signal=TERM", unit)
        if term is None or term[0] != 0:
            # Another owned stop path may finish and unload the scope before
            # TERM reaches systemd. Keep the already-retained evidence usable,
            # just as after a failed KILL; control failure/absence is not proof.
            confirmation = await self._finish_cgroup_watch(events_watch, events_fd, cgroup)
            if confirmation == "confirmed":
                return confirmation
            return await self._confirm_scope_inactive(unit)
        await asyncio.sleep(grace_seconds)
        if await self._finish_cgroup_watch(events_watch, events_fd, cgroup, wait_seconds=0) == "confirmed":
            return "confirmed"
        if self._release_scope(unit):
            if await self._finish_cgroup_watch(
                events_watch,
                events_fd,
                cgroup,
                wait_seconds=_SUPERVISOR_RELEASE_WAIT_SECONDS,
            ) == "confirmed":
                return "confirmed"
            if await self._confirm_scope_inactive(unit, _SUPERVISOR_RELEASE_WAIT_SECONDS) == "confirmed":
                return "confirmed"
        kill = await self._control("kill", "--kill-whom=all", "--signal=KILL", unit)
        if kill is None or kill[0] != 0:
            # TERM による終了と unit の unload が先行しても、既に開いた events
            # inode の populated=0 通知を最後まで観測できる場合だけ確認する。
            confirmation = await self._finish_cgroup_watch(events_watch, events_fd, cgroup)
        else:
            confirmation = await self._finish_cgroup_watch(events_watch, events_fd, cgroup)
        if confirmation == "confirmed":
            return confirmation
        return await self._confirm_scope_inactive(unit)

    def _release_scope(self, unit: str) -> bool:
        fd = self._release_fds.pop(unit, None)
        if fd is None:
            return False
        try:
            os.write(fd, b"1")
            return True
        except OSError:
            return False

    async def _control(self, *arguments: str) -> tuple[int, bytes, bytes] | None:
        process = None
        try:
            process = await asyncio.create_subprocess_exec(
                self.systemctl_binary, "--user", *arguments,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
                env=_controller_environment(),
            )
            stdout, stderr = await asyncio.wait_for(process.communicate(), _CONTROL_TIMEOUT)
            if len(stdout) + len(stderr) > _CONTROL_OUTPUT_LIMIT:
                return None
            return process.returncode, stdout, stderr
        except asyncio.TimeoutError:
            if process is not None:
                await self._reap_controller(process)
            return None
        except (OSError, RuntimeError):
            return None

    async def _reap_controller(self, process) -> None:
        """制御 CLI の timeout 後だけを回収し、実行 scope へ裸 kill を行わない。"""
        terminate = getattr(process, "terminate", None)
        if callable(terminate):
            terminate()
        try:
            await asyncio.wait_for(process.wait(), 1.0)
            return
        except (asyncio.TimeoutError, OSError, RuntimeError):
            pass
        kill = getattr(process, "kill", None)
        if callable(kill):
            kill()
        try:
            await asyncio.wait_for(process.wait(), 1.0)
        except (asyncio.TimeoutError, OSError, RuntimeError):
            pass

    async def _wait_cancel(self, cancel) -> bool:
        wait = getattr(cancel, "wait", None)
        if wait is None:
            return False
        if inspect.iscoroutinefunction(wait):
            await wait()
        else:
            await asyncio.to_thread(lambda: cancel.wait())
        return True

    async def _read_supervisor_status(self, status_fd: int) -> int:
        owned_fd = os.dup(status_fd)
        loop = asyncio.get_running_loop()
        os.set_blocking(owned_fd, False)
        ready = loop.create_future()

        def readable() -> None:
            if not ready.done():
                ready.set_result(None)

        loop.add_reader(owned_fd, readable)
        try:
            await ready
            data = os.read(owned_fd, 128)
        finally:
            loop.remove_reader(owned_fd)
            os.close(owned_fd)
        line = data.splitlines()[0] if data.splitlines() else b""
        try:
            return int(line.decode("ascii"), 10)
        except (UnicodeDecodeError, ValueError) as exc:
            raise RuntimeError("invalid supervisor status") from exc

    async def _collect_output(self, process, collector: _OutputCollector) -> None:
        async def read_stream(name: str, stream) -> None:
            if stream is None:
                return
            while True:
                chunk = await stream.read(min(_READ_CHUNK_SIZE, collector.limit - collector.total + 1))
                if not chunk:
                    return
                collector.append(name, chunk)

        readers = [
            asyncio.create_task(read_stream("stdout", process.stdout)),
            asyncio.create_task(read_stream("stderr", process.stderr)),
        ]
        try:
            await asyncio.gather(*readers)
        finally:
            for reader in readers:
                if not reader.done():
                    reader.cancel()
            await asyncio.gather(*readers, return_exceptions=True)
