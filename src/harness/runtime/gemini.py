"""Gemini CLI provider adapter。

Gemini CLI は `--prompt` と `--output-format stream-json` で headless 実行できるため、
他の CLI provider と同じ subprocess 境界で RuntimeSession として扱う。
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import os
import shlex
import shutil
from collections.abc import AsyncIterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .. import process_env
from ..activity import emit_runtime_event
from ..logging_setup import log
from .base import RuntimeEvent, RuntimePrompt, RuntimeResult, RuntimeTurnError, prompt_text
from .translation import apply_common_timeout, translate_runtime_config

_PROCESS_EXIT_TIMEOUT_SECONDS = 2.0
_STREAM_READER_LIMIT_BYTES = 4 * 1024 * 1024
_DEFAULT_TIMEOUT_SECONDS = 600.0  # timeout 未指定時のデフォルト (CLI が認証待ち等でハングした場合の上限)


@dataclass(slots=True)
class GeminiRuntimeSession:
    """`gemini` headless 実行を harness の RuntimeSession として扱う。"""

    model: str | None
    cwd: str
    config: dict[str, Any] = field(default_factory=dict)
    session_id: str | None = None
    system_preamble: str | None = None
    provider: str = "gemini"

    async def disconnect(self) -> None:
        """CLI は呼び出しごとに終了するため、切断処理は不要。"""
        return None

    async def ask(self, prompt: RuntimePrompt) -> RuntimeResult:
        """Return only the authoritative terminal result, never activity text."""
        final_result: RuntimeResult | None = None
        async for item in self.stream(prompt):
            if isinstance(item, RuntimeEvent):
                emit_runtime_event(item)
            elif isinstance(item, RuntimeResult):
                final_result = item
        if final_result is not None:
            return final_result
        raise RuntimeError("gemini stream ended without a result")

    async def stream(self, prompt: RuntimePrompt) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        """Decode the CLI's explicit format; only assistant messages are answer text."""
        text = prompt_text(prompt)
        if self.system_preamble and self.session_id is None and not self.config.get("session_id"):
            text = f"{self.system_preamble}\n\n{text}"
        cmd = self._build_command(text)
        executable = shutil.which(cmd[0])
        if executable is None:
            raise RuntimeError("gemini CLI が見つかりません。PATH に gemini を追加してください")
        cmd[0] = executable
        output_format = self.config.get("output_format") or "stream-json"
        if output_format not in {"stream-json", "json", "text"}:
            raise ValueError("gemini.output_format must be stream-json, json, or text")

        timeout = _resolve_timeout(self.config)
        proc: asyncio.subprocess.Process | None = None
        stderr_task: asyncio.Task[None] | None = None
        full_text: list[str] = []
        session_id = self.session_id
        usage: dict | None = None
        terminal_seen = False
        failure: str | None = None
        json_lines: list[str] = []
        # Drain without exposing stderr (which can contain credentials or tool output).
        async def drain_stderr(reader: asyncio.StreamReader) -> None:
            while await reader.read(65536):
                pass

        def partial_result() -> RuntimeResult:
            return RuntimeResult(
                text="".join(full_text), usage=usage,
                runtime_session_id=session_id, provider=self.provider,
            )

        try:
            async with asyncio.timeout(timeout):
                proc = await asyncio.create_subprocess_exec(
                    *cmd, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
                    cwd=self.cwd, env=process_env.build_minimal_env(),
                    limit=_STREAM_READER_LIMIT_BYTES,
                )
            assert proc.stdout is not None and proc.stderr is not None
            stderr_task = asyncio.create_task(drain_stderr(proc.stderr))
            while True:
                # Scope cancellation to provider I/O. A deadline across yield
                # would cancel the caller while it handles SSE backpressure.
                async with asyncio.timeout(timeout):
                    raw = await proc.stdout.readline()
                if not raw:
                    break
                line = raw.decode("utf-8", errors="replace")
                if output_format == "text":
                    full_text.append(line)
                    yield line
                    continue
                if output_format == "json":
                    json_lines.append(line)
                    continue
                if not line.strip():
                    continue
                event = _parse_json_line(line)
                if event is None:
                    # Diagnostics and malformed JSON must not become assistant text.
                    continue
                event_type = event.get("type")
                if event_type == "init":
                    session_id = _extract_session_id(event) or session_id
                if event_type == "result":
                    terminal_seen = True
                    usage = _extract_usage(event)
                    if event.get("status") != "success" or event.get("error"):
                        failure = "provider_error" if event.get("status") == "error" else "invalid_terminal_result"
                elif _is_error_event(event):
                    failure = "provider_error"
                activity = _runtime_event_from_event(event)
                if activity is not None:
                    yield activity
                delta = _extract_text_delta(event) if event_type is not None else ""
                if delta:
                    full_text.append(delta)
                    yield delta
                if terminal_seen:
                    break

            # A terminal stream record is not proof of successful process exit.
            # Also bound shutdown after EOF, rather than another full idle timeout.
            try:
                async with asyncio.timeout(_PROCESS_EXIT_TIMEOUT_SECONDS):
                    await stderr_task
                    code = await proc.wait()
            except TimeoutError:
                raise RuntimeTurnError(
                    "gemini did not exit after output completion",
                    partial_result=partial_result(), diagnostics={"terminal_reason": "process_exit_timeout"},
                ) from None

            if output_format == "json":
                event = _parse_json_line("".join(json_lines))
                if event is None or "type" in event:
                    failure = "invalid_terminal_result"
                else:
                    terminal_seen = True
                    session_id = _extract_session_id(event) or session_id
                    usage = _extract_usage(event)
                    if event.get("error"):
                        failure = "provider_error"
                    delta = _extract_text_delta(event)
                    if delta:
                        full_text.append(delta)
                        yield delta
            if code != 0:
                raise RuntimeTurnError(
                    f"gemini failed with exit code {code}",
                    partial_result=partial_result(), diagnostics={"terminal_reason": "process_exit_error"},
                )
            if failure:
                raise RuntimeTurnError(
                    "gemini did not complete successfully",
                    partial_result=partial_result(), diagnostics={"terminal_reason": failure},
                )
            if output_format == "stream-json" and not terminal_seen:
                raise RuntimeTurnError(
                    "gemini stream ended without a terminal result",
                    partial_result=partial_result(), diagnostics={"terminal_reason": "missing_terminal_result"},
                )
            self.session_id = session_id
            yield partial_result()
        except TimeoutError:
            raise RuntimeTurnError(
                f"{self.provider} が {timeout:g} 秒間出力を返しませんでした (idle timeout)",
                partial_result=partial_result(), diagnostics={"terminal_reason": "idle_timeout"},
            ) from None
        finally:
            # Cancellation and generator close must kill AND reap the child.
            if proc is not None and proc.returncode is None:
                with contextlib.suppress(ProcessLookupError):
                    proc.kill()
            if stderr_task is not None and not stderr_task.done():
                stderr_task.cancel()
                with contextlib.suppress(asyncio.CancelledError):
                    await stderr_task
            if proc is not None and proc.returncode is None:
                try:
                    async with asyncio.timeout(_PROCESS_EXIT_TIMEOUT_SECONDS):
                        await asyncio.shield(proc.wait())
                except (TimeoutError, ProcessLookupError):
                    log.warning("gemini.process_reap_timeout")

    def _build_command(self, prompt: str) -> list[str]:
        command = self.config.get("command") or "gemini"
        cmd = _command_parts(command)

        for arg in self.config.get("args") or []:
            if isinstance(arg, str):
                cmd.append(arg)

        if self.model:
            cmd.extend(["--model", self.model])

        output_format = self.config.get("output_format") or "stream-json"
        if isinstance(output_format, str) and output_format:
            cmd.extend(["--output-format", output_format])

        if self.config.get("skip_trust"):
            cmd.append("--skip-trust")

        approval_mode = self.config.get("approval_mode")
        if isinstance(approval_mode, str) and approval_mode:
            cmd.extend(["--approval-mode", approval_mode])
        elif self.config.get("yolo"):
            cmd.append("--yolo")

        if self.session_id:
            resume_flag = self.config.get("resume_flag") or "--resume"
            if isinstance(resume_flag, str) and resume_flag:
                cmd.extend([resume_flag, self.session_id])

        session_id = self.config.get("session_id")
        if isinstance(session_id, str) and session_id and not self.session_id:
            cmd.extend(["--session-id", session_id])

        for key, value in (self.config.get("options") or {}).items() if isinstance(self.config.get("options"), dict) else []:
            flag = f"--{str(key).replace('_', '-')}"
            if isinstance(value, bool):
                if value:
                    cmd.append(flag)
            elif value is not None:
                cmd.extend([flag, str(value)])

        cmd.extend(["--prompt", prompt])
        return cmd


