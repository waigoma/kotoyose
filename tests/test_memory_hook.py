"""
memory_hook モジュールのユニットテスト。
"""

import asyncio
from datetime import datetime
from unittest.mock import AsyncMock, MagicMock, patch

import pytest
from fastapi import Request
from httpx import AsyncClient, ASGITransport

from harness.memory_hook import (
    extract_memory_headers,
    post_log_fire_and_forget,
    synthesize_fallback_ctx,
)
from harness import memory_hook


def _make_request(headers: dict) -> Request:
    """Request モック: request.headers.get() だけ動けば十分。"""
    scope = {
        "type": "http",
        "headers": [(k.lower().encode(), v.encode()) for k, v in headers.items()],
    }
    return Request(scope)


def test_extract_headers_all_present():
    req = _make_request({
        "X-Memory-Source": "discord",
        "X-Memory-Channel": "#main",
        "X-Memory-Sender": "waigoma",
        "X-Conversation-Key": "channel:123",
    })
    ctx = extract_memory_headers(req)
    assert ctx is not None
    assert ctx.source == "discord"
    assert ctx.channel == "#main"
    assert ctx.sender == "waigoma"
    assert ctx.conversation_key == "channel:123"


def test_extract_headers_source_missing_returns_none():
    req = _make_request({
        "X-Memory-Channel": "#main",
        "X-Memory-Sender": "waigoma",
    })
    assert extract_memory_headers(req) is None


def test_extract_headers_source_present_other_missing_uses_defaults():
    """Channel/Sender が欠けても source があれば記録を試みる (欠損は 'unknown')。"""
    req = _make_request({"X-Memory-Source": "n8n"})
    ctx = extract_memory_headers(req)
    assert ctx is not None
    assert ctx.source == "n8n"
    assert ctx.channel == "unknown"
    assert ctx.sender == "unknown"


def test_synthesize_fallback_ctx_default_source_is_manual():
    """memory_source 未指定時は memory-service の Literal 互換のため 'manual' に倒す。
    channel に preset 名を残して記録元を識別できるようにする。"""
    req = _make_request({})
    ctx = synthesize_fallback_ctx("secretary-airi", req)

    assert ctx.source == "manual"
    assert ctx.channel == "preset:secretary-airi"
    assert ctx.sender == "default"
    assert ctx.conversation_key is None


def test_synthesize_fallback_ctx_with_memory_source_override():
    """preset.memory_source が指定されていればそれを source として採用する。"""
    req = _make_request({})
    ctx = synthesize_fallback_ctx("secretary-airi", req, "openwebui")

    assert ctx.source == "openwebui"
    assert ctx.channel == "preset:secretary-airi"


def test_synthesize_fallback_ctx_picks_up_conversation_key():
    """X-Conversation-Key ヘッダはあれば fallback context に取り込む。"""
    req = _make_request({"X-Conversation-Key": "airi:room:42"})
    ctx = synthesize_fallback_ctx("harness-chat", req)

    assert ctx.source == "manual"
    assert ctx.channel == "preset:harness-chat"
    assert ctx.conversation_key == "airi:room:42"


def test_synthesize_fallback_ctx_with_memory_channel_override():
    """preset.memory_channel が指定されていればそれを channel として採用する。"""
    req = _make_request({})
    ctx = synthesize_fallback_ctx(
        "airi-test", req, memory_channel="airi:default"
    )

    assert ctx.channel == "airi:default"
    assert ctx.sender == "default"  # memory_sender 未指定なら fallback


def test_synthesize_fallback_ctx_with_memory_sender_override():
    """preset.memory_sender が指定されていればそれを sender として採用する。"""
    req = _make_request({})
    ctx = synthesize_fallback_ctx(
        "airi-test", req, memory_sender="Hiroki"
    )

    assert ctx.sender == "Hiroki"
    assert ctx.channel == "preset:airi-test"  # memory_channel 未指定なら fallback


def test_synthesize_fallback_ctx_full_preset_override():
    """source / channel / sender 全て preset 値が指定されている場合の優先順位。"""
    req = _make_request({})
    ctx = synthesize_fallback_ctx(
        "airi-test",
        req,
        memory_source="openwebui",
        memory_channel="airi:default",
        memory_sender="Hiroki",
    )

    assert ctx.source == "openwebui"
    assert ctx.channel == "airi:default"
    assert ctx.sender == "Hiroki"


def test_synthesize_fallback_ctx_empty_string_falls_back():
    """preset 値が空文字列なら fallback (memory_channel='' は無効として扱う)。"""
    req = _make_request({})
    ctx = synthesize_fallback_ctx(
        "airi-test", req, memory_channel="", memory_sender=""
    )

    # 空文字列は falsy なので fallback が使われる
    assert ctx.channel == "preset:airi-test"
    assert ctx.sender == "default"


