"""Claude Agent SDK provider adapter。"""

from __future__ import annotations

import asyncio
import contextlib
from collections.abc import AsyncIterator
from dataclasses import dataclass

from claude_agent_sdk import AssistantMessage, ClaudeSDKClient, TextBlock

from .base import RuntimeResult


@dataclass(slots=True)
class ClaudeRuntimeSession:
    """ClaudeSDKClient を provider-aware session として包む薄い adapter。"""

    client: ClaudeSDKClient
    timeout_seconds: float | None = None
    provider: str = "claude"
    invalidated: bool = False

    async def disconnect(self) -> None:
        await self.client.disconnect()

    async def ask(self, prompt: str) -> RuntimeResult:
        """Claude SDK 応答を RuntimeResult に正規化して返す。"""
        chunks: list[str] = []
        usage: dict | None = None
        session_id: str | None = None
        async for item in self._stream(prompt, enforce_timeout=True):
            if isinstance(item, RuntimeResult):
                usage = item.usage
                session_id = item.runtime_session_id
                continue
            chunks.append(item)
        return RuntimeResult(
            text="".join(chunks),
            usage=usage,
            runtime_session_id=session_id,
            provider=self.provider,
        )

    async def stream(self, prompt: str) -> AsyncIterator[str | RuntimeResult]:
        """Claude SDK の message stream を runtime 共通形式へ変換する。

        SSE client の消費待ち中に timeout cancellation が caller task へ届くのを
        防ぐため、streaming 応答では idle timeout を適用しない。
        """
        async for item in self._stream(prompt, enforce_timeout=False):
            yield item

    async def _stream(
        self, prompt: str, *, enforce_timeout: bool
    ) -> AsyncIterator[str | RuntimeResult]:
        """Claude SDK の応答を変換し、非ストリーミング時だけ idle timeout を適用する。"""
        usage: dict | None = None
        session_id: str | None = None
        try:
            timeout_context = (
                asyncio.timeout(self.timeout_seconds)
                if enforce_timeout
                else contextlib.nullcontext()
            )
            async with timeout_context as timeout:
                await self.query(prompt)
                async for message in self.receive_response():
                    # CLI provider と同じく、timeout は総実行時間ではなく最後の
                    # 応答受信からの idle 時間とする。長時間でも進捗があれば継続する。
                    if enforce_timeout and self.timeout_seconds is not None:
                        timeout.reschedule(
                            asyncio.get_running_loop().time() + self.timeout_seconds
                        )
                    if isinstance(message, AssistantMessage):
                        if session_id is None:
                            session_id = getattr(message, "session_id", None)
                        for block in message.content:
                            if isinstance(block, TextBlock):
                                yield block.text
                    elif _is_result_message(message):
                        usage = _extract_usage(message)
        except TimeoutError:
            self.invalidated = True
            # 中断した SDK client を再利用すると未読 message が次ターンへ混ざり得るため、
            # ここで接続も閉じ、session cache 側が次回に再生成できる状態へする。
            with contextlib.suppress(Exception):
                await self.disconnect()
            raise RuntimeError(
                f"claude が {self.timeout_seconds:g} 秒間応答を返しませんでした (idle timeout)"
            ) from None
        yield RuntimeResult(
            text="",
            usage=usage,
            runtime_session_id=session_id,
            provider=self.provider,
        )

    async def query(self, prompt: str) -> None:
        await self.client.query(prompt)

    def receive_response(self):
        return self.client.receive_response()


def _is_result_message(message) -> bool:
    """ResultMessage 判定 (SDK バージョンに依存しすぎないよう duck typing)。"""
    return hasattr(message, "usage") and not isinstance(message, AssistantMessage)


def _extract_usage(message) -> dict | None:
    """ResultMessage.usage を dict 化する (None / dict / オブジェクトに対応)。"""
    usage = getattr(message, "usage", None)
    result: dict
    if isinstance(usage, dict):
        result = dict(usage)
    elif hasattr(usage, "model_dump"):
        result = usage.model_dump()
    elif hasattr(usage, "__dict__"):
        result = dict(usage.__dict__)
    else:
        result = {}

    # Claude SDK は料金を usage ではなく ResultMessage.total_cost_usd に持つ。
    # route 層の provider 共通 normalizer へ渡すため、ここで共通キーに正規化する。
    total_cost = getattr(message, "total_cost_usd", None)
    if isinstance(total_cost, (int, float)) and not isinstance(total_cost, bool):
        result["cost_usd"] = float(total_cost)
    return result or None