def build_gemini_session(
    preset,
    cwd_override: str | None,
    session_id: str | None,
    request_headers: dict[str, str] | None = None,
) -> GeminiRuntimeSession:
    """共通設定を解決して GeminiRuntimeSession を構築する。"""
    from ..config import get_config

    cwd = os.path.expanduser(cwd_override) if cwd_override is not None else preset.cwd
    translated = translate_runtime_config(get_config(), preset, request_headers)
    if (
        translated.mcp_servers
        or translated.plugin_paths
        or translated.skills
        or translated.agents
        or translated.unsupported_fields
    ):
        log.warning(
            "gemini.runtime_resources_unsupported",
            mcp_servers=list(translated.mcp_servers),
            plugins=list(translated.plugin_paths),
            skills=[skill.name for skill in translated.skills],
            agents=list(translated.agents),
            fields=list(translated.unsupported_fields),
        )
    return GeminiRuntimeSession(
        model=preset.model,
        cwd=str(Path(cwd).expanduser()),
        config=apply_common_timeout(dict(preset.gemini or {}), translated.timeout_seconds),
        session_id=session_id or None,
        system_preamble=translated.instructions,
    )


def _command_parts(command: object) -> list[str]:
    if isinstance(command, list) and all(isinstance(part, str) for part in command):
        return list(command)
    if isinstance(command, str):
        return shlex.split(command)
    return ["gemini"]