def _patch_preset(memory_enabled: bool = False, memory_force: bool = False):
    """get_config().preset_for(...) を mock するヘルパ。"""
    from harness.config import ModelPreset
    fake_preset = ModelPreset(
        bare=True,
        cwd="/tmp",
        memory_enabled=memory_enabled,
        memory_force=memory_force,
    )
    fake_config = MagicMock()
    fake_config.preset_for = MagicMock(return_value=fake_preset)
    return patch("harness.routes.chat.get_config", return_value=fake_config)


@pytest.mark.asyncio
async def test_chat_with_memory_header_triggers_post():
    """X-Memory-Source 付きリクエストは user+assistant 両方を POST する。"""
    from harness.app import app

    posted: list[dict] = []

    async def fake_post_log(ctx, role, content, model):
        posted.append({"role": role, "content": content, "source": ctx.source})

    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(memory_enabled=True),
        patch("harness.routes.chat.get_or_resume_client") as mock_get,
        patch("harness.routes.chat.ask_claude", new=AsyncMock(return_value=("お答えですわ", None, None))),
        patch("harness.memory_hook._post_log", new=fake_post_log),
        patch("harness.memory_hook.config.MEMORY_SERVICE_URL", "http://127.0.0.1:8100"),
    ):
        mock_get.return_value = (AsyncMock(), False)

        async with AsyncClient(
            transport=ASGITransport(app=app), base_url="http://test"
        ) as ac:
            resp = await ac.post(
                "/v1/chat/completions",
                json={
                    "model": "harness-chat",
                    "messages": [{"role": "user", "content": "ごきげんよう"}],
                    "stream": False,
                },
                headers={
                    "X-Memory-Source": "discord",
                    "X-Memory-Channel": "#main",
                    "X-Memory-Sender": "waigoma",
                    "X-Conversation-Key": "channel:123",
                },
            )
        # fire-and-forget の task が走り終わるのを待つ
        pending = list(memory_hook._background_tasks)
        if pending:
            await asyncio.gather(*pending, return_exceptions=True)

    assert resp.status_code == 200
    roles = [p["role"] for p in posted]
    assert "user" in roles
    assert "assistant" in roles
    user_post = next(p for p in posted if p["role"] == "user")
    assert user_post["content"] == "ごきげんよう"
    assert user_post["source"] == "discord"
    assistant_post = next(p for p in posted if p["role"] == "assistant")
    assert assistant_post["content"] == "お答えですわ"


@pytest.mark.asyncio
async def test_chat_without_memory_header_skips_post():
    """X-Memory-Source が無ければ memory-service は呼ばれない (force=False のため fallback も発火しない)。"""
    # ヘッダ無しは v2 ハッシュパス → get_or_resume_client + _rotate_hash_key を mock
    from harness.app import app

    posted: list[dict] = []

    async def fake_post_log(ctx, role, content, model):
        posted.append({"role": role})

    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(memory_enabled=True, memory_force=False),
        patch("harness.routes.chat.get_or_resume_client") as mock_resume,
        patch("harness.routes.chat.ask_claude", new=AsyncMock(return_value=("hi", None, None))),
        patch("harness.routes.chat._rotate_hash_key", new=AsyncMock()),
        patch("harness.memory_hook._post_log", new=fake_post_log),
        patch("harness.memory_hook.config.MEMORY_SERVICE_URL", "http://127.0.0.1:8100"),
    ):
        mock_resume.return_value = (AsyncMock(), False)

        async with AsyncClient(
            transport=ASGITransport(app=app), base_url="http://test"
        ) as ac:
            resp = await ac.post(
                "/v1/chat/completions",
                json={
                    "model": "harness-chat",
                    "messages": [{"role": "user", "content": "hi"}],
                    "stream": False,
                },
            )
        pending = list(memory_hook._background_tasks)
        if pending:
            await asyncio.gather(*pending, return_exceptions=True)

    assert resp.status_code == 200
    assert posted == []


