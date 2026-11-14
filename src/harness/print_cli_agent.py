"""Host subprocess worker for generic print-mode (`-p`) CLIs."""

from __future__ import annotations

import asyncio
from collections.abc import Awaitable, Callable
import contextlib
from dataclasses import asdict, dataclass
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import tempfile
from typing import Any

import structlog

from .agent_deadlines import AgentStartRejected
from .execution_resources import ExecutionError
from .legacy_agent import _shutdown, _watch_limits, _watch_work_timeout
from .native_claude import NativeAgentResult, _extract_json_object
from .print_cli_events import create_print_cli_parser, parse_agy_error, read_stderr_tail
from .print_cli_profiles import PrintCliProfile, get_print_cli_profile
from .provider_usage_limits import classify_print_cli_usage_limit

log = structlog.get_logger()

_ANSI_ESCAPE_RE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
_SECRET_PATTERNS = (
    (re.compile(r"(Bearer\s+)[^\s]+", re.IGNORECASE), r"\1[REDACTED]"),
    (re.compile(r"\bAIza[0-9A-Za-z_-]{10,}\b"), "[REDACTED]"),
    (re.compile(r"\bsk-[0-9A-Za-z_-]{10,}\b"), "[REDACTED]"),
    (re.compile(r"([?&](?:token|key|secret|auth|code|session)=)[^&\s]+", re.IGNORECASE), r"\1[REDACTED]"),
)
_STREAM_READER_MIN_LIMIT = 65536


def _normalize_home_key(login_home: Path | str) -> str:
    # Normalize path lexically without touching or opening files under login_home.
    return os.path.abspath(os.path.normpath(str(login_home)))


class _HomeSemaphoreRegistry:
    """In-memory per-(profile, login_home) concurrency limit registry."""

    def __init__(self) -> None:
        self._entries: dict[tuple[str, str], tuple[int, asyncio.Semaphore]] = {}

    def get(self, profile_id: str, login_home: Path | str, limit: int) -> asyncio.Semaphore:
        safe_limit = max(1, int(limit))
        key = (profile_id, _normalize_home_key(login_home))
        existing = self._entries.get(key)
        if existing is None or existing[0] != safe_limit:
            sem = asyncio.Semaphore(safe_limit)
            self._entries[key] = (safe_limit, sem)
            return sem
        return existing[1]

    def has_capacity(self, profile_id: str, login_home: Path | str, limit: int) -> bool:
        safe_limit = max(1, int(limit))
        key = (profile_id, _normalize_home_key(login_home))
        existing = self._entries.get(key)
        if existing is None or existing[0] != safe_limit:
            return True
        return not existing[1].locked()

    def clear(self) -> None:
        """Reset registry entries (intended for test isolation)."""
        self._entries.clear()


_HOME_SEMAPHORES = _HomeSemaphoreRegistry()


def has_print_cli_home_capacity(profile_id: str, login_home: Path | str) -> bool:
    """Return False when `login_home` already runs its maximum concurrent print CLIs."""
    profile = get_print_cli_profile(profile_id)
    return _HOME_SEMAPHORES.has_capacity(profile.id, login_home, profile.max_concurrent_per_home)


def build_print_cli_env(profile: PrintCliProfile, login_home: Path | str) -> dict[str, str]:
    """Build a strictly allowlisted child environment with only the profile login home added."""
    env: dict[str, str] = {}
    for key in profile.env_allowlist:
        value = os.environ.get(key)
        if value is not None:
            env[key] = value
    env[profile.login_home_env] = str(login_home)
    return env


def sanitize_stderr_tail(stderr: str, *, max_chars: int = 512) -> str:
    """Strip ANSI escapes, secret-looking tokens, and control characters from stderr tails."""
    cleaned = _ANSI_ESCAPE_RE.sub("", stderr)
    for pattern, replacement in _SECRET_PATTERNS:
        cleaned = pattern.sub(replacement, cleaned)
    cleaned = "".join(ch if ch in ("\n", "\t") or ord(ch) >= 32 else " " for ch in cleaned)
    cleaned = cleaned.strip()
    if len(cleaned) > max_chars:
        cleaned = cleaned[-max_chars:]
    return cleaned


def compose_print_cli_prompt(
    instructions: str,
    prompt: str,
    *,
    output_contract: str = "text",
    output_schema: dict[str, Any] | None = None,
) -> str:
    """Combine system instructions, prompt, and JSON-output directive if needed."""
    parts: list[str] = []
    if instructions.strip():
        parts.append(instructions.strip())
    if prompt:
        parts.append(prompt)
    if output_contract == "json":
        if output_schema:
            schema_text = json.dumps(output_schema, ensure_ascii=False, sort_keys=True)
            parts.append(
                "Return ONLY a single valid JSON object matching this schema "
                f"(no markdown prose outside the JSON): {schema_text}"
            )
        else:
            parts.append("Return ONLY a single valid JSON object (no surrounding prose).")
    return "\n\n".join(parts)


