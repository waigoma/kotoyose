"""Antigravity CLI provider adapter。

Antigravity CLI (`agy`) は `--print` で headless 実行できるため、
subprocess 境界で harness の RuntimeSession として扱う。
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
_STDOUT_CHUNK_SIZE = 65536  # idle timeout を効かせるため全読みではなくチャンク単位で読む


@dataclass(slots=True)
class AntigravityRuntimeSession:
    """`agy` headless 実行を harness の RuntimeSession として扱う。"""

    model: str | None
    cwd: str
    config: dict[str, Any] = field(default_factory=dict)
    session_id: str | None = None
    provider: str = "antigravity"
    # provider 非依存の prompt_file_refs から解決した本文。agy には system prompt
    # フラグが無いため、新規会話の初回ターンにだけ前置する (resume 系はどれか
    # 1 つでも設定されていれば継続会話とみなし前置しない)。
    system_preamble: str | None = None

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
        # 新規会話 (session_id / conversation config / continue のいずれも未設定) の
        # 初回ターンにだけ前置する。継続会話へ毎ターン前置すると同じ instructions が
        # 繰り返し注入されてしまう。
        is_new_conversation = (
            self.session_id is None
            and _configured_session_id(self.config) is None
            and not self.config.get("continue")
        )
        if self.system_preamble and is_new_conversation:
            prompt = f"{self.system_preamble}\n\n{prompt}"
        cmd = self._build_command(prompt)
        executable = shutil.which(cmd[0])
        if executable is None:
            raise RuntimeError("agy CLI が見つかりません。PATH に agy を追加してください")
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
                # (デッドロック)。そのため stdout の全読みと並行して排水する。
                stderr_task = asyncio.create_task(proc.stderr.read())

                # 他 provider と同じく idle timeout の対象にするため、全読み
                # ではなくチャンク単位で読み、受信の都度 idle timeout の期限を
                # 延長する。壁時計のハードキャップだと 10 分を超える健全な
                # 長時間実行まで殺してしまうため、「最後の出力から timeout 秒」
                # の意味論にしている。
                stdout_chunks: list[bytes] = []
                while True:
                    chunk = await proc.stdout.read(_STDOUT_CHUNK_SIZE)
                    if not chunk:
                        break
                    _timeout_cm.reschedule(asyncio.get_running_loop().time() + timeout)
                    stdout_chunks.append(chunk)
                stdout = b"".join(stdout_chunks).decode("utf-8", errors="replace").strip()

                stderr = (await stderr_task).decode("utf-8", errors="replace").strip()
                code = await proc.wait()
                if code != 0:
                    raise RuntimeError(stderr or stdout or f"agy failed with exit code {code}")

                event = _parse_json_text(stdout)
                usage = _extract_usage(event) if event is not None else None
                session_id = _extract_session_id(event) if event is not None else None
                text = _extract_text_delta(event) if event is not None else stdout
                final_session_id = (
                    session_id or self.session_id or _configured_session_id(self.config)
                )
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
        command = self.config.get("command") or "agy"
        cmd = _command_parts(command)

        for arg in self.config.get("args") or []:
            if isinstance(arg, str):
                cmd.append(arg)

        if self.model:
            cmd.extend(["--model", self.model])

        # NOTE: ここでの timeout は agy 自体の --print-timeout 引数 (例: "5m0s") に
        # 渡す文字列で、stream() 側の harness watchdog timeout (秒数, float/int) とは
        # 別物。型が異なるため _resolve_timeout() 側の数値チェックとは衝突しない。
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


def build_antigravity_session(
    preset,
    cwd_override: str | None,
    session_id: str | None,
    request_headers: dict[str, str] | None = None,
) -> AntigravityRuntimeSession:
    """ModelPreset から AntigravityRuntimeSession を構築する。

    prompt_file_refs は初回ターン前置用の system_preamble に解決する。agy には
    MCP 起動フラグが無いため、mcp_refs / mcp_servers が設定されていても注入せず、
    設定ミスに気づけるよう warning ログのみ出す (preset を壊さないよう ValueError にはしない)。
    """
    from ..config import get_config  # 循環 import 回避のため関数内 import

    cwd = os.path.expanduser(cwd_override) if cwd_override is not None else preset.cwd
    cfg = get_config()
    translated = translate_runtime_config(cfg, preset, request_headers)

    if (
        translated.mcp_servers
        or translated.plugin_paths
        or translated.skills
        or translated.agents
        or translated.unsupported_fields
    ):
        log.warning(
            "antigravity.runtime_resources_unsupported",
            mcp_servers=list(translated.mcp_servers),
            plugins=list(translated.plugin_paths),
            skills=[skill.name for skill in translated.skills],
            agents=list(translated.agents),
            fields=list(translated.unsupported_fields),
        )

    return AntigravityRuntimeSession(
        model=preset.model,
        cwd=str(Path(cwd).expanduser()),
        config=apply_common_timeout(
            dict(preset.antigravity or {}), translated.timeout_seconds
        ),
        session_id=session_id or None,
        system_preamble=translated.instructions,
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


def _resolve_timeout(config: dict[str, Any]) -> float:
    """config の timeout (秒) を取得する。未指定/不正な型は default にフォールバックする。"""
    timeout = config.get("timeout")
    if isinstance(timeout, (int, float)) and timeout > 0:
        return float(timeout)
    if isinstance(timeout, str) and timeout:
        # antigravity は timeout を --print-timeout (agy 自体の CLI 引数) の
        # フォールバックとしても使うため、文字列を渡すと harness の idle
        # timeout watchdog へは無警告で default (600 秒) にフォールバックして
        # しまい、設定ミスに気づきにくい。明示的に warning を出す。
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
