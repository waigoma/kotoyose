"""管理コンソール Chat API (/admin/chat/*) とクライアントセッション一覧 API (/v1/sessions) のテスト。"""

import asyncio
import json
from types import SimpleNamespace
from unittest.mock import AsyncMock, patch

from fastapi import Request
from httpx import ASGITransport, AsyncClient
import pytest

from kotoyose import auth
from kotoyose.app import app
from kotoyose.chat_approvals import ChatApprovals, current_turn_approvals
from kotoyose.config import HarnessConfig, ModelPreset
from kotoyose.runtime.base import RuntimeEvent

_ADMIN_HEADERS = {"X-Kotoyose-Admin": "1", "Origin": "http://test"}


def _config(**extra_models) -> HarnessConfig:
    return HarnessConfig(
        models={
            "chat-test": ModelPreset(model="claude-sonnet-test", provider="claude"),
            "chat-approve": ModelPreset(
                model="claude-sonnet-test",
                provider="claude",
                approval="client",
            ),
            "chat-auth-fwd": ModelPreset(
                model="claude-sonnet-test",
                provider="claude",
                required_request_headers=["Authorization"],
            ),
            **extra_models,
        }
    )


def _fake_client():
    return SimpleNamespace(
        provider="claude",
        session_id="sess-1",
        disconnect=AsyncMock(),
    )


@pytest.mark.asyncio
async def test_admin_chat_requires_admin_auth(monkeypatch):
    monkeypatch.setattr(auth, "API_KEY", "secret-token")
    monkeypatch.setattr(auth, "BASIC_AUTH_USER", "admin")
    async with AsyncClient(transport=ASGITransport(app=app), base_url="http://test") as client:
        res = await client.post(
            "/admin/chat/completions",
            json={"model": "chat-test", "messages": [{"role": "user", "content": "hi"}]},
            headers=_ADMIN_HEADERS,
        )
        assert res.status_code == 401
        res_bearer = await client.post(
            "/admin/chat/completions",
            json={"model": "chat-test", "messages": [{"role": "user", "content": "hi"}]},
            headers={**_ADMIN_HEADERS, "Authorization": "Bearer secret-token"},
        )
        assert res_bearer.status_code == 401


@pytest.mark.asyncio
async def test_admin_chat_rejects_credential_forwarding_alias(monkeypatch):
    monkeypatch.setattr(auth, "API_KEY", "secret-token")
    monkeypatch.setattr(auth, "BASIC_AUTH_USER", "admin")
    with patch("kotoyose.routes.admin_chat.get_config", return_value=_config()), \
         patch("kotoyose.routes.chat.get_config", return_value=_config()):
        async with AsyncClient(
            transport=ASGITransport(app=app),
            base_url="http://test",
            auth=("admin", "secret-token"),
        ) as client:
            res = await client.post(
                "/admin/chat/completions",
                json={"model": "chat-auth-fwd", "messages": [{"role": "user", "content": "hi"}]},
                headers=_ADMIN_HEADERS,
            )
            assert res.status_code == 501
            assert "forward admin credentials" in res.json()["error"]["message"]


