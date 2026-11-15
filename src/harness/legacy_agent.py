"""専用 process group で legacy provider を動かし、停止証拠を返す。"""

from __future__ import annotations

import asyncio
import contextlib
from dataclasses import dataclass
import json
import os
from pathlib import Path
import signal
import sys
from collections.abc import Awaitable, Callable

import structlog

from . import process_env
from .native_claude import NativeAgentResult
from .agent_deadlines import AgentStartRejected
from .process_identity import ProcessIdentity, capture_process_identity


log = structlog.get_logger()


@dataclass(frozen=True)
class LegacyAgentJob:
    """永続 snapshot に secret を追加せず stdin だけで渡す内部 job。"""

    workspace: Path
    config: dict
    legacy_model: str
    instructions: str
    prompt: str
    output_contract: str
    max_turns: int
    timeout_seconds: float
    grace_seconds: float
    output_limit_bytes: int
    memory_bytes: int
    pids_limit: int
    cpus: float
    validate_start: Callable[[], Awaitable[None]] | None = None
    work_remaining: Callable[[], float] | None = None


def _legacy_child_env(job: LegacyAgentJob) -> dict[str, str]:
    """Build a minimal env for legacy_agent_runner plus only the job's credential env."""
    overrides: dict[str, str] = {
        "HARNESS_CONFIG": "/dev/null",
        "PYTHON_DOTENV_DISABLED": "1",
    }
    cfg = job.config if isinstance(job.config, dict) else {}
    models = cfg.get("models") if isinstance(cfg.get("models"), dict) else {}
    preset = models.get(job.legacy_model) if isinstance(models.get(job.legacy_model), dict) else {}
    routes = cfg.get("routes") if isinstance(cfg.get("routes"), dict) else {}
    connections = cfg.get("connections") if isinstance(cfg.get("connections"), dict) else {}

    route_name = preset.get("route")
    route = routes.get(route_name) if isinstance(route_name, str) and isinstance(routes.get(route_name), dict) else {}
    provider = route.get("driver", "").split(".", 1)[0] or preset.get("provider") or ""
    conn_name = route.get("connection")
    conn = connections.get(conn_name) if isinstance(conn_name, str) and isinstance(connections.get(conn_name), dict) else {}

    candidate_names: list[str] = []
    auth_token_env = preset.get("anthropic_auth_token_env")
    if isinstance(auth_token_env, str) and auth_token_env:
        candidate_names.append(auth_token_env)
    secret = conn.get("secret")
    if isinstance(secret, str) and secret.startswith("env:") and secret[4:]:
        candidate_names.append(secret[4:])
    antigravity = preset.get("antigravity")
    if isinstance(antigravity, dict) and isinstance(antigravity.get("api_key_env"), str) and antigravity.get("api_key_env"):
        candidate_names.append(antigravity["api_key_env"])

    if provider == "claude":
        candidate_names.extend(("ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"))
    elif provider == "cursor" and not candidate_names:
        candidate_names.append("CURSOR_API_KEY")

    for name in candidate_names:
        value = process_env.get(name)
        if value is not None:
            overrides[name] = value

    return process_env.build_minimal_env(include_python=True, overrides=overrides)