@dataclass(frozen=True)
class PrintCliJob:
    """Self-contained print-CLI execution request for `PrintCliWorker`."""

    profile_id: str
    cli_binary: Path | str
    model: str
    workspace: Path
    login_home: Path | str
    surface: str
    instructions: str
    prompt: str
    output_contract: str
    timeout_seconds: float
    grace_seconds: float
    output_limit_bytes: int
    memory_bytes: int
    pids_limit: int
    cpus: float
    output_schema: dict[str, Any] | None = None
    add_dirs: tuple[Path | str, ...] = ()
    validate_start: Callable[[], Awaitable[None]] | None = None
    work_remaining: Callable[[], float] | None = None


class PrintCliWorker:
    """Run an official `-p` CLI in an isolated env and dedicated process group."""

    async def execute(
        self,
        job: PrintCliJob,
        cancel: asyncio.Event,
        *,
        on_process_started: Callable[[int], Awaitable[None]],
        on_event: Callable[[str, dict[str, Any]], Awaitable[None]],
        on_runtime_stopped: Callable[[], None] | None = None,
    ) -> NativeAgentResult:
        profile = get_print_cli_profile(job.profile_id)
        sem = _HOME_SEMAPHORES.get(profile.id, job.login_home, profile.max_concurrent_per_home)
        if sem.locked():
            raise AgentStartRejected(
                "capacity_exhausted",
                f"Print CLI login home concurrency limit ({profile.max_concurrent_per_home}) reached",
                409,
            )

        await sem.acquire()
        sem_acquired = True
        process: asyncio.subprocess.Process | None = None
        spawn: asyncio.Task[asyncio.subprocess.Process] | None = None
        tasks: list[asyncio.Task[Any]] = []
        stderr_task: asyncio.Task[str] | None = None
        content = b""
        output_bytes = 0
        turns: int | None = None
        usage: dict[str, Any] = {
            "source": "unknown",
            "cost": None,
            "input_tokens": None,
            "output_tokens": None,
        }
        status: str = "failed"
        reason: str = "provider_error"
        stop = "confirmed"
        provider_limit = None
        deadline = asyncio.get_running_loop().time() + job.timeout_seconds

        try:
            if cancel.is_set():
                return NativeAgentResult(
                    status="cancelled",
                    reason="cancelled",
                    content=b"",
                    stop_confirmation="confirmed",
                    usage=usage,
                    output_bytes=0,
                    launch_outcome="not_started",
                )
            remaining_now = job.work_remaining() if job.work_remaining is not None else (
                deadline - asyncio.get_running_loop().time()
            )
            if remaining_now <= 0:
                return NativeAgentResult(
                    status="timeout",
                    reason="timeout",
                    content=b"",
                    stop_confirmation="confirmed",
                    usage=usage,
                    output_bytes=0,
                    launch_outcome="not_started",
                )
            if job.validate_start is not None:
                await job.validate_start()

            full_prompt = compose_print_cli_prompt(
                job.instructions,
                job.prompt,
                output_contract=job.output_contract,
                output_schema=job.output_schema,
            )
            # Keep --print-timeout strictly below AHS's own hard deadline.
            print_timeout_seconds = max(0.1, remaining_now * 0.85)
            env = build_print_cli_env(profile, job.login_home)

            with tempfile.TemporaryDirectory(prefix="ahs-print-cli-") as settings_dir:
                settings_path = profile.write_settings_file(job.surface, Path(settings_dir))
                argv = profile.render_argv(
                    model=job.model,
                    prompt=full_prompt,
                    timeout_seconds=print_timeout_seconds,
                    surface=job.surface,
                    settings_path=settings_path,
                    add_dirs=job.add_dirs,
                )
                stream_limit = max(_STREAM_READER_MIN_LIMIT, job.output_limit_bytes * 6 + 65536)
                spawn = asyncio.create_task(
                    asyncio.create_subprocess_exec(
                        str(job.cli_binary),
                        *argv,
                        cwd=job.workspace,
                        start_new_session=True,
                        stdin=asyncio.subprocess.DEVNULL,
                        stdout=asyncio.subprocess.PIPE,
                        stderr=asyncio.subprocess.PIPE,
                        limit=stream_limit,
                        env=env,
                    )
                )
                process = await asyncio.shield(spawn)

                assert process.stdout is not None
                assert process.stderr is not None
                stderr_task = asyncio.create_task(read_stderr_tail(process.stderr, max_bytes=32768))

                async def run_stream() -> tuple[str, str]:
                    nonlocal content, output_bytes, turns, usage, provider_limit
                    await on_process_started(process.pid)
                    if cancel.is_set():
                        raise asyncio.CancelledError
                    if (
                        job.work_remaining() <= 0
                        if job.work_remaining is not None
                        else asyncio.get_running_loop().time() >= deadline
                    ):
                        raise TimeoutError

                    await on_event(
                        "provider_started",
                        {"backend": "print_cli", "profile": profile.id, "pid": process.pid},
                    )
                    parser = create_print_cli_parser(profile.parser)
                    streamed_bytes = 0
                    overflowed = False

                    while True:
                        try:
                            raw_line = await process.stdout.readline()
                        except ValueError:
                            outcome = parser.finalize()
                            usage = dict(outcome.usage)
                            turns = outcome.turns
                            encoded = outcome.content.encode("utf-8")[: job.output_limit_bytes]
                            content = encoded
                            output_bytes = len(encoded)
                            return "failed", "output_limit_exceeded"
                        if not raw_line:
                            break
                        line = raw_line.decode("utf-8", errors="replace")
                        events = parser.feed_line(line)
                        for event in events:
                            if streamed_bytes < job.output_limit_bytes:
                                payload = asdict(event)
                                streamed_bytes += len(json.dumps(payload, default=str).encode("utf-8"))
                                if streamed_bytes <= job.output_limit_bytes:
                                    await on_event("provider_progress", payload)

                    returncode = await process.wait()
                    stderr_tail = await stderr_task
                    outcome = parser.finalize()
                    usage = dict(outcome.usage)
                    turns = outcome.turns

                    raw_text = outcome.content
                    encoded = raw_text.encode("utf-8")
                    if len(encoded) > job.output_limit_bytes:
                        content = encoded[: job.output_limit_bytes]
                        output_bytes = len(content)
                        overflowed = True
                    else:
                        content = encoded
                        output_bytes = len(encoded)

                    sanitized_tail = sanitize_stderr_tail(stderr_tail)
                    agy_diag = parse_agy_error(stderr_tail)
                    evidence: dict[str, Any] = {
                        **outcome.diagnostics,
                        **agy_diag,
                        "profile": profile.id,
                        "stderr_tail": sanitized_tail,
                        "error_lines": outcome.raw_error_texts,
                    }
                    detected_limit = classify_print_cli_usage_limit(
                        profile,
                        evidence,
                        datetime.now(timezone.utc),
                    )
                    if detected_limit is not None:
                        provider_limit = detected_limit
                        return "failed", "provider_usage_limit"

                    mapped_exit = profile.classify_exit_code(returncode)
                    if mapped_exit == "timeout":
                        return "timeout", "timeout"
                    if overflowed:
                        return "failed", "output_limit_exceeded"
                    if not outcome.saw_result:
                        return "failed", "missing_completion"
                    if outcome.result_status is not None and outcome.result_status != "SUCCESS":
                        return "failed", "provider_error"
                    if returncode != 0:
                        return "failed", "provider_error"

                    if job.output_contract == "json":
                        extracted = _extract_json_object(content)
                        if extracted is None:
                            return "failed", "invalid_json_output"
                        if len(extracted) > job.output_limit_bytes:
                            content = extracted[: job.output_limit_bytes]
                            output_bytes = len(content)
                            return "failed", "output_limit_exceeded"
                        content = extracted
                        output_bytes = len(content)

                    return "succeeded", "completed"

                response_task = asyncio.create_task(run_stream())
                cancelled_task = asyncio.create_task(cancel.wait())
                limits_task = asyncio.create_task(_watch_limits(process.pid, job))
                tasks = [response_task, cancelled_task, limits_task]
                if job.work_remaining is not None:
                    tasks.append(asyncio.create_task(_watch_work_timeout(job.work_remaining)))

                wait_timeout = (
                    None
                    if job.work_remaining is not None
                    else max(0.0, deadline - asyncio.get_running_loop().time())
                )
                done, _ = await asyncio.wait(
                    tasks,
                    timeout=wait_timeout,
                    return_when=asyncio.FIRST_COMPLETED,
                )
                if cancel.is_set():
                    status, reason = "cancelled", "cancelled"
                elif not done or (job.work_remaining is not None and tasks[-1] in done):
                    status, reason = "timeout", "timeout"
                elif limits_task in done:
                    status, reason = "failed", limits_task.result()
                else:
                    status, reason = response_task.result()

        except asyncio.CancelledError:
            status, reason = "cancelled", "cancelled"
        except TimeoutError:
            status, reason = "timeout", "timeout"
        except AgentStartRejected:
            if spawn is None:
                raise
            status, reason = "failed", "provider_error"
        except ExecutionError:
            raise
        except Exception as exc:
            log.warning("print_cli.worker_failed", profile=profile.id, error_type=type(exc).__name__)
            status, reason = "failed", "provider_error"
        finally:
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
            if stderr_task is not None and not stderr_task.done():
                stderr_task.cancel()
            if process is not None:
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
            if stderr_task is not None:
                await asyncio.gather(stderr_task, return_exceptions=True)
            if sem_acquired:
                sem.release()

        with contextlib.suppress(Exception):
            await on_event(
                "provider_finished",
                {
                    "backend": "print_cli",
                    "profile": profile.id,
                    "status": status,
                    "reason": reason,
                    "stop_confirmation": stop,
                },
            )
        return NativeAgentResult(
            status=status,
            reason=reason,
            content=content,
            stop_confirmation=stop,
            usage=usage,
            provider_limit=provider_limit,
            provider_session_id=None,
            output_bytes=output_bytes,
            turns=turns,
            launch_outcome=(
                "started" if process is not None else "unknown" if spawn is not None else "not_started"
            ),
        )
