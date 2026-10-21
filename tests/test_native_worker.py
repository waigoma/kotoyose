"""NativeLocalWorker の argv 境界、停止確認、実 namespace を検証する。"""

from __future__ import annotations

import asyncio
import os
from pathlib import Path
from unittest.mock import AsyncMock, patch

import pytest

from harness.local_worker import CommandJob
from harness.native_worker import NativeLocalWorker, _controller_environment, _validate_native_env


def _job(workspace: Path, **overrides: object) -> CommandJob:
    values: dict[str, object] = {
        "attempt_id": "native-attempt",
        "generation": 2,
        "workspace": workspace,
        "argv": ("sh", "-c", "printf ok"),
        "timeout_seconds": 2.0,
        "grace_seconds": 0.05,
        "output_limit_bytes": 1024,
        "memory_bytes": 64 * 1024 * 1024,
        "pids_limit": 16,
        "cpus": 1.0,
    }
    values.update(overrides)
    return CommandJob(**values)


def test_systemd_and_bwrap_argv_are_fixed_to_allowlisted_boundary(tmp_path: Path):
    worker = NativeLocalWorker()
    job = _job(tmp_path, cwd="subdir", env={"AHS_TEST": "value"})
    (tmp_path / "subdir").mkdir()

    command = worker._systemd_argv(job, tmp_path, (13, 14))

    assert command[:4] == ["systemd-run", "--user", "--scope", "--quiet"]
    assert "--unit=ahs-native-native-attempt-2" in command
    assert "--property=MemoryMax=67108864" in command
    assert "--property=MemorySwapMax=0" in command
    assert "--property=TasksMax=16" in command
    assert "--property=CPUQuota=100%" in command
    assert "--unshare-all" in command
    assert "--cap-drop" in command and command[command.index("--cap-drop") + 1] == "ALL"
    assert "--tmpfs" in command and "/tmp" in command
    assert "--proc" in command and "/proc" in command
    assert "--dev" in command and "/dev" in command
    assert "--bind" in command
    assert str(tmp_path.resolve()) in command
    assert "--clearenv" in command
    assert command[command.index("--setenv") + 1 : command.index("--setenv") + 3] == ["HOME", "/tmp"]
    assert "AHS_TEST" in command and "value" in command
    bwrap_index = command.index("bwrap")
    assert command[bwrap_index - 6] == "/usr/bin/python3"
    assert command[bwrap_index - 5 : bwrap_index - 3] == ["-I", "-c"]
    assert command[bwrap_index - 2 : bwrap_index] == ["13", "14"]
    assert "/home" not in command
    assert "/etc/claude-code" not in command
    assert command[-3:] == ["sh", "-c", "printf ok"]


@pytest.mark.parametrize(
    "env",
    [
        {"HOME": "/host"},
        {"PATH": "/host"},
        {"DOCKER_HOST": "unix:///host/docker.sock"},
        {"DOCKER_CONTEXT": "default"},
        {"ANTHROPIC_API_KEY": "secret"},
    ],
)
def test_native_env_rejects_host_control_and_credential_keys(tmp_path: Path, env: dict[str, str]):
    with pytest.raises(ValueError, match="environment key"):
        _validate_native_env(env)


def test_workspace_and_cwd_symlink_escape_are_rejected(tmp_path: Path):
    worker = NativeLocalWorker()
    outside = tmp_path / "outside"
    outside.mkdir()
    linked_workspace = tmp_path / "workspace-link"
    linked_workspace.symlink_to(outside, target_is_directory=True)
    with pytest.raises(ValueError, match="non-root canonical"):
        worker._systemd_argv(_job(linked_workspace), linked_workspace, (3, 4))

    workspace = tmp_path / "workspace"
    workspace.mkdir()
    (workspace / "escape").symlink_to(outside, target_is_directory=True)
    with pytest.raises(ValueError, match="symlink"):
        worker._systemd_argv(_job(workspace, cwd="escape"), workspace, (3, 4))


