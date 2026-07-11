"""ask_claude / stream_claude が usage 情報と claude_session_id を返すことを確認するテスト。"""

import asyncio
from unittest.mock import AsyncMock, MagicMock

import pytest
from claude_agent_sdk import AssistantMessage, TextBlock

from harness.runtime.base import RuntimeSession
from harness.runtime.claude import ClaudeRuntimeSession
from harness.session import ask_claude, stream_claude


class _FakeResultMessage:
    """ResultMessage の最小モック (usage 属性のみ持つ)。"""
    def __init__(self, usage, total_cost_usd=None):
        self.usage = usage
        self.total_cost_usd = total_cost_usd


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


@pytest.mark.asyncio
async def test_ask_claude_includes_sdk_total_cost_in_usage():
    """Claude SDK の total_cost_usd を OpenAI 互換 response 用に渡す。"""
    async def fake_receive():
        yield _FakeResultMessage({"input_tokens": 5, "output_tokens": 2}, total_cost_usd=0.0123)

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.receive_response = fake_receive

    _, usage, _ = await ask_claude(ClaudeRuntimeSession(client=fake_client), "hi")

    assert usage == {"input_tokens": 5, "output_tokens": 2, "cost_usd": 0.0123}


@pytest.mark.asyncio
async def test_claude_idle_timeout_is_extended_by_each_message():
    """継続して message を受信する Claude 応答は idle timeout を超過しない。"""
    async def fake_receive():
        for text in ("A", "B", "C"):
            await asyncio.sleep(0.01)
            yield AssistantMessage(content=[TextBlock(text=text)], model="haiku")

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.receive_response = fake_receive

    result = await ClaudeRuntimeSession(client=fake_client, timeout_seconds=0.02).ask("hi")

    assert result.text == "ABC"


@pytest.mark.asyncio
async def test_claude_idle_timeout_invalidates_and_disconnects_client():
    """無応答 timeout の client は次ターンで再利用できないよう無効化する。"""
    async def fake_receive():
        await asyncio.sleep(0.05)
        if False:
            yield None

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.disconnect = AsyncMock()
    fake_client.receive_response = fake_receive
    runtime = ClaudeRuntimeSession(client=fake_client, timeout_seconds=0.01)

    with pytest.raises(RuntimeError, match="idle timeout"):
        await runtime.ask("hi")

    assert runtime.invalidated is True
    fake_client.disconnect.assert_awaited_once()


@pytest.mark.asyncio
async def test_claude_stream_does_not_timeout_while_sse_client_is_slow():
    """SSE consumer の送信待ちは Claude の idle timeout として扱わない。"""
    async def fake_receive():
        yield AssistantMessage(content=[TextBlock(text="A")], model="haiku")
        yield AssistantMessage(content=[TextBlock(text="B")], model="haiku")

    fake_client = MagicMock()
    fake_client.query = AsyncMock()
    fake_client.disconnect = AsyncMock()
    fake_client.receive_response = fake_receive
    runtime = ClaudeRuntimeSession(client=fake_client, timeout_seconds=0.01)
    response = runtime.stream("hi")

    assert await anext(response) == "A"
    await asyncio.sleep(0.02)
    assert await anext(response) == "B"
    assert runtime.invalidated is False
    fake_client.disconnect.assert_not_awaited()
