"""Codex CLI provider adapter。

初期 PoC は Python 依存を増やさず、ローカルの `codex exec --json` を
subprocess として呼ぶ。CLI の JSONL event 形式はバージョン差があり得るため、
テキスト抽出は複数形を許容する。
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import os
import shutil
from collections.abc import AsyncIterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from ..logging_setup import log
from .base import RuntimeResult

_DEFAULT_TIMEOUT_SECONDS = 600.0  # timeout 未指定時のデフォルト (CLI が認証待ち等でハングした場合の上限)


@dataclass(slots=True)
class CodexRuntimeSession:
    """`codex exec` 1 セッションを harness の RuntimeSession として扱う。"""

    model: str | None
    cwd: str
    config: dict[str, Any] = field(default_factory=dict)
    session_id: str | None = None
    provider: str = "codex"

    async def disconnect(self) -> None:
        """CLI は呼び出しごとに終了するため、切断処理は不要。"""
        return None

    async def ask(self, prompt: str) -> RuntimeResult:
        """Codex を非対話実行し、最終応答を返す。"""
        chunks: list[str] = []
        final_session_id: str | None = self.session_id
        async for item in self.stream(prompt):
            if isinstance(item, RuntimeResult):
                final_session_id = item.runtime_session_id
                continue
            chunks.append(item)
        return RuntimeResult(
            text="".join(chunks),
            usage=None,
            runtime_session_id=final_session_id,
            provider=self.provider,
        )

    async def stream(self, prompt: str) -> AsyncIterator[str | RuntimeResult]:
        """Codex JSONL events を OpenAI SSE 用のテキスト chunk に変換する。"""
        cmd = self._build_command()
        executable = shutil.which(cmd[0])
        if executable is None:
            raise RuntimeError("codex CLI が見つかりません。PATH に codex を追加してください")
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
                    stdin=asyncio.subprocess.PIPE,
                    stdout=asyncio.subprocess.PIPE,
                    stderr=asyncio.subprocess.PIPE,
                    cwd=self.cwd,
                )
                assert proc.stdin is not None
                assert proc.stdout is not None
                assert proc.stderr is not None
                # stdout を読み切ってから stderr を読むと、CLI が stderr を
                # 大量出力した際にパイプが埋まって子プロセスがブロックする
                # (デッドロック)。そのため stdout ループと並行して排水する。
                stderr_task = asyncio.create_task(proc.stderr.read())

                proc.stdin.write(prompt.encode("utf-8"))
                await proc.stdin.drain()
                proc.stdin.close()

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
                        continue
                    if event.get("type") == "turn.failed":
                        raise RuntimeError(str(event.get("error") or event))
                    if event.get("type") == "item.completed":
                        item = event.get("item")
                        if isinstance(item, dict) and item.get("type") == "error":
                            log.warning("codex.item.error", error=item)
                    session_id = _extract_session_id(event) or session_id
                    usage = _extract_usage(event) or usage
                    delta = _extract_text_delta(event)
                    if delta:
                        full_text.append(delta)
                        yield delta

                stderr = (await stderr_task).decode("utf-8", errors="replace").strip()
                code = await proc.wait()
                if code != 0:
                    raise RuntimeError(stderr or f"codex exec failed with exit code {code}")

                self.session_id = session_id
                if not full_text:
                    log.warning("codex.no_text_events", session_id=session_id)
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

    def _build_command(self) -> list[str]:
        cmd = ["codex", "exec"]
        if self.model:
            cmd.extend(["--model", self.model])

        sandbox = self.config.get("sandbox")
        if isinstance(sandbox, str) and sandbox:
            cmd.extend(["--sandbox", sandbox])

        profile = self.config.get("profile")
        if isinstance(profile, str) and profile:
            cmd.extend(["--profile", profile])

        for key, value in (self.config.get("config") or {}).items() if isinstance(self.config.get("config"), dict) else []:
            cmd.extend(["--config", f"{key}={_tomlish_value(value)}"])

        if self.config.get("skip_git_repo_check"):
            cmd.append("--skip-git-repo-check")
        if self.config.get("ignore_user_config"):
            cmd.append("--ignore-user-config")
        if self.config.get("ignore_rules"):
            cmd.append("--ignore-rules")
        if self.config.get("dangerously_bypass_approvals_and_sandbox"):
            cmd.append("--dangerously-bypass-approvals-and-sandbox")

        cmd.extend(["--cd", self.cwd, "--json"])
        if self.session_id:
            cmd.extend(["resume", self.session_id, "-"])
        else:
            cmd.append("-")
        return cmd


def build_codex_session(preset, cwd_override: str | None, session_id: str | None) -> CodexRuntimeSession:
    """ModelPreset から CodexRuntimeSession を構築する。"""
    cwd = os.path.expanduser(cwd_override) if cwd_override is not None else preset.cwd
    return CodexRuntimeSession(
        model=preset.model,
        cwd=str(Path(cwd).expanduser()),
        config=dict(preset.codex or {}),
        session_id=session_id or None,
    )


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
        log.debug("codex.json_parse.skipped", line=line[:200])
        return None
    return data if isinstance(data, dict) else None


def _extract_session_id(event: dict[str, Any]) -> str | None:
    thread_id = event.get("thread_id")
    if isinstance(thread_id, str) and thread_id:
        return thread_id
    for key in ("session_id", "conversation_id", "thread_id", "id"):
        value = event.get(key)
        if isinstance(value, str) and value:
            typ = str(event.get("type", ""))
            if key != "id" or "session" in typ or "thread" in typ:
                return value
    return None


def _extract_text_delta(event: dict[str, Any]) -> str:
    item = event.get("item")
    if isinstance(item, dict):
        if item.get("type") == "agent_message" and isinstance(item.get("text"), str):
            return item["text"]
        nested = _extract_text_delta(item)
        if nested:
            return nested

    for key in ("delta", "text", "content"):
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
            parts = [
                item.get("text", "")
                for item in content
                if isinstance(item, dict) and isinstance(item.get("text"), str)
            ]
            return "".join(parts)

    return ""


def _extract_usage(event: dict[str, Any]) -> dict | None:
    usage = event.get("usage")
    if isinstance(usage, dict):
        return usage
    return None


def _tomlish_value(value: Any) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return str(value)
    return json.dumps(value, ensure_ascii=False)