def test_execute_does_not_retry_and_success_requires_cgroup_confirmation(tmp_path: Path):
    worker = NativeLocalWorker()
    job = _job(tmp_path)

    class Process:
        returncode = 0

        class Stream:
            async def read(self, _size: int) -> bytes:
                return b""

        stdout = Stream()
        stderr = Stream()

        async def wait(self) -> int:
            return 0

    with (
        patch("harness.native_worker.shutil.which", return_value="/usr/bin/tool"),
        patch("harness.native_worker.asyncio.create_subprocess_exec", new=AsyncMock(return_value=Process())) as spawn,
        patch.object(worker, "_capture_cgroup", new=AsyncMock(return_value="/user.slice/test.scope")),
        patch.object(worker, "_confirm_cgroup_empty", new=AsyncMock(return_value="unconfirmed")),
        patch.object(worker, "_stop_unit", new=AsyncMock(return_value="unconfirmed")),
    ):
        result = asyncio.run(worker.execute(job, asyncio.Event()))

    assert result.status == "worker_lost"
    assert result.stop_confirmation == "unconfirmed"
    assert result.exit_code is None
    assert spawn.await_count == 1
    argv = spawn.await_args.args
    assert "--user" in argv
    assert "ANTHROPIC_API_KEY" not in argv
    assert "ANTHROPIC_API_KEY" not in spawn.await_args.kwargs["env"]


def test_cancel_stops_the_whole_scope_and_reports_confirmation(tmp_path: Path):
    worker = NativeLocalWorker()
    job = _job(tmp_path, timeout_seconds=20)
    cancel = asyncio.Event()
    wait_gate = asyncio.Event()

    class Process:
        returncode: int | None = None

        class Stream:
            async def read(self, _size: int) -> bytes:
                return b""

        stdout = Stream()
        stderr = Stream()

        async def wait(self) -> int:
            await wait_gate.wait()
            self.returncode = -15
            return -15

    process = Process()
    status_gate = asyncio.Event()

    async def stop(*_args: object) -> str:
        wait_gate.set()
        return "confirmed"

    async def wait_status(_fd: int) -> int:
        await status_gate.wait()
        return 0

    async def run() -> object:
        with (
            patch("harness.native_worker.shutil.which", return_value="/usr/bin/tool"),
            patch("harness.native_worker.asyncio.create_subprocess_exec", new=AsyncMock(return_value=process)),
            patch.object(worker, "_capture_cgroup", new=AsyncMock(return_value="/user.slice/test.scope")),
            patch.object(worker, "_stop_unit", new=stop),
            patch.object(worker, "_read_supervisor_status", new=wait_status),
        ):
            task = asyncio.create_task(worker.execute(job, cancel))
            await asyncio.sleep(0.02)
            cancel.set()
            return await task

    result = asyncio.run(run())
    assert result.status == "cancelled"
    assert result.stop_confirmation == "confirmed"
    assert process.returncode == -15


def test_stop_never_treats_missing_scope_as_proof(tmp_path: Path):
    worker = NativeLocalWorker()
    with patch.object(worker, "_capture_cgroup", new=AsyncMock(return_value=None)):
        result = asyncio.run(worker.stop("native-attempt", 2, 0.01))
    assert result == "unconfirmed"


def test_stop_without_cgroup_inode_requests_kill_but_keeps_unknown():
    worker = NativeLocalWorker()
    with (
        patch.object(worker, "_open_cgroup_events", return_value=None),
        patch.object(worker, "_control", new=AsyncMock(return_value=(0, b"", b""))) as control,
        patch.object(worker, "_confirm_scope_inactive", new=AsyncMock(return_value="confirmed"), create=True) as inactive,
    ):
        result = asyncio.run(worker._stop_unit("ahs-native-test.scope", 0.01, "/known"))
    assert result == "unconfirmed"
    control.assert_awaited_once_with("kill", "--kill-whom=all", "--signal=KILL", "ahs-native-test.scope")
    inactive.assert_not_awaited()


def test_missing_retained_fd_never_reopens_a_positive_cgroup_path():
    worker = NativeLocalWorker()
    with patch.object(worker, "_confirm_cgroup_empty", new=AsyncMock(return_value="confirmed")) as reopened:
        result = asyncio.run(worker._confirm_cgroup_events_fd(None, "/reused.scope"))
    assert result == "unconfirmed"
    reopened.assert_not_awaited()


