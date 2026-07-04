"""ask_claude / stream_claude が usage 情報と claude_session_id を返すことを確認するテスト。"""

from unittest.mock import AsyncMock, MagicMock

import pytest
from claude_agent_sdk import AssistantMessage, TextBlock

from harness.runtime.base import RuntimeSession
from harness.runtime.claude import ClaudeRuntimeSession
from harness.session import ask_claude, stream_claude


class _FakeResultMessage:
    """ResultMessage の最小モック (usage 属性のみ持つ)。"""
    def __init__(self, usage):
        self.usage = usage


@pytest.mark.asyncio
async def test_ask_claude_returns_text_usage_and_session_id():
    """AssistantMessage.session_id があれば (text, usage, session_id) を返す。"""
    async def fake_receive():
        yield AssistantMessage(
            content=[TextBlock(text="お答え")],
            model="haiku",
            session_id="sess_abc123",
        )
        yield _FakeResultMessage({"input_tokens": 10, "output_tokens": 3})

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.receive_response = fake_receive
    runtime = ClaudeRuntimeSession(client=fake_client)

    assert isinstance(runtime, RuntimeSession)
    text, usage, session_id = await ask_claude(runtime, "hi")
    assert text == "お答え"
    assert usage == {"input_tokens": 10, "output_tokens": 3}
    assert session_id == "sess_abc123"


@pytest.mark.asyncio
async def test_ask_claude_returns_none_usage_and_none_session_id_when_missing():
    """ResultMessage / session_id がない場合、(text, None, None) を返す。"""
    async def fake_receive():
        yield AssistantMessage(content=[TextBlock(text="hi")], model="haiku")

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.receive_response = fake_receive
    runtime = ClaudeRuntimeSession(client=fake_client)

    text, usage, session_id = await ask_claude(runtime, "hi")
    assert text == "hi"
    assert usage is None
    assert session_id is None


@pytest.mark.asyncio
async def test_ask_claude_captures_first_session_id_only():
    """複数 AssistantMessage が来ても session_id は最初の値だけ採用する。"""
    async def fake_receive():
        yield AssistantMessage(content=[TextBlock(text="A")], model="haiku", session_id="sess_first")
        yield AssistantMessage(content=[TextBlock(text="B")], model="haiku", session_id="sess_second")

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.receive_response = fake_receive
    runtime = ClaudeRuntimeSession(client=fake_client)

    _, _, session_id = await ask_claude(runtime, "hi")
    assert session_id == "sess_first"


@pytest.mark.asyncio
async def test_stream_claude_yields_chunks_then_returns_usage_and_session_id():
    """stream_claude は文字列 chunk を yield しつつ最後に (None, usage, session_id) タプルを yield する。"""
    async def fake_receive():
        yield AssistantMessage(content=[TextBlock(text="お")], model="haiku", session_id="sess_xyz")
        yield AssistantMessage(content=[TextBlock(text="答え")], model="haiku", session_id="sess_xyz")
        yield _FakeResultMessage({"input_tokens": 5, "output_tokens": 2})

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.receive_response = fake_receive
    runtime = ClaudeRuntimeSession(client=fake_client)

    chunks = []
    final_usage = None
    final_session_id = None
    async for item in stream_claude(runtime, "hi"):
        if isinstance(item, tuple):
            _, final_usage, final_session_id = item
        else:
            chunks.append(item)
    assert chunks == ["お", "答え"]
    assert final_usage == {"input_tokens": 5, "output_tokens": 2}
    assert final_session_id == "sess_xyz"
