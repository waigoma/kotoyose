"""Antigravity CLI provider adapter。

Google AI Pro / Ultra の subscription-backed quota を維持するため、公式 `agy`
CLI の headless protocol を subprocess 境界で利用する。最新版 CLI の
stream-json protocol を使い、MCP / Skills / Agents は workspace plugin overlay
として注入する。
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import os
import shlex
import shutil
from collections import deque
from collections.abc import AsyncIterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from ..logging_setup import log
from .antigravity_probe import (
    MIN_ANTIGRAVITY_CLI_VERSION,
    probe_antigravity_cli,
)
from .antigravity_workspace import AntigravityWorkspaceOverlay
from .base import RuntimeEvent, RuntimePrompt, RuntimeResult, prompt_text
from .translation import apply_common_timeout, translate_runtime_config

_DEFAULT_TIMEOUT_SECONDS = 600.0
_STDERR_TAIL_LINES = 80
_STREAM_READER_LIMIT_BYTES = 4 * 1024 * 1024
_PROCESS_EXIT_TIMEOUT_SECONDS = 2.0
_MIN_CLI_VERSION = MIN_ANTIGRAVITY_CLI_VERSION


@dataclass(slots=True)
class AntigravityRuntimeSession:
    """`agy` headless session を harness の RuntimeSession として扱う。"""

    model: str | None
    cwd: str
    config: dict[str, Any] = field(default_factory=dict)
    session_id: str | None = None
    provider: str = "antigravity"
    system_preamble: str | None = None
    overlay: AntigravityWorkspaceOverlay | None = None

    _process: asyncio.subprocess.Process | None = field(default=None, init=False, repr=False)
    _stderr_task: asyncio.Task[None] | None = field(default=None, init=False, repr=False)
    _stderr_tail: deque[str] = field(
        default_factory=lambda: deque(maxlen=_STDERR_TAIL_LINES),
        init=False,
        repr=False,
    )
    _turn_lock: asyncio.Lock = field(default_factory=asyncio.Lock, init=False, repr=False)
    _preamble_sent: bool = field(default=False, init=False, repr=False)
    _last_usage: dict[str, Any] | None = field(default=None, init=False, repr=False)
    invalidated: bool = field(default=False, init=False)

    async def disconnect(self) -> None:
        """永続 `agy` process と一時 workspace customization を解放する。"""
        proc = self._process
        self._process = None
        if proc is not None and proc.returncode is None:
            if proc.stdin is not None:
                with contextlib.suppress(BrokenPipeError, ConnectionResetError):
                    proc.stdin.close()
                    await proc.stdin.wait_closed()
            try:
                async with asyncio.timeout(2.0):
                    await proc.wait()
            except TimeoutError:
                with contextlib.suppress(ProcessLookupError):
                    proc.kill()
                with contextlib.suppress(Exception):
                    await proc.wait()

        if self._stderr_task is not None:
            if not self._stderr_task.done():
                self._stderr_task.cancel()
            with contextlib.suppress(asyncio.CancelledError, Exception):
                await self._stderr_task
            self._stderr_task = None

        if self.overlay is not None:
            self.overlay.cleanup()

    async def ask(self, prompt: RuntimePrompt) -> RuntimeResult:
        """Antigravity CLI を非対話実行し、最終応答を返す。"""
        chunks: list[str] = []
        final_session_id: str | None = self.session_id
        final_usage: dict | None = None
        async for item in self.stream(prompt):
            if isinstance(item, RuntimeResult):
                final_session_id = item.runtime_session_id
                final_usage = item.usage
                continue
            if isinstance(item, RuntimeEvent):
                continue
            chunks.append(item)
        return RuntimeResult(
            text="".join(chunks),
            usage=final_usage,
            runtime_session_id=final_session_id,
            provider=self.provider,
        )

    async def stream(
        self, prompt: RuntimePrompt
    ) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        """`agy` stream-json を OpenAI SSE / activity event へ正規化する。"""
        text = prompt_text(prompt)
        iterator = (
            self._stream_persistent(text)
            if self.config.get("persistent", True)
            else self._stream_one_shot(text)
        )
        try:
            async for item in iterator:
                yield item
        finally:
            await iterator.aclose()

    async def _stream_persistent(
        self, prompt: str
    ) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        async with self._turn_lock:
            proc = await self._ensure_process()
            completed = False
            try:
                if proc.stdin is None or proc.stdout is None:
                    raise RuntimeError("agy stream pipes are unavailable")

                prompt = self._with_preamble(prompt)
                message = {
                    "event": "user",
                    "message": {"content": prompt},
                }
                proc.stdin.write(
                    (json.dumps(message, ensure_ascii=False) + "\n").encode("utf-8")
                )
                await proc.stdin.drain()

                async for item in self._read_turn(proc.stdout, cumulative_usage=True):
                    yield item
                completed = True
            except (BrokenPipeError, ConnectionResetError) as exc:
                raise RuntimeError(
                    self._process_error("agy persistent process closed before prompt")
                ) from exc
            finally:
                if not completed:
                    # 中断した stream の unread result を次 turn が回答として拾わないよう、
                    # process ごと無効化する。kill は await より先に行い、task cancellation
                    # の最中でも stale process を確実に止める。
                    await self._invalidate_process(proc)

    async def _stream_one_shot(
        self, prompt: str
    ) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        prompt = self._with_preamble(prompt)
        cmd = self._build_command(prompt=prompt, persistent=False)
        executable = shutil.which(cmd[0])
        if executable is None:
            raise RuntimeError("agy CLI が見つかりません。PATH に agy を追加してください")
        cmd[0] = executable
        await _verify_cli_version(self._version_command(executable))

        proc = await asyncio.create_subprocess_exec(
            *cmd,
            stdin=asyncio.subprocess.DEVNULL,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
            cwd=self.cwd,
            limit=_STREAM_READER_LIMIT_BYTES,
        )
        assert proc.stdout is not None
        assert proc.stderr is not None
        stderr_task = asyncio.create_task(proc.stderr.read())
        final_result: RuntimeResult | None = None
        try:
            async for item in self._read_turn(proc.stdout, cumulative_usage=False):
                # Text / activity は streaming を保ち、完了通知だけは正常終了確認後に渡す。
                if isinstance(item, RuntimeResult):
                    final_result = item
                else:
                    yield item
            try:
                async with asyncio.timeout(_PROCESS_EXIT_TIMEOUT_SECONDS):
                    stderr = (await stderr_task).decode(
                        "utf-8", errors="replace"
                    ).strip()
                    code = await proc.wait()
            except TimeoutError:
                raise RuntimeError("agy が result 後に終了しませんでした") from None
            if code != 0:
                raise RuntimeError(stderr or f"agy failed with exit code {code}")
            if final_result is not None:
                yield final_result
        finally:
            if proc.returncode is None:
                with contextlib.suppress(ProcessLookupError):
                    proc.kill()
            if not stderr_task.done():
                stderr_task.cancel()
                with contextlib.suppress(asyncio.CancelledError):
                    await stderr_task
            if proc.returncode is None:
                try:
                    async with asyncio.timeout(_PROCESS_EXIT_TIMEOUT_SECONDS):
                        await asyncio.shield(proc.wait())
                except TimeoutError:
                    log.warning("antigravity.one_shot_process_reap_timeout")
                except Exception:
                    pass

    async def _ensure_process(self) -> asyncio.subprocess.Process:
        if self._process is not None and self._process.returncode is None:
            return self._process

        cmd = self._build_command(prompt=None, persistent=True)
        executable = shutil.which(cmd[0])
        if executable is None:
            raise RuntimeError("agy CLI が見つかりません。PATH に agy を追加してください")
        cmd[0] = executable
        await _verify_cli_version(self._version_command(executable))

        proc = await asyncio.create_subprocess_exec(
            *cmd,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
            cwd=self.cwd,
            limit=_STREAM_READER_LIMIT_BYTES,
        )
        assert proc.stderr is not None
        self._stderr_tail.clear()
        # stream-json の usage は process 全体の累積値。child を再生成したら
        # counter も 0 から始まるため、前 process の基準値を持ち越さない。
        self._last_usage = None
        self._stderr_task = asyncio.create_task(self._drain_stderr(proc.stderr))
        self._process = proc
        return proc

    async def _drain_stderr(self, reader: asyncio.StreamReader) -> None:
        try:
            async for raw in reader:
                line = raw.decode("utf-8", errors="replace").rstrip()
                if line:
                    self._stderr_tail.append(line)
        except asyncio.CancelledError:
            raise
        except Exception as exc:
            log.debug("antigravity.stderr_drain_failed", error=str(exc))

    async def _invalidate_process(self, proc: asyncio.subprocess.Process) -> None:
        """未完了 turn の process を停止し、session を再利用不可にする。"""
        self.invalidated = True
        if self._process is proc:
            self._process = None
        if proc.returncode is None:
            with contextlib.suppress(ProcessLookupError):
                proc.kill()
        if self.overlay is not None:
            self.overlay.cleanup()
        with contextlib.suppress(Exception):
            await proc.wait()
        if self._stderr_task is not None:
            if not self._stderr_task.done():
                self._stderr_task.cancel()
            with contextlib.suppress(asyncio.CancelledError, Exception):
                await self._stderr_task
            self._stderr_task = None

    async def _read_turn(
        self,
        reader: asyncio.StreamReader,
        *,
        cumulative_usage: bool,
    ) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        timeout = _resolve_timeout(self.config)
        chunks: list[str] = []
        final_usage: dict | None = None

        while True:
            try:
                async with asyncio.timeout(timeout):
                    raw = await reader.readline()
            except TimeoutError:
                self.invalidated = True
                raise RuntimeError(
                    f"{self.provider} が {timeout:g} 秒間出力を返しませんでした (idle timeout)"
                ) from None

            if not raw:
                self.invalidated = True
                raise RuntimeError(self._process_error("agy stream closed unexpectedly"))

            line = raw.decode("utf-8", errors="replace").strip()
            if not line:
                continue
            event = _parse_json_text(line)
            if event is None:
                log.debug("antigravity.stream_json_parse_skipped", line=line[:200])
                continue

            event_name = str(event.get("event") or "").lower()

            if event_name == "init":
                session_id = _extract_session_id(event)
                if session_id:
                    self.session_id = session_id
                continue

            if event_name == "step_update":
                update = event.get("step_update")
                if not isinstance(update, dict):
                    continue
                session_id = _extract_session_id(update)
                if session_id:
                    self.session_id = session_id

                delta = update.get("text_delta")
                if isinstance(delta, str) and delta:
                    chunks.append(delta)
                    yield delta

                runtime_event = _runtime_event_from_step(update)
                if runtime_event is not None:
                    yield runtime_event
                continue

            if event_name == "result":
                result = event.get("result")
                payload = result if isinstance(result, dict) else event
                session_id = _extract_session_id(payload) or _extract_session_id(event)
                if session_id:
                    self.session_id = session_id

                status = str(payload.get("status") or "").upper()
                if status and status != "SUCCESS":
                    self.invalidated = True
                    error = payload.get("error")
                    raise RuntimeError(
                        str(error)
                        if error
                        else self._process_error(f"agy finished with status {status}")
                    )

                response = payload.get("response")
                if isinstance(response, str) and response and not chunks:
                    chunks.append(response)
                    yield response

                raw_usage = _extract_usage(payload)
                final_usage = (
                    self._usage_delta(raw_usage) if cumulative_usage else raw_usage
                )
                yield RuntimeResult(
                    text=response if isinstance(response, str) else "".join(chunks),
                    usage=final_usage,
                    runtime_session_id=self.session_id,
                    provider=self.provider,
                )
                return

            # Forward-compatible: future event names are ignored, just like agy stdin
            # protocol ignores unknown message kinds.
            log.debug("antigravity.stream_event_ignored", event=event_name or "unknown")

    def _usage_delta(self, usage: dict | None) -> dict | None:
        if usage is None:
            return None
        previous = self._last_usage
        self._last_usage = dict(usage)
        if previous is None:
            return usage

        delta: dict[str, Any] = {}
        for key, value in usage.items():
            old = previous.get(key)
            if isinstance(value, int) and isinstance(old, int):
                delta[key] = max(0, value - old)
            else:
                delta[key] = value
        return delta

    def _with_preamble(self, prompt: str) -> str:
        if self.system_preamble and not self._preamble_sent and not self.session_id:
            self._preamble_sent = True
            return f"{self.system_preamble}\n\n{prompt}"
        self._preamble_sent = True
        return prompt

    def _build_command(self, prompt: str | None, *, persistent: bool) -> list[str]:
        command = self.config.get("command") or "agy"
        cmd = _command_parts(command)

        for arg in self.config.get("args") or []:
            if isinstance(arg, str):
                cmd.append(arg)

        if self.model:
            cmd.extend(["--model", self.model])

        effort = self.config.get("effort")
        if isinstance(effort, str) and effort in {"low", "medium", "high"}:
            cmd.extend(["--effort", effort])

        timeout = self.config.get("print_timeout") or self.config.get("timeout")
        if isinstance(timeout, str) and timeout:
            cmd.extend(["--print-timeout", timeout])

        project = self.config.get("project")
        if isinstance(project, str) and project:
            cmd.extend(["--project", project])

        agent = self.config.get("agent")
        if isinstance(agent, str) and agent:
            cmd.extend(["--agent", agent])

        conversation = self.session_id or self.config.get("conversation")
        if isinstance(conversation, str) and conversation:
            cmd.extend(["--conversation", conversation])
        elif self.config.get("continue"):
            cmd.append("--continue")

        add_dirs = self.config.get("add_dirs") or self.config.get("add_dir") or []
        if isinstance(add_dirs, str):
            add_dirs = [add_dirs]
        for directory in add_dirs:
            if isinstance(directory, str) and directory:
                cmd.extend(["--add-dir", directory])
        if self.config.get("new_project"):
            cmd.append("--new-project")

        if self.config.get("dangerously_skip_permissions"):
            cmd.append("--dangerously-skip-permissions")
        if self.config.get("sandbox"):
            cmd.append("--sandbox")

        for key, value in (
            (self.config.get("options") or {}).items()
            if isinstance(self.config.get("options"), dict)
            else []
        ):
            flag = f"--{str(key).replace('_', '-')}"
            if isinstance(value, bool):
                if value:
                    cmd.append(flag)
            elif value is not None:
                cmd.extend([flag, str(value)])

        if persistent:
            cmd.extend(["--input-format", "stream-json", "--output-format", "stream-json"])
        else:
            cmd.extend(["--output-format", "stream-json", "--print", prompt or ""])
        return cmd

    def _process_error(self, fallback: str) -> str:
        tail = "\n".join(self._stderr_tail).strip()
        return tail or fallback

    def _version_command(self, executable: str) -> list[str]:
        command = _command_parts(self.config.get("command") or "agy")
        command[0] = executable
        return [*command, "--version"]


def build_antigravity_session(
    preset,
    cwd_override: str | None,
    session_id: str | None,
    request_headers: dict[str, str] | None = None,
):
    """ModelPreset から Antigravity runtime を構築する。

    `backend: cli` (既定) は `agy` の cached Google login を使うため Google AI
    Pro / Ultra subscription quota を維持する。`backend: sdk` は Gemini API key /
    Vertex 用の明示 opt-in で、subscription quota とは別経路。
    """
    backend = str((preset.antigravity or {}).get("backend") or "cli").lower()
    if backend == "sdk":
        from .antigravity_sdk import build_antigravity_sdk_session

        return build_antigravity_sdk_session(
            preset, cwd_override, session_id, request_headers
        )
    if backend != "cli":
        raise ValueError("antigravity.backend は 'cli' または 'sdk' を指定してください")

    from ..config import get_config

    cwd = os.path.expanduser(cwd_override) if cwd_override is not None else preset.cwd
    resolved_cwd = str(Path(cwd).expanduser())
    translated = translate_runtime_config(get_config(), preset, request_headers)

    config = apply_common_timeout(
        dict(preset.antigravity or {}), translated.timeout_seconds
    )
    if translated.effort is not None and "effort" not in config:
        if translated.effort in {"low", "medium", "high"}:
            config["effort"] = translated.effort
        else:
            log.warning(
                "antigravity.cli_effort_unsupported",
                effort=translated.effort,
                supported=["low", "medium", "high"],
            )

    native_plugin_paths = tuple(
        value
        for value in config.get("plugin_paths", [])
        if isinstance(value, str) and value
    )
    overlay = AntigravityWorkspaceOverlay(
        cwd=resolved_cwd,
        translated=translated,
        native_plugin_paths=native_plugin_paths,
    )
    try:
        overlay.prepare()
    except Exception:
        overlay.cleanup()
        raise

    if translated.unsupported_fields:
        log.warning(
            "antigravity.runtime_fields_unsupported",
            fields=list(translated.unsupported_fields),
        )

    return AntigravityRuntimeSession(
        model=preset.model,
        cwd=resolved_cwd,
        config=config,
        session_id=session_id or None,
        system_preamble=translated.instructions,
        overlay=overlay,
    )


async def _verify_cli_version(command: list[str]) -> None:
    """structured stream protocol を持つ `agy` だけを起動する。"""
    diagnostic = await probe_antigravity_cli(command)
    if diagnostic.error_code == "timeout":
        raise RuntimeError("agy --version が 5 秒以内に完了しませんでした") from None
    if not diagnostic.compatible:
        minimum = ".".join(str(part) for part in _MIN_CLI_VERSION)
        detected = (
            ".".join(str(part) for part in diagnostic.detected_version)
            if diagnostic.detected_version
            else "unknown"
        )
        raise RuntimeError(
            f"Antigravity CLI {minimum} 以上が必要です (検出: {detected})。"
            " `agy update` を実行してください"
        )


def _command_parts(command: object) -> list[str]:
    if isinstance(command, list) and all(isinstance(part, str) for part in command):
        return list(command)
    if isinstance(command, str):
        return shlex.split(command)
    return ["agy"]


def _resolve_timeout(config: dict[str, Any]) -> float:
    timeout = config.get("timeout")
    if isinstance(timeout, (int, float)) and timeout > 0:
        return float(timeout)
    if isinstance(timeout, str) and timeout:
        log.warning(
            "antigravity.timeout_config_is_string",
            value=timeout,
            hint="timeout は数値で指定してください。文字列は --print-timeout フラグとして扱われます",
        )
    return _DEFAULT_TIMEOUT_SECONDS


def _parse_json_text(text: str) -> dict[str, Any] | None:
    try:
        data = json.loads(text)
    except json.JSONDecodeError:
        return None
    return data if isinstance(data, dict) else None


def _extract_session_id(event: dict[str, Any]) -> str | None:
    for key in (
        "conversation",
        "conversation_id",
        "conversationId",
        "session_id",
        "sessionId",
        "thread_id",
        "run_id",
    ):
        value = event.get(key)
        if isinstance(value, str) and value:
            return value
    for key in ("init", "result", "step_update"):
        nested = event.get(key)
        if isinstance(nested, dict):
            found = _extract_session_id(nested)
            if found:
                return found
    return None


def _extract_text_delta(event: dict[str, Any]) -> str:
    for key in ("text_delta", "text", "response", "output", "message"):
        value = event.get(key)
        if isinstance(value, str):
            return value
    for key in ("step_update", "result", "content"):
        nested = event.get(key)
        if isinstance(nested, dict):
            found = _extract_text_delta(nested)
            if found:
                return found
    return ""


def _extract_usage(event: dict[str, Any]) -> dict | None:
    usage = event.get("usage") or event.get("stats")
    if isinstance(usage, dict):
        return usage
    result = event.get("result")
    if isinstance(result, dict):
        return _extract_usage(result)
    return None


def _runtime_event_from_step(step: dict[str, Any]) -> RuntimeEvent | None:
    step_type = str(step.get("step_type") or "").lower()
    if step_type not in {"tool", "checkpoint", "subagent"} and not step.get("subagent_info"):
        return None

    tool_info = step.get("tool_info")
    tool_name = step.get("tool_name")
    if not isinstance(tool_name, str) and isinstance(tool_info, dict):
        candidate = tool_info.get("name") or tool_info.get("tool_name") or tool_info.get("toolName")
        tool_name = candidate if isinstance(candidate, str) else None
    if not isinstance(tool_name, str):
        tool_name = None

    state = step.get("state")
    summary_parts = [part for part in (step_type, str(state) if state else None) if part]
    payload: dict[str, Any] = {}
    for key in ("step_index", "state", "duration_seconds"):
        value = step.get(key)
        if value is not None:
            payload[key] = value

    if isinstance(tool_info, dict):
        # Do not persist command lines, arguments, paths, or tool results into the
        # generic activity event: they may contain source code or credentials.
        for key in ("id", "status", "server_name", "serverName"):
            value = tool_info.get(key)
            if isinstance(value, (str, int, float, bool)):
                payload[f"tool_{key}"] = value

    subagent = step.get("subagent_info")
    if isinstance(subagent, dict):
        # Transcript / prompt payloads may contain user code or secrets. Only keep identifiers.
        for key in ("name", "agent_name", "status", "conversation_id"):
            value = subagent.get(key)
            if isinstance(value, (str, int, float, bool)):
                payload[f"subagent_{key}"] = value

    return RuntimeEvent(
        kind="tool" if step_type == "tool" else ("subagent" if subagent else step_type),
        tool_name=tool_name,
        summary=" ".join(summary_parts) or None,
        payload=payload or None,
    )
