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

from ..logging_setup import log
from .base import RuntimeResult
from .translation import apply_common_timeout, translate_runtime_config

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

    async def ask(self, prompt: str) -> RuntimeResult:
        """Gemini CLI を非対話実行し、最終応答を返す。"""
        chunks: list[str] = []
        final_session_id: str | None = self.session_id
        final_usage: dict | None = None
        async for item in self.stream(prompt):
            if isinstance(item, RuntimeResult):
                final_session_id = item.runtime_session_id
                final_usage = item.usage
                continue
            chunks.append(item)
        return RuntimeResult(
            text="".join(chunks),
            usage=final_usage,
            runtime_session_id=final_session_id,
            provider=self.provider,
        )

    async def stream(self, prompt: str) -> AsyncIterator[str | RuntimeResult]:
        """Gemini CLI の JSON / JSONL / text 出力を OpenAI SSE chunk に変換する。"""
        if self.system_preamble and self.session_id is None and not self.config.get("session_id"):
            prompt = f"{self.system_preamble}\n\n{prompt}"
        cmd = self._build_command(prompt)
        executable = shutil.which(cmd[0])
        if executable is None:
            raise RuntimeError("gemini CLI が見つかりません。PATH に gemini を追加してください")
        cmd[0] = executable

        timeout = _resolve_timeout(self.config)
        # proc / stderr_task は timeout 到達前に生成されないケースもあるため、
        # finally での後始末に備えて try の外側で None 初期化しておく。
        proc: asyncio.subprocess.Process | None = None
        stderr_task: asyncio.Task[bytes] | None = None
        try:
            async with asyncio.timeout(timeout) as _timeout_cm:
                proc = await asyncio.create_subprocess_exec(
                    *cmd,
                    stdout=asyncio.subprocess.PIPE,
                    stderr=asyncio.subprocess.PIPE,
                    cwd=self.cwd,
                )
                assert proc.stdout is not None
                assert proc.stderr is not None
                # stdout を読み切ってから stderr を読むと、CLI が stderr を
                # 大量出力した際にパイプが埋まって子プロセスがブロックする
                # (デッドロック)。そのため stdout ループと並行して排水する。
                stderr_task = asyncio.create_task(proc.stderr.read())

                full_text: list[str] = []
                session_id = self.session_id
                usage: dict | None = None
                async for raw in proc.stdout:
                    # 出力を受信するたびに idle timeout の期限を延長する。
                    # 壁時計のハードキャップだと 10 分を超える健全な長時間
                    # ストリームまで殺してしまうため、「最後の出力から
                    # timeout 秒」の意味論にしている。
                    _timeout_cm.reschedule(asyncio.get_running_loop().time() + timeout)
                    line = raw.decode("utf-8", errors="replace").strip()
                    if not line:
                        continue

                    event = _parse_json_line(line)
                    if event is None:
                        delta = line
                    else:
                        if _is_error_event(event):
                            raise RuntimeError(str(event.get("error") or event))
                        session_id = _extract_session_id(event) or session_id
                        usage = _extract_usage(event) or usage
                        delta = _extract_text_delta(event)

                    if delta:
                        full_text.append(delta)
                        yield delta

                stderr = (await stderr_task).decode("utf-8", errors="replace").strip()
                code = await proc.wait()
                if code != 0:
                    raise RuntimeError(stderr or f"gemini failed with exit code {code}")

                self.session_id = session_id
                if not full_text:
                    log.warning("gemini.no_text_events", session_id=session_id)
                yield RuntimeResult(
                    text="".join(full_text),
                    usage=usage,
                    runtime_session_id=session_id,
                    provider=self.provider,
                )
        except TimeoutError:
            raise RuntimeError(
                f"{self.provider} が {timeout:g} 秒間出力を返しませんでした (idle timeout)"
            ) from None
        finally:
            # generator の中断 (GeneratorExit) / キャンセル / 例外のどの経路でも
            # 子プロセスを孤児化させない。
            if proc is not None and proc.returncode is None:
                with contextlib.suppress(ProcessLookupError):
                    proc.kill()
            if stderr_task is not None and not stderr_task.done():
                stderr_task.cancel()
                with contextlib.suppress(asyncio.CancelledError):
                    await stderr_task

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
    if isinstance(timeout, (int, float)) and timeout > 0:
        return float(timeout)
    return _DEFAULT_TIMEOUT_SECONDS


def _parse_json_line(line: str) -> dict[str, Any] | None:
    try:
        data = json.loads(line)
    except json.JSONDecodeError:
        log.debug("gemini.json_parse.skipped", line=line[:200])
        return None
    return data if isinstance(data, dict) else None


def _is_error_event(event: dict[str, Any]) -> bool:
    typ = str(event.get("type") or event.get("status") or "").lower()
    return typ in {"error", "failed", "turn.failed"} or bool(event.get("error") and typ != "warning")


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
    for key in ("delta", "text", "result", "response", "output"):
        value = event.get(key)
        if isinstance(value, str):
            return value

    message = event.get("message")
    if isinstance(message, str):
        return message
    if isinstance(message, dict):
        nested = _extract_text_delta(message)
        if nested:
            return nested

    content = event.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(
            item.get("text", "")
            for item in content
            if isinstance(item, dict) and isinstance(item.get("text"), str)
        )

    parts = event.get("parts")
    if isinstance(parts, list):
        return "".join(
            item.get("text", "")
            for item in parts
            if isinstance(item, dict) and isinstance(item.get("text"), str)
        )

    candidates = event.get("candidates")
    if isinstance(candidates, list):
        parts: list[str] = []
        for candidate in candidates:
            if not isinstance(candidate, dict):
                continue
            content = candidate.get("content")
            if isinstance(content, dict):
                candidate_text = _extract_text_delta(content)
                if candidate_text:
                    parts.append(candidate_text)
            elif isinstance(candidate.get("text"), str):
                parts.append(candidate["text"])
        return "".join(parts)

    item = event.get("item")
    if isinstance(item, dict):
        nested = _extract_text_delta(item)
        if nested:
            return nested

    return ""


def _extract_usage(event: dict[str, Any]) -> dict | None:
    usage = event.get("usage") or event.get("usageMetadata") or event.get("stats")
    if isinstance(usage, dict):
        return usage
    return None
