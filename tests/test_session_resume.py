"""SDK resume の正しい注入を検証するテスト。

2026-05-04 に発覚した silent failure バグの再発防止:
- ClaudeAgentOptions は Pydantic ではなく dataclass のため `model_copy` は使えない
- 過去の実装は try/except で AttributeError を握り潰し resume なしで起動していた
- 結果: harness.service の再起動を跨ぐと毎回新規 SDK セッションが作られていた
"""

from unittest.mock import AsyncMock, MagicMock, patch

import pytest

import harness.session as session_module
from harness.session import get_or_create_client


@pytest.fixture(autouse=True)
def reset_session_state():
    session_module.sessions.clear()
    session_module.session_last_used.clear()
    yield
    session_module.sessions.clear()
    session_module.session_last_used.clear()


@pytest.mark.asyncio
async def test_get_or_create_client_passes_resume_option_when_session_exists():
    """DB に既存 session_id があれば、SDK クライアントに resume が注入される。"""
    captured_options = []

    def fake_sdk_client_ctor(options=None):
        captured_options.append(options)
        c = MagicMock()
        c.connect = AsyncMock()
        return c

    with (
        patch("harness.session.lookup_session", new=AsyncMock(return_value="sess_existing_xyz")),
        patch("harness.session.upsert_session", new=AsyncMock()),
        patch("harness.session.ClaudeSDKClient", side_effect=fake_sdk_client_ctor),
    ):
        await get_or_create_client("airi:default", "cc/claude-sonnet-4-6")

    assert len(captured_options) == 1
    opts = captured_options[0]
    # ClaudeAgentOptions は dataclass であり、resume フィールドが正しく設定されているはず
    assert getattr(opts, "resume", None) == "sess_existing_xyz", (
        "resume option must be injected via dataclasses.replace(). "
        "If you see None here, the silent failure regression is back."
    )


@pytest.mark.asyncio
async def test_get_or_create_client_no_resume_when_first_time():
    """DB に session_id が無ければ resume は None のまま (新規セッション)。"""
    captured_options = []

    def fake_sdk_client_ctor(options=None):
        captured_options.append(options)
        c = MagicMock()
        c.connect = AsyncMock()
        return c

    with (
        patch("harness.session.lookup_session", new=AsyncMock(return_value=None)),
        patch("harness.session.upsert_session", new=AsyncMock()),
        patch("harness.session.ClaudeSDKClient", side_effect=fake_sdk_client_ctor),
    ):
        await get_or_create_client("brand-new:key", "cc/claude-sonnet-4-6")

    assert len(captured_options) == 1
    opts = captured_options[0]
    assert getattr(opts, "resume", None) is None


@pytest.mark.asyncio
async def test_get_or_create_client_does_not_upsert_session_with_conversation_key():
    """連結後の早期 upsert で conversation_key が session_id として書き込まれない。

    過去の実装は `getattr(client, "session_id", None) or conversation_key` の式で
    DB に conversation_key を session_id として書き込んでおり、次回の lookup で
    その値を resume に渡してしまっていた。修正後は connect 時点で upsert しない。
    """
    upsert_mock = AsyncMock()

    def fake_sdk_client_ctor(options=None):
        c = MagicMock()
        c.connect = AsyncMock()
        return c

    with (
        patch("harness.session.lookup_session", new=AsyncMock(return_value=None)),
        patch("harness.session.upsert_session", new=upsert_mock),
        patch("harness.session.ClaudeSDKClient", side_effect=fake_sdk_client_ctor),
    ):
        await get_or_create_client("airi:default", "cc/claude-sonnet-4-6")

    # connect 時点では upsert は行われない (チャット完了後 chat.py が真の session_id で行う)
    upsert_mock.assert_not_awaited()


@pytest.mark.asyncio
async def test_get_or_create_client_in_memory_cache_hit_skips_lookup():
    """インメモリキャッシュにあれば lookup_session も resume も不要。"""
    cached_client = MagicMock()
    session_module.sessions["airi:default"] = cached_client

    lookup_mock = AsyncMock(return_value="ignored")
    with (
        patch("harness.session.lookup_session", new=lookup_mock),
        patch("harness.session.upsert_session", new=AsyncMock()),
    ):
        client = await get_or_create_client("airi:default", "cc/claude-sonnet-4-6")

    assert client is cached_client
    lookup_mock.assert_not_awaited()
