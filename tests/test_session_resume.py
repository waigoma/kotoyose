"""SDK resume の正しい注入を検証するテスト。

2026-05-04 の silent failure バグ再発防止 + session_store 導入後の挙動検証:
- ClaudeAgentOptions は dataclass のため `model_copy` は使えない (dataclasses.replace 必須)
- get_or_resume_client は v1 ヘッダパス・v2 ハッシュパスの統合エントリ
- replay_messages は廃止され、SDK が session_store から履歴を復元する
"""

from unittest.mock import AsyncMock, MagicMock, patch

import pytest

import harness.session as session_module
from harness.session import get_or_resume_client


@pytest.fixture(autouse=True)
def reset_session_state():
    session_module.sessions.clear()
    session_module.session_last_used.clear()
    yield
    session_module.sessions.clear()
    session_module.session_last_used.clear()


@pytest.mark.asyncio
async def test_resume_option_injected_when_session_exists():
    """DB に既存 session_id があれば resume が SDK に注入される。"""
    captured_options = []

    def fake_sdk_client_ctor(options=None):
        captured_options.append(options)
        c = MagicMock()
        c.connect = AsyncMock()
        return c

    with (
        patch("harness.session.lookup_session", new=AsyncMock(return_value="sess_xyz")),
        patch("harness.session.ClaudeSDKClient", side_effect=fake_sdk_client_ctor),
    ):
        client, was_resumed = await get_or_resume_client("airi:default", "cc/claude-sonnet-5")

    assert len(captured_options) == 1
    assert getattr(captured_options[0], "resume", None) == "sess_xyz"
    assert was_resumed is True


@pytest.mark.asyncio
async def test_no_resume_when_no_existing_session():
    """DB に session_id が無ければ resume は None。"""
    captured_options = []

    def fake_sdk_client_ctor(options=None):
        captured_options.append(options)
        c = MagicMock()
        c.connect = AsyncMock()
        return c

    with (
        patch("harness.session.lookup_session", new=AsyncMock(return_value=None)),
        patch("harness.session.ClaudeSDKClient", side_effect=fake_sdk_client_ctor),
    ):
        client, was_resumed = await get_or_resume_client("brand-new:key", "cc/claude-sonnet-5")

    assert len(captured_options) == 1
    assert getattr(captured_options[0], "resume", None) is None
    assert was_resumed is False


@pytest.mark.asyncio
async def test_no_lookup_when_lookup_key_is_none():
    """lookup_key=None (初回ハッシュパス) は DB 照会せず即新規。"""
    lookup_mock = AsyncMock()
    with (
        patch("harness.session.lookup_session", new=lookup_mock),
        patch(
            "harness.session.ClaudeSDKClient",
            side_effect=lambda options=None: MagicMock(connect=AsyncMock()),
        ),
    ):
        await get_or_resume_client(None, "cc/claude-sonnet-5")
    lookup_mock.assert_not_awaited()


@pytest.mark.asyncio
async def test_in_memory_cache_hit_skips_lookup():
    """インメモリキャッシュにあれば lookup_session は呼ばれない。"""
    cached_client = MagicMock()
    # provider を明示しないと getattr の既定値 "claude" ではなく MagicMock の
    # auto-attribute が返り、provider mismatch と誤判定されてしまう。
    cached_client.provider = "claude"
    session_module.sessions["airi:default"] = cached_client

    lookup_mock = AsyncMock(return_value="ignored")
    with patch("harness.session.lookup_session", new=lookup_mock):
        client, was_resumed = await get_or_resume_client("airi:default", "cc/claude-sonnet-5")

    assert client is cached_client
    assert was_resumed is False  # cache hit は resumed ではない
    lookup_mock.assert_not_awaited()


@pytest.mark.asyncio
async def test_does_not_upsert_session_at_connect():
    """connect 時点では DB upsert は行われない (chat.py が真の session_id で行う)。"""
    upsert_mock = AsyncMock()
    with (
        patch("harness.session.lookup_session", new=AsyncMock(return_value=None)),
        patch("harness.session.upsert_session", new=upsert_mock),
        patch(
            "harness.session.ClaudeSDKClient",
            side_effect=lambda options=None: MagicMock(connect=AsyncMock()),
        ),
    ):
        await get_or_resume_client("airi:default", "cc/claude-sonnet-5")
    upsert_mock.assert_not_awaited()


@pytest.mark.asyncio
async def test_empty_string_session_id_treated_as_no_resume():
    """lookup_session が空文字列を返すバグった DB 状態でも、was_resumed=False になる。"""
    captured_options = []

    def fake_sdk_client_ctor(options=None):
        captured_options.append(options)
        c = MagicMock()
        c.connect = AsyncMock()
        return c

    with (
        patch("harness.session.lookup_session", new=AsyncMock(return_value="")),
        patch("harness.session.ClaudeSDKClient", side_effect=fake_sdk_client_ctor),
    ):
        client, was_resumed = await get_or_resume_client("buggy:key", "cc/claude-sonnet-5")

    assert getattr(captured_options[0], "resume", None) is None
    assert was_resumed is False


@pytest.mark.asyncio
async def test_build_options_exception_propagates():
    """build_options が例外を投げた場合、run_in_executor を通して伝播する。"""
    with (
        patch("harness.session.lookup_session", new=AsyncMock(return_value=None)),
        patch("harness.session.build_options", side_effect=ValueError("Invalid preset")),
    ):
        with pytest.raises(ValueError, match="Invalid preset"):
            await get_or_resume_client("test:key", "invalid-preset")