def _resolve_timeout(config: dict[str, Any]) -> float:
    """config の timeout (秒) を取得する。未指定/不正な型は default にフォールバックする。"""
    timeout = config.get("timeout")
    if isinstance(timeout, (int, float)) and not isinstance(timeout, bool) and timeout > 0:
        return float(timeout)
    return _DEFAULT_TIMEOUT_SECONDS


def _parse_json_line(line: str) -> dict[str, Any] | None:
    try:
        data = json.loads(line)
    except json.JSONDecodeError:
        log.debug("gemini.json_parse.skipped")
        return None
    return data if isinstance(data, dict) else None


def _is_error_event(event: dict[str, Any]) -> bool:
    typ = event.get("type")
    if not isinstance(typ, str):
        return False
    if typ == "error":
        return event.get("severity") != "warning"
    if typ == "result":
        return event.get("status") != "success" or bool(event.get("error"))
    # Failed tool calls can be recovered by the agent and are not turn failures.
    return typ in {"failed", "turn.failed"}


def _runtime_event_from_event(event: dict[str, Any]) -> RuntimeEvent | None:
    typ = event.get("type")
    if not isinstance(typ, str):
        return None
    if typ in {"tool_use", "tool_result"}:
        payload = {"phase": "started" if typ == "tool_use" else "completed"}
        tool_id = event.get("tool_id")
        if isinstance(tool_id, str):
            payload["call_id"] = tool_id[:200]
        if isinstance(event.get("status"), str) and event["status"] in {"success", "error"}:
            payload["status"] = event["status"]
        name = event.get("tool_name")
        return RuntimeEvent(
            kind="tool", tool_name=name[:200] if isinstance(name, str) else None,
            summary="tool call" if typ == "tool_use" else "tool result", payload=payload,
        )
    if typ == "error" and event.get("severity") == "warning":
        return RuntimeEvent(kind="warning", summary="gemini warning", payload={"severity": "warning"})
    return None


def _extract_session_id(event: dict[str, Any]) -> str | None:
    for key in ("session_id", "sessionId", "conversation_id", "thread_id", "run_id"):
        value = event.get(key)
        if isinstance(value, str) and value:
            return value
    value = event.get("id")
    typ = str(event.get("type", ""))
    if isinstance(value, str) and value and any(marker in typ for marker in ("session", "conversation", "thread", "run")):
        return value
    return None


def _extract_text_delta(event: dict[str, Any]) -> str:
    """Allow known assistant shapes only, never generic message/output fields."""
    typ = event.get("type")
    if typ == "message":
        content = event.get("content")
        return content if event.get("role") == "assistant" and isinstance(content, str) else ""
    # The non-streaming --output-format json envelope has no event type.
    if typ is None and isinstance(event.get("response"), str):
        return event["response"]
    return ""


def _extract_usage(event: dict[str, Any]) -> dict | None:
    usage = event.get("usage") or event.get("usageMetadata") or event.get("stats")
    if isinstance(usage, dict):
        return usage
    return None