class LegacyAgentWorker:
    """provider の cancel API に依存せず、所有する group を止めて子を回収する。"""

    def __init__(self, runner_command: tuple[str, ...] | None = None):
        self.runner_command = runner_command or (sys.executable, "-m", "harness.legacy_agent_runner")

    async def execute(
        self, job: LegacyAgentJob, cancel: asyncio.Event, *,
        on_process_started: Callable[[int], Awaitable[None]],
        on_event: Callable[[str, dict], Awaitable[None]],
        on_runtime_stopped: Callable[[], None] | None = None,
    ) -> NativeAgentResult:
        process = None
        tasks = []
        content = b""
        usage = {"source": "unknown", "cost": None, "input_tokens": None, "output_tokens": None}
        status, reason, stop = "failed", "provider_error", "unconfirmed"
        deadline = asyncio.get_running_loop().time() + job.timeout_seconds
        spawn = None
        try:
            if cancel.is_set():
                raise asyncio.CancelledError
            if asyncio.get_running_loop().time() >= deadline:
                raise TimeoutError
            if job.validate_start is not None:
                await job.validate_start()
            # 子は親の検証済み設定を stdin から受け取る。再度の設定ファイル探索はしない。
            spawn = asyncio.create_task(asyncio.create_subprocess_exec(
                *self.runner_command, cwd=job.workspace, start_new_session=True,
                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.DEVNULL, limit=max(65536, job.output_limit_bytes * 6 + 65536),
                env=_legacy_child_env(job),
            ))
            process = await asyncio.shield(spawn)

            async def exchange():
                nonlocal content, usage
                await on_process_started(process.pid)
                if cancel.is_set():
                    raise asyncio.CancelledError
                if (job.work_remaining() <= 0 if job.work_remaining is not None
                        else asyncio.get_running_loop().time() >= deadline):
                    raise TimeoutError
                payload = {
                    "config": job.config, "legacy_model": job.legacy_model,
                    "workspace": str(job.workspace), "instructions": job.instructions, "prompt": job.prompt,
                    "max_turns": job.max_turns, "output_limit_bytes": job.output_limit_bytes,
                }
                process.stdin.write(json.dumps(payload).encode() + b"\n")
                await process.stdin.drain()
                process.stdin.close()
                await on_event("provider_started", {"backend": "legacy", "pid": process.pid})
                event_bytes = 0
                while line := await process.stdout.readline():
                    message = json.loads(line)
                    if message["type"] == "result":
                        content = message["text"].encode("utf-8")
                        if len(content) > job.output_limit_bytes:
                            content = content[:job.output_limit_bytes]
                            return "failed", "output_limit_exceeded"
                        usage = message["usage"]
                        if job.output_contract == "json":
                            try:
                                json.loads(content)
                            except (ValueError, UnicodeError):
                                return "failed", "invalid_json_output"
                        return "succeeded", "completed"
                    if message["type"] == "error":
                        return "failed", message["reason"]
                    # 進捗 journal も無制限に増やさず、最終 result とは別の上限で記録する。
                    event_bytes += len(line)
                    if event_bytes <= job.output_limit_bytes:
                        await on_event("provider_progress", message["payload"])
                return "failed", "provider_error"

            response = asyncio.create_task(exchange())
            cancelled = asyncio.create_task(cancel.wait())
            limits = asyncio.create_task(_watch_limits(process.pid, job))
            tasks = [response, cancelled, limits]
            if job.work_remaining is not None:
                tasks.append(asyncio.create_task(_watch_work_timeout(job.work_remaining)))
            done, _ = await asyncio.wait(tasks, timeout=None if job.work_remaining is not None
                                         else max(0, deadline - asyncio.get_running_loop().time()),
                                         return_when=asyncio.FIRST_COMPLETED)
            if cancel.is_set():
                status, reason = "cancelled", "cancelled"
            elif not done or (job.work_remaining is not None and tasks[-1] in done):
                status, reason = "timeout", "timeout"
            elif limits in done:
                status, reason = "failed", limits.result()
            else:
                status, reason = response.result()
        except asyncio.CancelledError:
            status, reason = "cancelled", "cancelled"
        except TimeoutError:
            status, reason = "timeout", "timeout"
        except AgentStartRejected as exc:
            status, reason = "failed", exc.code if spawn is None else "provider_error"
        except Exception:
            status, reason = "failed", "provider_error"
        finally:
            # spawn 中の task cancellation でも、生成された子を所有して回収する。
            if process is None and spawn is not None:
                while not spawn.done():
                    try:
                        await asyncio.shield(spawn)
                    except asyncio.CancelledError:
                        continue
                    except Exception:
                        break
                if not spawn.cancelled() and spawn.exception() is None:
                    process = spawn.result()
            for task in tasks:
                task.cancel()
            if process is not None:
                # caller task の cancellation が来ても停止処理を途中で捨てない。
                cleanup = asyncio.create_task(_shutdown(process, job.grace_seconds))
                while not cleanup.done():
                    try:
                        await asyncio.shield(cleanup)
                    except asyncio.CancelledError:
                        continue
                stop = cleanup.result()
                if stop == "confirmed" and on_runtime_stopped is not None:
                    try:
                        on_runtime_stopped()
                    except AgentStartRejected:
                        status, reason = "failed", "provider_error"
            else:
                stop = "unconfirmed" if spawn is not None else "confirmed"
            await asyncio.gather(*tasks, return_exceptions=True)
        try:
            await on_event("provider_finished", {"backend": "legacy", "status": status, "reason": reason,
                                                 "stop_confirmation": stop})
        except Exception as exc:
            log.warning("legacy_agent.finished_event_failed", error_type=type(exc).__name__, stop_confirmation=stop)
        return NativeAgentResult(status=status, reason=reason, content=content, stop_confirmation=stop, usage=usage,
                                 output_bytes=0 if process is None and job.work_remaining is not None else None,
                                 turns=0 if process is None and job.work_remaining is not None else None,
                                 launch_outcome="started" if process is not None else "unknown" if spawn is not None else "not_started")