@pytest.mark.asyncio
async def test_admin_chat_streams_text_events_and_approvals(monkeypatch):
    monkeypatch.setattr(auth, "API_KEY", "secret-token")
    monkeypatch.setattr(auth, "BASIC_AUTH_USER", "admin")
    cfg = _config()
    approvals = ChatApprovals(timeout=5)
    monkeypatch.setattr(app.state, "chat_approvals", approvals, raising=False)
    decided_result: dict[str, object] = {}

    async def fake_stream(_client, _prompt):
        yield RuntimeEvent(
            kind="tool_use",
            tool_name="read",
            summary="README.md",
            payload={"tool_use_id": "call-1"},
        )
        turn_approvals = current_turn_approvals.get()
        assert turn_approvals is not None
        decision_denial = await turn_approvals.request("call-1", "Read README.md", "read")
        decided_result["denial"] = decision_denial
        yield RuntimeEvent(
            kind="tool_result",
            tool_name="read",
            summary="ok",
            payload={"tool_use_id": "call-1", "is_error": False},
        )
        yield "Hello "
        yield "from admin chat!"
        yield (None, {"input_tokens": 10, "output_tokens": 5}, "sess-1")

    with patch("kotoyose.routes.admin_chat.get_config", return_value=cfg), \
         patch("kotoyose.routes.chat.get_config", return_value=cfg), \
         patch("kotoyose.routes.chat.resolve_preset_secrets_with_versions_async", AsyncMock(return_value=({}, {}))), \
         patch("kotoyose.routes.chat.get_or_resume_client", AsyncMock(return_value=(_fake_client(), False))), \
         patch("kotoyose.routes.chat.stream_claude", side_effect=fake_stream), \
         patch("kotoyose.routes.chat.record_received", AsyncMock(return_value=42)), \
         patch("kotoyose.routes.chat.record_completed", AsyncMock()), \
         patch("kotoyose.routes.chat._safe_upsert_session", AsyncMock()):
        async with AsyncClient(
            transport=ASGITransport(app=app),
            base_url="http://test",
            auth=("admin", "secret-token"),
        ) as client:
            events: list[dict] = []
            text_parts: list[str] = []
            approved_ids: list[str] = []

            async def approve_when_pending():
                for _ in range(100):
                    pending = approvals.pending.get("admin:console") or {}
                    if pending:
                        req_id = next(iter(pending))
                        res = await client.post(
                            f"/admin/chat/approvals/{req_id}",
                            json={"decision": "allow_once"},
                            headers=_ADMIN_HEADERS,
                        )
                        assert res.status_code == 204
                        approved_ids.append(req_id)
                        return
                    await asyncio.sleep(0.01)

            approver = asyncio.create_task(approve_when_pending())
            try:
                async with client.stream(
                    "POST",
                    "/admin/chat/completions",
                    json={
                        "model": "chat-approve",
                        "stream": True,
                        "messages": [{"role": "user", "content": "hi"}],
                    },
                    headers={
                        **_ADMIN_HEADERS,
                        "X-Conversation-Key": "chat:test-1",
                        "X-Kotoyose-Events": "1",
                        "X-Kotoyose-Approvals": "1",
                    },
                ) as stream:
                    assert stream.status_code == 200
                    async for line in stream.aiter_lines():
                        if not line.startswith("data: "):
                            continue
                        raw = line[6:].strip()
                        if raw == "[DONE]":
                            break
                        item = json.loads(raw)
                        if item.get("object") == "kotoyose.event":
                            events.append(item)
                        else:
                            delta = (item.get("choices") or [{}])[0].get("delta", {}).get("content")
                            if delta:
                                text_parts.append(delta)
            finally:
                await approver

            assert len(approved_ids) == 1
            assert decided_result["denial"] is None
            assert "".join(text_parts) == "Hello from admin chat!"
            kinds = [e["kind"] for e in events]
            assert "tool_call" in kinds
            assert "permission_request" in kinds
            assert "tool_call_update" in kinds


@pytest.mark.asyncio
async def test_admin_chat_approval_returns_404_for_unknown_request(monkeypatch):
    monkeypatch.setattr(auth, "API_KEY", "secret-token")
    monkeypatch.setattr(auth, "BASIC_AUTH_USER", "admin")
    monkeypatch.setattr(app.state, "chat_approvals", ChatApprovals(), raising=False)
    async with AsyncClient(
        transport=ASGITransport(app=app),
        base_url="http://test",
        auth=("admin", "secret-token"),
    ) as client:
        res = await client.post(
            "/admin/chat/approvals/nonexistent",
            json={"decision": "allow_once"},
            headers=_ADMIN_HEADERS,
        )
        assert res.status_code == 404


@pytest.mark.asyncio
async def test_legacy_playground_routes_are_removed(monkeypatch):
    monkeypatch.setattr(auth, "API_KEY", "secret-token")
    monkeypatch.setattr(auth, "BASIC_AUTH_USER", "admin")
    async with AsyncClient(
        transport=ASGITransport(app=app),
        base_url="http://test",
        auth=("admin", "secret-token"),
    ) as client:
        assert (await client.get("/playground")).status_code == 404
        assert (await client.get("/internal/playground/presets")).status_code == 404