@pytest.mark.asyncio
async def test_chat_with_memory_service_down_still_returns_200():
    """memory-service が例外を投げても本線レスポンスは 200。"""
    from harness.app import app

    async def failing_post_log(ctx, role, content, model):
        raise ConnectionError("memory-service unreachable")

    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(memory_enabled=True),
        patch("harness.routes.chat.get_or_resume_client") as mock_get,
        patch("harness.routes.chat.ask_claude", new=AsyncMock(return_value=("ok", None, None))),
        patch("harness.memory_hook._post_log", new=failing_post_log),
        patch("harness.memory_hook.config.MEMORY_SERVICE_URL", "http://127.0.0.1:8100"),
    ):
        mock_get.return_value = (AsyncMock(), False)

        async with AsyncClient(
            transport=ASGITransport(app=app), base_url="http://test"
        ) as ac:
            resp = await ac.post(
                "/v1/chat/completions",
                json={
                    "model": "harness-chat",
                    "messages": [{"role": "user", "content": "hi"}],
                    "stream": False,
                },
                headers={
                    "X-Memory-Source": "discord",
                    "X-Memory-Channel": "#main",
                    "X-Memory-Sender": "waigoma",
                    "X-Conversation-Key": "channel:down-test",
                },
            )
        pending = list(memory_hook._background_tasks)
        if pending:
            await asyncio.gather(*pending, return_exceptions=True)

    assert resp.status_code == 200
    assert resp.json()["choices"][0]["message"]["content"] == "ok"


async def _fake_stream(client, prompt: str):
    for chunk in ["お", "答え", "ですわ"]:
        yield chunk
    yield (None, None, None)


@pytest.mark.asyncio
async def test_chat_streaming_posts_assistant_after_done():
    """ストリーミングで [DONE] 送出後に assistant 記録が走る。"""
    from harness.app import app

    posted: list[dict] = []

    async def fake_post_log(ctx, role, content, model):
        posted.append({"role": role, "content": content})

    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(memory_enabled=True),
        patch("harness.routes.chat.get_or_resume_client") as mock_get,
        patch("harness.routes.chat.stream_claude", new=_fake_stream),
        patch("harness.memory_hook._post_log", new=fake_post_log),
        patch("harness.memory_hook.config.MEMORY_SERVICE_URL", "http://127.0.0.1:8100"),
    ):
        mock_get.return_value = (AsyncMock(), False)

        async with AsyncClient(
            transport=ASGITransport(app=app), base_url="http://test"
        ) as ac:
            async with ac.stream(
                "POST",
                "/v1/chat/completions",
                json={
                    "model": "harness-chat",
                    "messages": [{"role": "user", "content": "ごきげんよう"}],
                    "stream": True,
                },
                headers={
                    "X-Memory-Source": "openwebui",
                    "X-Memory-Channel": "openwebui:abc",
                    "X-Memory-Sender": "waigoma",
                    "X-Conversation-Key": "channel:999",
                },
            ) as resp:
                assert resp.status_code == 200
                async for _ in resp.aiter_lines():
                    pass

        # fire-and-forget タスク完了を決定論的に待機
        pending = list(memory_hook._background_tasks)
        if pending:
            await asyncio.gather(*pending, return_exceptions=True)

    # user + assistant 両方記録されている
    roles = [p["role"] for p in posted]
    assert roles.count("user") == 1
    assert roles.count("assistant") == 1
    assistant_post = next(p for p in posted if p["role"] == "assistant")
    assert assistant_post["content"] == "お答えですわ"  # chunk 結合後


# ── memory_enabled / memory_force ゲートのテスト ──────────────────────────


@pytest.mark.asyncio
async def test_memory_disabled_skips_post_even_with_header():
    """memory_enabled=False のとき、有効な X-Memory-Source があっても POST しない。"""
    from harness.app import app

    posted: list[dict] = []

    async def fake_post_log(ctx, role, content, model):
        posted.append({"role": role})

    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(memory_enabled=False, memory_force=False),
        patch("harness.routes.chat.get_or_resume_client") as mock_get,
        patch("harness.routes.chat.ask_claude", new=AsyncMock(return_value=("ok", None, None))),
        patch("harness.memory_hook._post_log", new=fake_post_log),
        patch("harness.memory_hook.config.MEMORY_SERVICE_URL", "http://127.0.0.1:8100"),
    ):
        mock_get.return_value = (AsyncMock(), False)
        async with AsyncClient(
            transport=ASGITransport(app=app), base_url="http://test"
        ) as ac:
            resp = await ac.post(
                "/v1/chat/completions",
                json={
                    "model": "harness-chat",
                    "messages": [{"role": "user", "content": "hi"}],
                    "stream": False,
                },
                headers={
                    "X-Memory-Source": "discord",
                    "X-Memory-Channel": "#main",
                    "X-Memory-Sender": "waigoma",
                    "X-Conversation-Key": "channel:disabled-test",
                },
            )
        pending = list(memory_hook._background_tasks)
        if pending:
            await asyncio.gather(*pending, return_exceptions=True)

    assert resp.status_code == 200
    assert posted == []  # 一切 POST されない