def test_cancel_during_stop_watch_setup_closes_original_fd_and_watch():
    worker = NativeLocalWorker()
    read_fd, write_fd = os.pipe()

    async def check():
        entered, cleaned = asyncio.Event(), asyncio.Event()
        watches = []

        async def blocked_watch(*_args):
            watches.append(asyncio.current_task())
            entered.set()
            try:
                await asyncio.Event().wait()
            finally:
                cleaned.set()

        with (
            patch.object(worker, "_open_cgroup_events", return_value=read_fd),
            patch.object(worker, "_watch_cgroup_events_ready", new=blocked_watch),
        ):
            stop = asyncio.create_task(worker._stop_unit("owned.scope", .01, "/owned.scope"))
            await asyncio.wait_for(entered.wait(), 1)
            stop.cancel()
            with pytest.raises(asyncio.CancelledError):
                await stop
        assert cleaned.is_set()
        assert len(watches) == 1 and watches[0].done()
        with pytest.raises(OSError):
            os.fstat(read_fd)

    try:
        asyncio.run(check())
    finally:
        os.close(write_fd)
        try:
            os.close(read_fd)
        except OSError:
            pass


def test_status_reader_cancellation_does_not_leave_a_blocking_thread():
    worker = NativeLocalWorker()
    read_fd, write_fd = os.pipe()

    async def check() -> None:
        task = asyncio.create_task(worker._read_supervisor_status(read_fd))
        await asyncio.sleep(0)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task

    try:
        asyncio.run(check())
    finally:
        os.close(read_fd)
        os.close(write_fd)