async def _watch_work_timeout(remaining: Callable[[], float]) -> None:
    while True:
        seconds = remaining()
        if seconds <= 0:
            return
        await asyncio.sleep(min(seconds, 0.25))


async def _shutdown(process: asyncio.subprocess.Process, grace: float) -> str:
    """TERM → grace → KILL を group 全体へ送り、wait 完了後だけ confirmed にする。"""
    try:
        with contextlib.suppress(ProcessLookupError):
            os.killpg(process.pid, signal.SIGCONT)
            os.killpg(process.pid, signal.SIGTERM)
        try:
            await asyncio.wait_for(asyncio.shield(process.wait()), grace)
        except TimeoutError:
            pass
        # leader が先に終了しても、生き残った同一 group の子を放置しない。
        with contextlib.suppress(ProcessLookupError):
            os.killpg(process.pid, signal.SIGKILL)
        await asyncio.wait_for(process.wait(), 5)
        return "confirmed" if process.returncode is not None else "unconfirmed"
    except (OSError, TimeoutError):
        return "unconfirmed"


async def _watch_limits(group: int, job: LegacyAgentJob) -> str:
    """host group の RSS / thread 数を監視し、累積 CPU 使用で実行速度を制限する。"""
    started = asyncio.get_running_loop().time()
    ticks = os.sysconf("SC_CLK_TCK")
    page_size = os.sysconf("SC_PAGE_SIZE")
    peak_cpu = 0.0
    while True:
        memory = pids = cpu = 0
        for entry in Path("/proc").iterdir():
            if not entry.name.isdigit():
                continue
            try:
                fields = (entry / "stat").read_text().rpartition(")")[2].split()
                if int(fields[2]) != group:
                    continue
                memory += int(fields[21]) * page_size
                pids += int(fields[17])
                cpu += sum(int(fields[index]) for index in (11, 12, 13, 14))
            except (FileNotFoundError, ProcessLookupError, PermissionError):
                continue
        if memory > job.memory_bytes:
            return "memory_limit_exceeded"
        if pids > job.pids_limit:
            return "pids_limit_exceeded"
        peak_cpu = max(peak_cpu, cpu / ticks)
        delay = peak_cpu / job.cpus - (asyncio.get_running_loop().time() - started)
        if delay > 0:
            try:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(group, signal.SIGSTOP)
                await asyncio.sleep(min(delay, 0.1))
            finally:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(group, signal.SIGCONT)
        else:
            await asyncio.sleep(0.05)


def _recovered_group_exists(identity: ProcessIdentity) -> bool:
    """所有根拠を再照合し、leaderless group も同じ PGID のまま追跡する。"""
    try:
        os.killpg(identity.pid, 0)
    except ProcessLookupError:
        return False
    try:
        current = capture_process_identity(identity.pid)
    except RuntimeError:
        try:
            os.stat(f"/proc/{identity.pid}")
        except FileNotFoundError:
            # Linux は group ID として使用中の PID を再割当しない。
            # 同じ boot / UID で leader が不在なら、残る group は元の実行に属する。
            if (identity.boot_id == Path("/proc/sys/kernel/random/boot_id").read_text().strip()
                    and identity.uid == os.getuid()):
                return True
        raise
    if current != identity or current.uid != os.getuid():
        raise ValueError("Recovered process group identity does not match")
    return True


async def stop_recovered_group(identity: ProcessIdentity, grace: float) -> str:
    """回復した group を TERM / KILL し、leader の有無によらず group 消滅を確認する。"""

    try:
        if not _recovered_group_exists(identity):
            return "confirmed"
        with contextlib.suppress(ProcessLookupError):
            os.killpg(identity.pid, signal.SIGCONT)
            os.killpg(identity.pid, signal.SIGTERM)
        await asyncio.sleep(grace)
        if not _recovered_group_exists(identity):
            return "confirmed"
        with contextlib.suppress(ProcessLookupError):
            os.killpg(identity.pid, signal.SIGKILL)
        deadline = asyncio.get_running_loop().time() + 5
        while True:
            if not _recovered_group_exists(identity):
                return "confirmed"
            if asyncio.get_running_loop().time() >= deadline:
                break
            await asyncio.sleep(0.01)
    except (OSError, RuntimeError, ValueError):
        pass
    return "unconfirmed"
