"""Antigravity CLI provider adapter。

Antigravity CLI (`agy`) は `--print` で headless 実行できるため、
subprocess 境界で harness の RuntimeSession として扱う。
"""

from __future__ import annotations

import asyncio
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


@dataclass(slots=True)
class AntigravityRuntimeSession:
    """`agy` headless 実行を harness の RuntimeSession として扱う。"""

    model: str | None
    cwd: str
    config: dict[str, Any] = field(default_factory=dict)
    session_id: str | None = None
    provider: str = "antigravity"

    async def disconnect(self) -> None:
        """CLI は呼び出しごとに終了するため、切断処理は不要。"""
        return None

    async def ask(self, prompt: str) -> RuntimeResult:
        """Antigravity CLI を非対話実行し、最終応答を返す。"""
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
        """Antigravity CLI の text / JSON 出力を OpenAI SSE chunk に変換する。"""
        cmd = self._build_command(prompt)
        executable = shutil.which(cmd[0])
        if executable is None:
            raise RuntimeError("agy CLI が見つかりません。PATH に agy を追加してください")
        cmd[0] = executable

        proc = await asyncio.create_subprocess_exec(
            *cmd,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
            cwd=self.cwd,
        )
        assert proc.stdout is not None
        assert proc.stderr is not None

        stdout = (await proc.stdout.read()).decode("utf-8", errors="replace").strip()
        stderr = (await proc.stderr.read()).decode("utf-8", errors="replace").strip()
        code = await proc.wait()
        if code != 0:
            raise RuntimeError(stderr or stdout or f"agy failed with exit code {code}")

        event = _parse_json_text(stdout)
        usage = _extract_usage(event) if event is not None else None
        session_id = _extract_session_id(event) if event is not None else None
        text = _extract_text_delta(event) if event is not None else stdout
        final_session_id = session_id or self.session_id or _configured_session_id(self.config)
        self.session_id = final_session_id

        if text:
            yield text
        else:
            log.warning("antigravity.no_text_output", session_id=final_session_id)
        yield RuntimeResult(
            text=text,
            usage=usage,
            runtime_session_id=final_session_id,
            provider=self.provider,
        )

    def _build_command(self, prompt: str) -> list[str]:
        command = self.config.get("command") or "agy"
        cmd = _command_parts(command)

        for arg in self.config.get("args") or []:
            if isinstance(arg, str):
                cmd.append(arg)

        if self.model:
            cmd.extend(["--model", self.model])

        timeout = self.config.get("print_timeout") or self.config.get("timeout")
        if isinstance(timeout, str) and timeout:
            cmd.extend(["--print-timeout", timeout])

        project = self.config.get("project")
        if isinstance(project, str) and project:
            cmd.extend(["--project", project])

        conversation = self.session_id or self.config.get("conversation")
        if isinstance(conversation, str) and conversation:
            cmd.extend(["--conversation", conversation])
        elif self.config.get("continue"):
            cmd.append("--continue")

        for directory in self.config.get("add_dirs") or self.config.get("add_dir") or []:
            if isinstance(directory, str) and directory:
                cmd.extend(["--add-dir", directory])

        if self.config.get("new_project"):
            cmd.append("--new-project")
        if self.config.get("dangerously_skip_permissions"):
            cmd.append("--dangerously-skip-permissions")
        if self.config.get("sandbox"):
            cmd.append("--sandbox")

        for key, value in (self.config.get("options") or {}).items() if isinstance(self.config.get("options"), dict) else []:
            flag = f"--{str(key).replace('_', '-')}"
            if isinstance(value, bool):
                if value:
                    cmd.append(flag)
            elif value is not None:
                cmd.extend([flag, str(value)])

        cmd.extend(["--print", prompt])
        return cmd


def build_antigravity_session(preset, cwd_override: str | None, session_id: str | None) -> AntigravityRuntimeSession:
    """ModelPreset から AntigravityRuntimeSession を構築する。"""
    cwd = os.path.expanduser(cwd_override) if cwd_override is not None else preset.cwd
    return AntigravityRuntimeSession(
        model=preset.model,
        cwd=str(Path(cwd).expanduser()),
        config=dict(preset.antigravity or {}),
        session_id=session_id or None,
    )


def _command_parts(command: object) -> list[str]:
    if isinstance(command, list) and all(isinstance(part, str) for part in command):
        return list(command)
    if isinstance(command, str):
        return shlex.split(command)
    return ["agy"]


def _configured_session_id(config: dict[str, Any]) -> str | None:
    conversation = config.get("conversation")
    return conversation if isinstance(conversation, str) and conversation else None


def _parse_json_text(text: str) -> dict[str, Any] | None:
    try:
        data = json.loads(text)
    except json.JSONDecodeError:
        return None
    return data if isinstance(data, dict) else None


def _extract_session_id(event: dict[str, Any]) -> str | None:
    for key in ("conversation", "conversation_id", "conversationId", "session_id", "sessionId", "thread_id", "run_id"):
        value = event.get(key)
        if isinstance(value, str) and value:
            return value
    return None


def _extract_text_delta(event: dict[str, Any]) -> str:
    for key in ("text", "result", "response", "output", "message"):
        value = event.get(key)
        if isinstance(value, str):
            return value

    content = event.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(
            item.get("text", "")
            for item in content
            if isinstance(item, dict) and isinstance(item.get("text"), str)
        )
    return ""


def _extract_usage(event: dict[str, Any]) -> dict | None:
    usage = event.get("usage") or event.get("stats")
    if isinstance(usage, dict):
        return usage
    return None
