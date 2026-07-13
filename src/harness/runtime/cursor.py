"""Cursor Agent CLI provider adapter。

Cursor は headless 実行用の `cursor-agent` CLI を提供しているため、
Codex provider と同じく subprocess 境界で harness の RuntimeSession に包む。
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

_DEFAULT_TIMEOUT_SECONDS = 600.0  # timeout 未指定時のデフォルト (CLI が認証待ち等でハングした場合の上限)


@dataclass(slots=True)
class CursorRuntimeSession:
    """`cursor-agent` headless 実行を harness の RuntimeSession として扱う。"""

    model: str | None
    cwd: str
    config: dict[str, Any] = field(default_factory=dict)
    session_id: str | None = None
    provider: str = "cursor"
    # provider 非依存の prompt_file_refs から解決した本文。cursor-agent には
    # system prompt フラグが無いため、新規会話の初回ターンにだけ前置する
    # (resume 時は CLI 側が会話状態を保持しているため前置しない)。
    system_preamble: str | None = None

    async def disconnect(self) -> None:
        """CLI は呼び出しごとに終了するため、切断処理は不要。"""
        return None

    async def ask(self, prompt: str) -> RuntimeResult:
        """Cursor Agent を非対話実行し、最終応答を返す。"""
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
        """Cursor Agent の JSON / JSONL / text 出力を OpenAI SSE chunk に変換する。"""
        # 新規会話 (session_id 未確定) の初回ターンにだけ前置する。resume 済みの
        # 会話へ毎ターン前置すると同じ instructions が繰り返し注入されてしまう。
        if self.system_preamble and self.session_id is None:
            prompt = f"{self.system_preamble}\n\n{prompt}"
        cmd = self._build_command(prompt)
        executable = shutil.which(cmd[0])
        if executable is None:
            raise RuntimeError("cursor-agent CLI が見つかりません。PATH に cursor-agent を追加してください")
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
                    raise RuntimeError(stderr or f"cursor-agent failed with exit code {code}")

                self.session_id = session_id
                if not full_text:
                    log.warning("cursor.no_text_events", session_id=session_id)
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
        command = self.config.get("command") or "cursor-agent"
        cmd = _command_parts(command)

        for arg in self.config.get("args") or []:
            if isinstance(arg, str):
                cmd.append(arg)

        if self.model:
            cmd.extend(["--model", self.model])

        output_format = self.config.get("output_format") or "stream-json"
        if isinstance(output_format, str) and output_format:
            cmd.extend(["--output-format", output_format])

        if self.config.get("stream_partial_output"):
            cmd.append("--stream-partial-output")

        cmd.extend(["--workspace", self.cwd])

        if self.config.get("force"):
            cmd.append("--force")

        if self.session_id:
            resume_flag = self.config.get("resume_flag") or "--resume"
            if isinstance(resume_flag, str) and resume_flag:
                cmd.extend([resume_flag, self.session_id])

        for key, value in (self.config.get("options") or {}).items() if isinstance(self.config.get("options"), dict) else []:
            flag = f"--{str(key).replace('_', '-')}"
            if isinstance(value, bool):
                if value:
                    cmd.append(flag)
            elif value is not None:
                cmd.extend([flag, str(value)])

        cmd.extend(["-p", prompt])
        return cmd


def build_cursor_session(preset, cwd_override: str | None, session_id: str | None) -> CursorRuntimeSession:
    """ModelPreset から CursorRuntimeSession を構築する。

    prompt_file_refs は初回ターン前置用の system_preamble に解決する。cursor-agent には
    MCP 起動フラグが無いため、mcp_refs / mcp_servers が設定されていても注入せず、
    設定ミスに気づけるよう warning ログのみ出す (preset を壊さないよう ValueError にはしない)。
    """
    from ..config import get_config, resolve_prompt_texts  # 循環 import 回避のため関数内 import

    cwd = os.path.expanduser(cwd_override) if cwd_override is not None else preset.cwd
    cfg = get_config()
    texts = resolve_prompt_texts(cfg.resolve_prompt_files(preset))

    if preset.mcp_refs or preset.mcp_servers:
        log.warning(
            "cursor.mcp_refs_unsupported",
            mcp_refs=preset.mcp_refs,
            mcp_servers=list(preset.mcp_servers.keys()),
        )

    return CursorRuntimeSession(
        model=preset.model,
        cwd=str(Path(cwd).expanduser()),
        config=dict(preset.cursor or {}),
        session_id=session_id or None,
        system_preamble="\n".join(texts) or None,
    )


def _command_parts(command: object) -> list[str]:
    if isinstance(command, list) and all(isinstance(part, str) for part in command):
        return list(command)
    if isinstance(command, str):
        return shlex.split(command)
    return ["cursor-agent"]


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
        log.debug("cursor.json_parse.skipped", line=line[:200])
        return None
    return data if isinstance(data, dict) else None


def _is_error_event(event: dict[str, Any]) -> bool:
    typ = str(event.get("type") or event.get("status") or "").lower()
    return typ in {"error", "failed", "turn.failed"} or bool(event.get("error") and typ != "warning")


def _extract_session_id(event: dict[str, Any]) -> str | None:
    for key in ("session_id", "chat_id", "conversation_id", "thread_id", "run_id"):
        value = event.get(key)
        if isinstance(value, str) and value:
            return value
    value = event.get("id")
    typ = str(event.get("type", ""))
    if isinstance(value, str) and value and any(marker in typ for marker in ("session", "chat", "thread", "run")):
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
        content = message.get("content")
        if isinstance(content, str):
            return content
        if isinstance(content, list):
            return "".join(
                item.get("text", "")
                for item in content
                if isinstance(item, dict) and isinstance(item.get("text"), str)
            )

    item = event.get("item")
    if isinstance(item, dict):
        nested = _extract_text_delta(item)
        if nested:
            return nested

    choices = event.get("choices")
    if isinstance(choices, list):
        parts: list[str] = []
        for choice in choices:
            if not isinstance(choice, dict):
                continue
            delta = choice.get("delta")
            if isinstance(delta, dict) and isinstance(delta.get("content"), str):
                parts.append(delta["content"])
            elif isinstance(choice.get("text"), str):
                parts.append(choice["text"])
        return "".join(parts)

    return ""


def _extract_usage(event: dict[str, Any]) -> dict | None:
    usage = event.get("usage")
    if isinstance(usage, dict):
        return usage
    return None
