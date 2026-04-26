"""ask_claude / stream_claude が usage 情報を返すことを確認するテスト。"""

from unittest.mock import AsyncMock, MagicMock

import pytest
from claude_agent_sdk import AssistantMessage, TextBlock

from harness.session import ask_claude, stream_claude


class _FakeResultMessage:
    """ResultMessage の最小モック (usage 属性のみ持つ)。"""
    def __init__(self, usage):
        self.usage = usage


@pytest.mark.asyncio
async def test_ask_claude_returns_text_and_usage():
    """ResultMessage.usage が取れる場合、(text, usage) を返す。"""
    async def fake_receive():
        yield AssistantMessage(content=[TextBlock(text="お答え")], model="haiku")
        yield _FakeResultMessage({"input_tokens": 10, "output_tokens": 3})

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.receive_response = fake_receive

    text, usage = await ask_claude(fake_client, "hi")
    assert text == "お答え"
    assert usage == {"input_tokens": 10, "output_tokens": 3}


@pytest.mark.asyncio
async def test_ask_claude_returns_none_usage_when_missing():
    """ResultMessage がない場合、(text, None) を返す。"""
    async def fake_receive():
        yield AssistantMessage(content=[TextBlock(text="hi")], model="haiku")

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.receive_response = fake_receive

    text, usage = await ask_claude(fake_client, "hi")
    assert text == "hi"
    assert usage is None


@pytest.mark.asyncio
async def test_stream_claude_yields_chunks_then_returns_usage():
    """stream_claude は文字列 chunk を yield しつつ最後に (None, usage_dict_or_None) タプルを yield する。"""
    async def fake_receive():
        yield AssistantMessage(content=[TextBlock(text="お")], model="haiku")
        yield AssistantMessage(content=[TextBlock(text="答え")], model="haiku")
        yield _FakeResultMessage({"input_tokens": 5, "output_tokens": 2})

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.receive_response = fake_receive

    chunks = []
    final_usage = None
    async for item in stream_claude(fake_client, "hi"):
        if isinstance(item, tuple):
            _, final_usage = item
        else:
            chunks.append(item)
    assert chunks == ["お", "答え"]
    assert final_usage == {"input_tokens": 5, "output_tokens": 2}