def test_controller_environment_does_not_inherit_provider_or_loader_secrets(monkeypatch):
    monkeypatch.setenv("ANTHROPIC_API_KEY", "not-a-real-credential")
    monkeypatch.setenv("LD_PRELOAD", "/untrusted/library.so")
    monkeypatch.setenv("XDG_RUNTIME_DIR", "/run/user/1000")
    environment = _controller_environment()
    assert set(environment) <= {"PATH", "LANG", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"}
    assert environment["XDG_RUNTIME_DIR"] == "/run/user/1000"


@pytest.mark.skipif(
    os.environ.get("HARNESS_NATIVE_WORKER_TESTS") != "1"
    or not Path("/usr/bin/systemd-run").exists() or not Path("/usr/bin/bwrap").exists(),
    reason="systemd-run and bwrap are required",
)
def test_real_native_write_and_host_settings_are_hidden(tmp_path: Path):
    worker = NativeLocalWorker()
    job = _job(
        tmp_path,
        attempt_id=f"native-write-{tmp_path.name}",
        argv=(
            "sh",
            "-c",
            "for pid in /proc/[0-9]*; do test ! -e \"$pid/cmdline\" || ! tr -d '\\000' < \"$pid/cmdline\" | grep -q '/usr/bin/python3'; done; printf ok > marker; test ! -e /home/user && test ! -e /etc/claude-code && test -z \"${ANTHROPIC_API_KEY+x}\"",
        ),
    )
    result = asyncio.run(worker.execute(job, asyncio.Event()))
    assert (tmp_path / "marker").read_text() == "ok"
    assert result.stop_confirmation == "confirmed", result.reason
    assert result.status == "succeeded", result.reason


@pytest.mark.skipif(
    os.environ.get("HARNESS_NATIVE_WORKER_TESTS") != "1"
    or not Path("/usr/bin/systemd-run").exists() or not Path("/usr/bin/bwrap").exists(),
    reason="systemd-run and bwrap are required",
)
def test_real_native_network_namespace_has_no_external_connectivity(tmp_path: Path):
    worker = NativeLocalWorker()
    job = _job(
        tmp_path,
        attempt_id=f"native-network-{tmp_path.name}",
        argv=(
            "sh",
            "-c",
            "if getent hosts example.com >/dev/null 2>&1; then printf connected > result; else printf isolated > result; fi",
        ),
    )
    result = asyncio.run(worker.execute(job, asyncio.Event()))
    assert (tmp_path / "result").read_text() == "isolated"
    assert result.status != "succeeded" or result.stop_confirmation == "confirmed"


@pytest.mark.skipif(
    os.environ.get("HARNESS_NATIVE_WORKER_TESTS") != "1"
    or not Path("/usr/bin/systemd-run").exists() or not Path("/usr/bin/bwrap").exists(),
    reason="systemd-run and bwrap are required",
)
def test_real_native_cancel_does_not_leave_a_success(tmp_path: Path):
    worker = NativeLocalWorker()
    job = _job(
        tmp_path,
        attempt_id=f"native-cancel-{tmp_path.name}",
        timeout_seconds=30.0,
        argv=("sh", "-c", "printf started > started; sleep 30"),
    )
    cancel = asyncio.Event()

    async def run() -> object:
        task = asyncio.create_task(worker.execute(job, cancel))
        for _ in range(50):
            if (tmp_path / "started").exists():
                await asyncio.sleep(0.1)
                break
            await asyncio.sleep(0.02)
        cancel.set()
        return await task

    result = asyncio.run(run())
    assert (tmp_path / "started").exists()
    assert result.status == "cancelled"
    assert result.stop_confirmation == "confirmed"
    assert result.status != "succeeded"


@pytest.mark.skipif(
    os.environ.get("HARNESS_NATIVE_WORKER_TESTS") != "1"
    or not Path("/usr/bin/systemd-run").exists() or not Path("/usr/bin/bwrap").exists(),
    reason="systemd-run and bwrap are required",
)
def test_real_native_timeout_kills_descendants_and_confirms_cgroup_empty(tmp_path: Path):
    worker = NativeLocalWorker()
    job = _job(
        tmp_path,
        attempt_id=f"native-timeout-{tmp_path.name}",
        timeout_seconds=0.05,
        grace_seconds=0.05,
        argv=("sh", "-c", "sleep 30 & wait"),
    )
    result = asyncio.run(worker.execute(job, asyncio.Event()))
    assert result.status == "timeout"
    assert result.stop_confirmation == "confirmed"


@pytest.mark.skipif(
    os.environ.get("HARNESS_NATIVE_WORKER_TESTS") != "1"
    or not Path("/usr/bin/systemd-run").exists() or not Path("/usr/bin/bwrap").exists(),
    reason="systemd-run and bwrap are required",
)
def test_real_native_supervisor_preserves_nonzero_child_exit_code(tmp_path: Path):
    worker = NativeLocalWorker()
    job = _job(
        tmp_path,
        attempt_id=f"native-exit7-{tmp_path.name}",
        argv=("sh", "-c", "exit 7"),
    )
    result = asyncio.run(worker.execute(job, asyncio.Event()))
    assert result.status == "failed"
    assert result.exit_code == 7
    assert result.stop_confirmation == "confirmed"


@pytest.mark.skipif(
    os.environ.get("HARNESS_NATIVE_WORKER_TESTS") != "1"
    or not Path("/usr/bin/systemd-run").exists() or not Path("/usr/bin/bwrap").exists(),
    reason="systemd-run and bwrap are required",
)
def test_real_native_long_command_keeps_watch_until_child_status(tmp_path: Path):
    worker = NativeLocalWorker()
    job = _job(
        tmp_path,
        attempt_id=f"native-long-{tmp_path.name}",
        timeout_seconds=10.0,
        argv=("sh", "-c", "sleep 6.1; printf done > result"),
    )
    result = asyncio.run(worker.execute(job, asyncio.Event()))
    assert result.status == "succeeded", result.reason
    assert result.exit_code == 0
    assert result.stop_confirmation == "confirmed"
    assert (tmp_path / "result").read_text() == "done"


@pytest.mark.skipif(
    os.environ.get("HARNESS_NATIVE_WORKER_TESTS") != "1"
    or not Path("/usr/bin/systemd-run").exists() or not Path("/usr/bin/bwrap").exists(),
    reason="systemd-run and bwrap are required",
)
def test_real_native_term_ignore_is_killed_after_grace_over_five_seconds(tmp_path: Path):
    worker = NativeLocalWorker()
    job = _job(
        tmp_path,
        attempt_id=f"native-grace-{tmp_path.name}",
        timeout_seconds=0.05,
        grace_seconds=5.1,
        argv=("sh", "-c", "trap '' TERM; sleep 30"),
    )
    result = asyncio.run(worker.execute(job, asyncio.Event()))
    assert result.status == "timeout"
    assert result.stop_confirmation == "confirmed"


@pytest.mark.skipif(os.environ.get("HARNESS_NATIVE_WORKER_TESTS") != "1", reason="native probe requires opt-in")
def test_probe_is_bounded_and_provider_free():
    result = asyncio.run(NativeLocalWorker().probe())
    assert isinstance(result, bool)
