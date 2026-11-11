"""One bounded systemd scope for the provider and all of its builtin children.

Reuses the native command worker's cgroup observation/stop primitives. It does
not execute individual tools, use Docker, or treat an absent unit as stop proof.
"""

import asyncio
import os
from dataclasses import asdict

from .execution_jobs import CommandJob
from .native_worker import NativeLocalWorker, _controller_environment


class CodexProviderScope:
    def __init__(self, job):
        # Reuse existing numeric/identifier validation without executing a command.
        self.job = CommandJob(
            attempt_id=f"{job.attempt_id}-provider", generation=job.generation,
            workspace=job.workspace, argv=("provider",), timeout_seconds=job.timeout_seconds,
            grace_seconds=job.grace_seconds, output_limit_bytes=job.output_limit_bytes,
            memory_bytes=job.memory_bytes, pids_limit=job.pids_limit, cpus=job.cpus,
        )
        self.worker = NativeLocalWorker()
        self.unit = self.worker._unit(self.job.attempt_id, self.job.generation)
        self.cgroup = None
        self.events_fd = None
        self.events_watch = None
        self.namespace_init = None

    def command(self, argv: list[str]) -> list[str]:
        if not self.worker._available():
            raise ValueError("provider_scope_unavailable")
        job = self.job
        return [self.worker.systemd_run_binary, "--user", "--scope", "--quiet",
                f"--unit=ahs-native-{job.attempt_id}-{job.generation}",
                f"--property=MemoryMax={job.memory_bytes}", "--property=MemorySwapMax=0",
                f"--property=TasksMax={job.pids_limit}", f"--property=CPUQuota={job.cpus * 100:g}%",
                "--", *argv]

    @staticmethod
    def environment(provider: dict[str, str]) -> dict[str, str]:
        # D-Bus/XDG are launcher-only and are removed by provider_jail.execve.
        # No actual subscription credential is present in this environment.
        return {**_controller_environment(), **provider}

    async def capture(self, pid: int) -> None:
        self.cgroup = await self.worker._capture_cgroup_until_active(self.unit)
        self.events_fd = self.worker._open_cgroup_events(self.cgroup)
        if self.cgroup is None or self.events_fd is None:
            raise ValueError("provider_scope_unavailable")
        # The systemd client PID alone is not jail ownership. Verify that the
        # private PID namespace init is in the scope before any protocol input.
        from .codex_process_stop import _children, _private_init
        from .process_identity import capture_process_identity
        from pathlib import Path
        identity = capture_process_identity(pid)
        until = asyncio.get_running_loop().time() + .5
        while True:
            init = _private_init(_children(identity))
            if init is not None:
                groups = Path(f"/proc/{init.pid}/cgroup").read_text().splitlines()
                if f"0::{self.cgroup}" not in groups:
                    raise ValueError("provider_scope_unavailable")
                self.namespace_init = init
                break
            if asyncio.get_running_loop().time() >= until:
                raise ValueError("provider_scope_unavailable")
            await asyncio.sleep(.01)
        self.events_watch = await self.worker._create_cgroup_watch(
            self.events_fd, max(5.0, self.job.timeout_seconds + self.job.grace_seconds + 6.0))

    def identity(self) -> dict:
        if self.events_fd is None or self.cgroup is None or self.namespace_init is None:
            raise ValueError("provider_scope_unavailable")
        info = os.fstat(self.events_fd)
        return {"unit": self.unit, "control_group": self.cgroup, "device": info.st_dev, "inode": info.st_ino,
                "namespace_init": asdict(self.namespace_init)}

    async def stop_retaining_evidence(self, grace: float) -> str:
        """scope を止め、肯定的な kernel 観測だけを返す。保存完了後に aclose が必要。"""
        if self.cgroup is None or self.events_fd is None:
            await self.worker._control("kill", "--kill-whom=all", "--signal=KILL", self.unit)
            return "unconfirmed"
        confirmation = await self.worker._finish_cgroup_watch(
            self.events_watch, self.events_fd, self.cgroup, wait_seconds=0)
        if confirmation != "confirmed":
            confirmation = await self.worker._stop_unit_with_events(
                self.unit, grace, self.cgroup, self.events_fd, self.events_watch)
        # 同じ保持 FD で得た empty/HUP を保存する。再照会すると GC 後に証拠を失う。
        return confirmation

    async def aclose(self) -> None:
        """保存の成功・失敗にかかわらず、保持している監視と FD を一度だけ解放する。"""
        if self.events_watch is not None:
            self.events_watch.cancel()
            await asyncio.gather(self.events_watch, return_exceptions=True)
            self.events_watch = None
        if self.events_fd is not None:
            os.close(self.events_fd)
            self.events_fd = None

    async def stop(self, grace: float) -> str:
        """単独使用向けに停止と監視の解放を行う。worker の保存経路は retaining 版を使う。"""
        try:
            return await self.stop_retaining_evidence(grace)
        finally:
            await self.aclose()


