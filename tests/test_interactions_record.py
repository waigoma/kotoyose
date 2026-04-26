"""chat.py 経由で interaction が記録されることの統合テスト。"""

from unittest.mock import AsyncMock, patch

import pytest
from httpx import AsyncClient, ASGITransport


@pytest.mark.asyncio
async def test_chat_records_interaction_on_completion():
    """同期パスの完了時に record_received → record_completed が呼ばれる。"""
    from harness.app import app

    received_calls = []
    completed_calls = []

    async def fake_received(**kw):
        received_calls.append(kw)
        return 42

    async def fake_completed(**kw):
        completed_calls.append(kw)

    with (
        patch("harness.auth.API_KEY", None),
        patch("harness.routes.chat.get_or_create_client") as mock_get,
        patch(
            "harness.routes.chat.ask_claude",
            new=AsyncMock(return_value=("お答え", {"input_tokens": 11, "output_tokens": 3})),
        ),
        patch("harness.routes.chat.record_received", new=fake_received),
        patch("harness.routes.chat.record_completed", new=fake_completed),
        patch("harness.routes.chat.record_failed", new=AsyncMock()),
    ):
        mock_get.return_value = AsyncMock()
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
                headers={"X-Conversation-Key": "channel:test-record"},
            )
    assert resp.status_code == 200
    assert len(received_calls) == 1
    assert received_calls[0]["model"] == "harness-chat"
    assert received_calls[0]["prompt"] == "ごきげんよう"
    assert len(completed_calls) == 1
    assert completed_calls[0]["interaction_id"] == 42
    assert completed_calls[0]["response"] == "お答え"
    assert completed_calls[0]["tokens_in"] == 11
    assert completed_calls[0]["tokens_out"] == 3
    assert completed_calls[0]["tokens_source"] == "sdk"


@pytest.mark.asyncio
async def test_chat_records_failed_on_sdk_error():
    """ask_claude が例外を上げると record_failed が呼ばれる。"""
    from harness.app import app

    failed_calls = []

    async def fake_failed(interaction_id, error_message):
        failed_calls.append({"id": interaction_id, "msg": error_message})

    async def fake_received(**kw):
        return 99

    with (
        patch("harness.auth.API_KEY", None),
        patch("harness.routes.chat.get_or_create_client") as mock_get,
        patch("harness.routes.chat.ask_claude", new=AsyncMock(side_effect=RuntimeError("SDK boom"))),
        patch("harness.routes.chat.record_received", new=fake_received),
        patch("harness.routes.chat.record_completed", new=AsyncMock()),
        patch("harness.routes.chat.record_failed", new=fake_failed),
    ):
        mock_get.return_value = AsyncMock()
        async with AsyncClient(
            transport=ASGITransport(app=app), base_url="http://test"
        ) as ac:
            resp = await ac.post(
                "/v1/chat/completions",
                json={
                    "model": "harness-chat",
                    "messages": [{"role": "user", "content": "boom"}],
                    "stream": False,
                },
                headers={"X-Conversation-Key": "channel:fail-test"},
            )
    assert resp.status_code == 500
    assert len(failed_calls) == 1
    assert failed_calls[0]["id"] == 99
    assert "SDK boom" in failed_calls[0]["msg"]


@pytest.mark.asyncio
async def test_chat_record_received_returns_none_does_not_break():
    """DB 未設定 (record_received が None を返す) でもレスポンスは 200。"""
    from harness.app import app

    async def fake_received(**kw):
        return None

    with (
        patch("harness.auth.API_KEY", None),
        patch("harness.routes.chat.get_or_create_client") as mock_get,
        patch(
            "harness.routes.chat.ask_claude",
            new=AsyncMock(return_value=("ok", None)),
        ),
        patch("harness.routes.chat.record_received", new=fake_received),
        patch("harness.routes.chat.record_completed", new=AsyncMock()),
        patch("harness.routes.chat.record_failed", new=AsyncMock()),
    ):
        mock_get.return_value = AsyncMock()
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
                headers={"X-Conversation-Key": "channel:no-db"},
            )
    assert resp.status_code == 200
