"""Claude Agent SDK provider adapter。"""

from __future__ import annotations

from collections.abc import AsyncIterator
from dataclasses import dataclass

from claude_agent_sdk import AssistantMessage, ClaudeSDKClient, TextBlock

from .base import RuntimeResult


@dataclass(slots=True)
class ClaudeRuntimeSession:
    """ClaudeSDKClient を provider-aware session として包む薄い adapter。"""

    client: ClaudeSDKClient
    provider: str = "claude"

    async def disconnect(self) -> None:
        await self.client.disconnect()

    async def ask(self, prompt: str) -> RuntimeResult:
        """Claude SDK 応答を RuntimeResult に正規化して返す。"""
        chunks: list[str] = []
        usage: dict | None = None
        session_id: str | None = None
        async for item in self.stream(prompt):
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
        """Claude SDK の message stream を runtime 共通形式へ変換する。"""
        await self.query(prompt)
        usage: dict | None = None
        session_id: str | None = None
        async for message in self.receive_response():
            if isinstance(message, AssistantMessage):
                if session_id is None:
                    session_id = getattr(message, "session_id", None)
                for block in message.content:
                    if isinstance(block, TextBlock):
                        yield block.text
            elif _is_result_message(message):
                usage = _extract_usage(message)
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
    if usage is None:
        return None
    if isinstance(usage, dict):
        return usage
    if hasattr(usage, "model_dump"):
        return usage.model_dump()
    if hasattr(usage, "__dict__"):
        return dict(usage.__dict__)
    return None