@pytest.mark.asyncio
async def test_v1_sessions_lists_only_caller_api_key_sessions(monkeypatch):
    captured: dict[str, object] = {}

    async def fake_list_sessions(**kwargs):
        captured.update(kwargs)
        return {
            "items": [{"conversation_key": "chat:k1", "title": "My chat", "model": "chat-test", "turn_count": 2}],
            "total": 1,
            "limit": kwargs["limit"],
            "offset": kwargs["offset"],
        }

    async def fake_auth(request: Request):
        request.state.api_key_name = "key-alpha"
        request.state.execution_principal = "client:alpha"
        request.state.execution_policy = None

    with patch("kotoyose.routes.api_keys.list_sessions", side_effect=fake_list_sessions):
        app.dependency_overrides[auth.require_basic_auth] = lambda: None
        from kotoyose.execution_http import authorize_execution

        app.dependency_overrides[authorize_execution] = fake_auth
        try:
            async with AsyncClient(transport=ASGITransport(app=app), base_url="http://test") as client:
                res = await client.get("/v1/sessions?limit=20&offset=5&q=hello")
                assert res.status_code == 200
                body = res.json()
                assert body["total"] == 1
                assert body["items"][0]["conversation_key"] == "chat:k1"
                assert captured == {
                    "limit": 20,
                    "offset": 5,
                    "api_key_name": "key-alpha",
                    "q": "hello",
                }
        finally:
            app.dependency_overrides.clear()


@pytest.mark.asyncio
async def test_v1_sessions_returns_empty_when_unscoped():
    async def fake_auth(request: Request):
        request.state.api_key_name = None
        request.state.execution_principal = "admin"
        request.state.execution_policy = None

    from kotoyose.execution_http import authorize_execution

    app.dependency_overrides[authorize_execution] = fake_auth
    try:
        async with AsyncClient(transport=ASGITransport(app=app), base_url="http://test") as client:
            res = await client.get("/v1/sessions")
            assert res.status_code == 200
            assert res.json() == {"items": [], "total": 0, "limit": 50, "offset": 0}
    finally:
        app.dependency_overrides.clear()


@pytest.mark.asyncio
async def test_v1_session_detail_includes_title_only_when_turns_exist():
    async def fake_auth(request: Request):
        request.state.api_key_name = "key-alpha"
        request.state.execution_principal = "client:alpha"
        request.state.execution_policy = None

    from kotoyose.execution_http import authorize_execution

    app.dependency_overrides[authorize_execution] = fake_auth
    try:
        with patch("kotoyose.routes.api_keys.get_scoped_session_turns", AsyncMock(return_value=[])), \
             patch("kotoyose.routes.api_keys.get_session_title", AsyncMock(return_value="Secret Title")) as title_mock:
            async with AsyncClient(transport=ASGITransport(app=app), base_url="http://test") as client:
                res = await client.get("/v1/sessions/other-key-session")
                assert res.status_code == 200
                assert res.json()["title"] is None
                title_mock.assert_not_awaited()

        turns = [{"id": 1, "prompt": "Hello world", "response": "Hi", "metadata": {}}]
        with patch("kotoyose.routes.api_keys.get_scoped_session_turns", AsyncMock(return_value=turns)), \
             patch("kotoyose.routes.api_keys.get_session_title", AsyncMock(return_value="Custom Title")):
            async with AsyncClient(transport=ASGITransport(app=app), base_url="http://test") as client:
                res = await client.get("/v1/sessions/chat:k1")
                assert res.status_code == 200
                body = res.json()
                assert body["title"] == "Custom Title"
                assert body["custom_title"] == "Custom Title"
                assert len(body["turns"]) == 1
    finally:
        app.dependency_overrides.clear()


def test_list_sessions_sql_includes_api_key_filter():
    from kotoyose import interactions

    captured_sql: list[str] = []
    captured_params: list[tuple] = []

    class FakePool:
        async def fetch(self, sql, *params):
            captured_sql.append(sql)
            captured_params.append(params)
            return []

        async def fetchval(self, sql, *params):
            captured_sql.append(sql)
            captured_params.append(params)
            return 0

    with patch.object(interactions, "_get_pool", return_value=FakePool()):
        result = asyncio.run(interactions.list_sessions(api_key_name="key-one", q="abc"))
    assert result["items"] == []
    assert len(captured_sql) == 2
    assert "kotoyose.interactions.api_key_name = $1" in captured_sql[0]
    assert "i2.api_key_name = $1" in captured_sql[0]
    assert "kotoyose.interactions.api_key_name = $1" in captured_sql[1]
    assert captured_params[0] == ("key-one", "%abc%")
