"""Claude Agent SDK provider adapter。"""

from __future__ import annotations

import asyncio
import contextlib
import json
from collections.abc import AsyncIterator
from dataclasses import dataclass

from claude_agent_sdk import (
    AssistantMessage,
    ClaudeSDKClient,
    TextBlock,
    ToolResultBlock,
    ToolUseBlock,
    UserMessage,
)

from .base import (
    RuntimeEvent,
    RuntimeImageInput,
    RuntimePrompt,
    RuntimeResult,
    RuntimeTextInput,
    image_data_url_parts,
)

_SUMMARY_LIMIT = 500


@dataclass(slots=True)
class ClaudeRuntimeSession:
    """ClaudeSDKClient を provider-aware session として包む薄い adapter。"""

    client: ClaudeSDKClient
    timeout_seconds: float | None = None
    provider: str = "claude"
    invalidated: bool = False

    async def disconnect(self) -> None:
        await self.client.disconnect()

    async def ask(self, prompt: RuntimePrompt) -> RuntimeResult:
        """Claude SDK 応答を RuntimeResult に正規化して返す。"""
        chunks: list[str] = []
        usage: dict | None = None
        session_id: str | None = None
        async for item in self._stream(prompt, enforce_timeout=True):
            if isinstance(item, RuntimeResult):
                usage = item.usage
                session_id = item.runtime_session_id
                continue
            if isinstance(item, RuntimeEvent):
                continue
            chunks.append(item)
        return RuntimeResult(
            text="".join(chunks),
            usage=usage,
            runtime_session_id=session_id,
            provider=self.provider,
        )

    async def stream(self, prompt: RuntimePrompt) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        """Claude SDK の message stream を runtime 共通形式へ変換する。

        SSE client の消費待ち中に timeout cancellation が caller task へ届くのを
        防ぐため、streaming 応答では idle timeout を適用しない。
        """
        async for item in self._stream(prompt, enforce_timeout=False):
            yield item

    async def _stream(
        self, prompt: RuntimePrompt, *, enforce_timeout: bool
    ) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        """Claude SDK の応答を変換し、非ストリーミング時だけ idle timeout を適用する。"""
        usage: dict | None = None
        session_id: str | None = None
        turn = 1
        tool_names: dict[str, str] = {}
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
                        yield RuntimeEvent(
                            kind="turn",
                            summary=f"Assistant turn {turn}",
                            payload={"turn": turn},
                        )
                        turn += 1
                        if session_id is None:
                            session_id = getattr(message, "session_id", None)
                        for block in message.content:
                            if isinstance(block, TextBlock):
                                yield RuntimeEvent(
                                    kind="text",
                                    summary=_summarize(block.text),
                                    payload={"text": _truncate(block.text)},
                                )
                                yield block.text
                            elif isinstance(block, ToolUseBlock):
                                tool_names[block.id] = block.name
                                detail = _json_text(block.input)
                                yield RuntimeEvent(
                                    kind="tool_use",
                                    tool_name=block.name,
                                    summary=_summarize(detail),
                                    payload={
                                        "tool_use_id": block.id,
                                        "input": _truncate_value(block.input),
                                    },
                                )
                            elif isinstance(block, ToolResultBlock):
                                yield _tool_result_event(block, tool_names)
                    elif isinstance(message, UserMessage) and isinstance(message.content, list):
                        for block in message.content:
                            if not isinstance(block, ToolResultBlock):
                                continue
                            yield _tool_result_event(block, tool_names)
                    elif _is_result_message(message):
                        usage = _extract_usage(message)
                        if getattr(message, "is_error", False):
                            detail = getattr(message, "result", None) or "Claude runtime error"
                            yield RuntimeEvent(
                                kind="error",
                                summary=_summarize(str(detail)),
                                payload={"error": _truncate(str(detail))},
                            )
        except TimeoutError:
            self.invalidated = True
            # 中断した SDK client を再利用すると未読 message が次ターンへ混ざり得るため、
            # ここで接続も閉じ、session cache 側が次回に再生成できる状態へする。
            with contextlib.suppress(Exception):
                await self.disconnect()
            yield RuntimeEvent(
                kind="error",
                summary=f"idle timeout ({self.timeout_seconds:g}s)",
                payload={"timeout_seconds": self.timeout_seconds},
            )
            raise RuntimeError(
                f"claude が {self.timeout_seconds:g} 秒間応答を返しませんでした (idle timeout)"
            ) from None
        except Exception as exc:
            yield RuntimeEvent(
                kind="error",
                summary=_summarize(str(exc)),
                payload={"error": _truncate(str(exc))},
            )
            raise
        yield RuntimeResult(
            text="",
            usage=usage,
            runtime_session_id=session_id,
            provider=self.provider,
        )

    async def query(self, prompt: RuntimePrompt) -> None:
        """文字列または画像 content blocks を Claude SDK へ送る。"""
        await self.client.query(_claude_query_input(prompt))

    def receive_response(self):
        return self.client.receive_response()


def _claude_query_input(prompt: RuntimePrompt):
    """runtime 共通入力を Claude streaming input protocol へ変換する。"""
    if isinstance(prompt, str):
        return prompt

    async def _messages():
        content: list[dict[str, object]] = []
        for part in prompt:
            if isinstance(part, RuntimeTextInput):
                content.append({"type": "text", "text": part.text})
                continue
            assert isinstance(part, RuntimeImageInput)
            data_url = image_data_url_parts(part.url)
            source: dict[str, str]
            if data_url is None:
                source = {"type": "url", "url": part.url}
            else:
                media_type, data = data_url
                source = {
                    "type": "base64",
                    "media_type": media_type,
                    "data": data,
                }
            content.append({"type": "image", "source": source})
        yield {
            "type": "user",
            "session_id": "",
            "message": {"role": "user", "content": content},
            "parent_tool_use_id": None,
        }

    return _messages()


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


def _truncate(value: str) -> str:
    """イベントへ保存する文字列を上限内へ切り詰める。"""
    return value[:_SUMMARY_LIMIT]


def _summarize(value: str) -> str:
    """改行を空白へ畳み、人間可読の 1 行要約を作る。"""
    return _truncate(" ".join(value.split()))


def _json_text(value: object) -> str:
    """SDK の任意値を安定した要約用文字列へ変換する。"""
    if isinstance(value, str):
        return value
    return json.dumps(value, ensure_ascii=False, default=str)


def _truncate_value(value: object) -> object:
    """payload の詳細も DB の肥大を避けるため 500 文字へ制限する。"""
    if isinstance(value, str):
        return _truncate(value)
    return _truncate(_json_text(value))


def _tool_result_event(
    block: ToolResultBlock,
    tool_names: dict[str, str],
) -> RuntimeEvent:
    """tool use ID を名前へ対応付けた結果イベントを作る。"""
    tool_name = tool_names.pop(block.tool_use_id, None)
    detail = _json_text(block.content)
    status = "error" if block.is_error else "ok"
    return RuntimeEvent(
        kind="tool_result",
        tool_name=tool_name,
        summary=_summarize(f"{status}: {detail}"),
        payload={
            "tool_use_id": block.tool_use_id,
            "is_error": bool(block.is_error),
            "output": _truncate_value(block.content),
        },
    )