PROVIDER_WORKER_ID = "local-codex-host-coding-v1"
_PROVIDER_DESCRIPTOR = {
    "worker_id": PROVIDER_WORKER_ID, "os": "linux", "applications": [], "gpu": "none",
    "isolation_modes": ["sandbox"], "native": False, "workspace_locality": "local",
    "remote_connection": None, "workspace_bindings": [],
}


class CodexProviderExecutor:
    """An admission descriptor only; never registered as a CommandExecution worker."""
    worker_id = PROVIDER_WORKER_ID
    workspace_locality = "local"

    @staticmethod
    def public_snapshot():
        return {**_PROVIDER_DESCRIPTOR, "applications": [], "isolation_modes": ["sandbox"], "workspace_bindings": []}


def admit_provider_executor(requirements, *, require_host_scope: bool = True):
    """require_host_scope=False は per-Run container で動く coding 用。systemd / bubblewrap を要求しない。"""
    from .execution_resources import ExecutionError
    import sys
    if (requirements.os not in {None, "linux"} or requirements.applications
            or requirements.gpu != "none" or requirements.workspace_locality not in {"any", "local"}
            or requirements.native == "required"):
        raise ExecutionError("unsupported_capability", "Host coding provider cannot satisfy Worker requirements", 501)
    if sys.platform != "linux" or (require_host_scope and not NativeLocalWorker()._available()):
        raise ExecutionError("unsupported_capability", "Host coding requires Linux systemd and bubblewrap", 501)
    return CodexProviderExecutor()


async def stop_recovered_provider_scope(attempt_id: str, generation: int, evidence: dict) -> str:
    """Never recover a new scope from a reused name or infer success from absence."""
    from .native_worker import _safe_cgroup_path
    worker = NativeLocalWorker()
    unit = worker._unit(f"{attempt_id}-provider", generation)
    if (not isinstance(evidence, dict) or set(evidence) not in ({"unit", "control_group", "device", "inode"},
                                                         {"unit", "control_group", "device", "inode", "namespace_init"})
            or evidence.get("unit") != unit):
        return "unconfirmed"
    group = await worker._capture_cgroup(unit)
    if group != evidence.get("control_group"):
        return "unconfirmed"
    path = _safe_cgroup_path(group or "")
    if path is None:
        return "unconfirmed"
    events_fd = worker._open_cgroup_events(group)
    if events_fd is None:
        return "unconfirmed"
    watch = None
    try:
        info = os.fstat(events_fd)
        if (info.st_dev, info.st_ino) != (evidence.get("device"), evidence.get("inode")):
            return "unconfirmed"
        # Do not reopen cgroup.events after identity validation. Its retained
        # inode, rather than a replacement path, owns the recovered stop proof.
        watch = await worker._create_cgroup_watch(events_fd, 6.0)
        return await worker._stop_unit_with_events(unit, 0, group, events_fd, watch)
    except (OSError, ValueError, RuntimeError):
        return "unconfirmed"
    finally:
        if watch is not None:
            watch.cancel()
            await asyncio.gather(watch, return_exceptions=True)
        os.close(events_fd)