@pytest.mark.asyncio
async def test_memory_enabled_no_force_no_header_skips_post():
    """memory_enabled=True かつ memory_force=False でヘッダなし → POST されない。"""
    from harness.app import app

    posted: list[dict] = []

    async def fake_post_log(ctx, role, content, model):
        posted.append({"role": role})

    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(memory_enabled=True, memory_force=False),
        patch("harness.routes.chat.get_or_resume_client") as mock_resume,
        patch("harness.routes.chat.ask_claude", new=AsyncMock(return_value=("ok", None, None))),
        patch("harness.routes.chat._rotate_hash_key", new=AsyncMock()),
        patch("harness.memory_hook._post_log", new=fake_post_log),
        patch("harness.memory_hook.config.MEMORY_SERVICE_URL", "http://127.0.0.1:8100"),
    ):
        mock_resume.return_value = (AsyncMock(), False)
        async with AsyncClient(
            transport=ASGITransport(app=app), base_url="http://test"
        ) as ac:
            resp = await ac.post(
                "/v1/chat/completions",
                json={
                    "model": "harness-chat",
                    "messages": [{"role": "user", "content": "hi"}],
                    "stream": False,
                },
            )
        pending = list(memory_hook._background_tasks)
        if pending:
            await asyncio.gather(*pending, return_exceptions=True)

    assert resp.status_code == 200
    assert posted == []


@pytest.mark.asyncio
async def test_memory_force_no_header_uses_fallback_ctx():
    """memory_force=True かつヘッダなし → fallback context で POST される。"""
    from harness.app import app

    posted: list[dict] = []

    async def fake_post_log(ctx, role, content, model):
        posted.append({"role": role, "source": ctx.source, "channel": ctx.channel})

    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(memory_enabled=True, memory_force=True),
        patch("harness.routes.chat.get_or_resume_client") as mock_resume,
        patch("harness.routes.chat.ask_claude", new=AsyncMock(return_value=("ok", None, None))),
        patch("harness.routes.chat._rotate_hash_key", new=AsyncMock()),
        patch("harness.memory_hook._post_log", new=fake_post_log),
        patch("harness.memory_hook.config.MEMORY_SERVICE_URL", "http://127.0.0.1:8100"),
    ):
        mock_resume.return_value = (AsyncMock(), False)
        async with AsyncClient(
            transport=ASGITransport(app=app), base_url="http://test"
        ) as ac:
            resp = await ac.post(
                "/v1/chat/completions",
                json={
                    "model": "harness-chat",
                    "messages": [{"role": "user", "content": "hi"}],
                    "stream": False,
                },
            )
        pending = list(memory_hook._background_tasks)
        if pending:
            await asyncio.gather(*pending, return_exceptions=True)

    assert resp.status_code == 200
    roles = [p["role"] for p in posted]
    assert "user" in roles and "assistant" in roles
    user_post = next(p for p in posted if p["role"] == "user")
    # memory_source override が無ければ default は 'manual' (memory-service Literal 互換)
    assert user_post["source"] == "manual"
    assert user_post["channel"] == "preset:harness-chat"


@pytest.mark.asyncio
async def test_memory_force_with_header_prefers_header_ctx():
    """memory_force=True でもヘッダがあればヘッダ由来 context を使う (force 上書きしない)。"""
    from harness.app import app

    posted: list[dict] = []

    async def fake_post_log(ctx, role, content, model):
        posted.append({"role": role, "source": ctx.source, "channel": ctx.channel})

    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(memory_enabled=True, memory_force=True),
        patch("harness.routes.chat.get_or_resume_client") as mock_get,
        patch("harness.routes.chat.ask_claude", new=AsyncMock(return_value=("ok", None, None))),
        patch("harness.memory_hook._post_log", new=fake_post_log),
        patch("harness.memory_hook.config.MEMORY_SERVICE_URL", "http://127.0.0.1:8100"),
    ):
        mock_get.return_value = (AsyncMock(), False)
        async with AsyncClient(
            transport=ASGITransport(app=app), base_url="http://test"
        ) as ac:
            resp = await ac.post(
                "/v1/chat/completions",
                json={
                    "model": "harness-chat",
                    "messages": [{"role": "user", "content": "hi"}],
                    "stream": False,
                },
                headers={
                    "X-Memory-Source": "discord",
                    "X-Memory-Channel": "#main",
                    "X-Memory-Sender": "waigoma",
                    "X-Conversation-Key": "channel:force-with-header",
                },
            )
        pending = list(memory_hook._background_tasks)
        if pending:
            await asyncio.gather(*pending, return_exceptions=True)

    assert resp.status_code == 200
    user_post = next(p for p in posted if p["role"] == "user")
    assert user_post["source"] == "discord"  # ヘッダが優先
    assert user_post["channel"] == "#main"
