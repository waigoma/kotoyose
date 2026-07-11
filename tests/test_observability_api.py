"""/admin/interactions, /admin/sessions, /admin/stats の API テスト。"""

from unittest.mock import AsyncMock, patch

import pytest
from fastapi.testclient import TestClient

from harness.app import app

client = TestClient(app)


@pytest.fixture(autouse=True)
def _no_auth(monkeypatch):
    monkeypatch.setattr("harness.auth.API_KEY", None)


def test_get_interactions_returns_envelope():
    fake_data = {"items": [{"id": 1, "model": "x"}], "total": 1, "limit": 50, "offset": 0}
    with patch("harness.routes.observability.list_interactions", new=AsyncMock(return_value=fake_data)):
        res = client.get("/admin/interactions")
    assert res.status_code == 200
    body = res.json()
    assert body["total"] == 1
    assert body["items"][0]["id"] == 1


def test_get_interactions_passes_query_params():
    captured = {}

    async def fake_list(**kw):
        captured.update(kw)
        return {"items": [], "total": 0, "limit": kw["limit"], "offset": kw["offset"]}

    with patch("harness.routes.observability.list_interactions", new=fake_list):
        res = client.get(
            "/admin/interactions?limit=10&offset=20&model=harness-chat&source=discord&status=completed"
        )
    assert res.status_code == 200
    assert captured["limit"] == 10
    assert captured["offset"] == 20
    assert captured["model"] == "harness-chat"
    assert captured["source"] == "discord"
    assert captured["status"] == "completed"


def test_get_interaction_detail():
    with patch(
        "harness.routes.observability.get_interaction",
        new=AsyncMock(return_value={"id": 7, "prompt": "hi"}),
    ):
        res = client.get("/admin/interactions/7")
    assert res.status_code == 200
    assert res.json()["id"] == 7


def test_get_interaction_detail_404():
    with patch("harness.routes.observability.get_interaction", new=AsyncMock(return_value=None)):
        res = client.get("/admin/interactions/9999")
    assert res.status_code == 404


def test_get_sessions_envelope():
    with patch(
        "harness.routes.observability.list_sessions",
        new=AsyncMock(return_value={"items": [], "total": 0, "limit": 50, "offset": 0}),
    ):
        res = client.get("/admin/sessions")
    assert res.status_code == 200
    assert res.json()["total"] == 0


def test_get_session_detail():
    with patch(
        "harness.routes.observability.get_session_turns",
        new=AsyncMock(return_value=[{"id": 1, "prompt": "a"}, {"id": 2, "prompt": "b"}]),
    ):
        res = client.get("/admin/sessions/channel:42")
    assert res.status_code == 200
    body = res.json()
    assert body["conversation_key"] == "channel:42"
    assert body["claude_session_id"] is None
    assert len(body["turns"]) == 2


def test_get_session_detail_preserves_legacy_response_field():
    """旧 query parameter を使う client は response からも同じ field を読める。"""
    with patch("harness.routes.observability.get_session_turns", new=AsyncMock(return_value=[])):
        res = client.get("/admin/sessions/channel:42?claude_session_id=sess_legacy")

    assert res.status_code == 200
    assert res.json()["claude_session_id"] == "sess_legacy"


def test_get_session_detail_accepts_runtime_session_and_provider():
    """Sessions UI は非 Claude の provider 固有 runtime ID で詳細を取得できる。"""
    get_turns = AsyncMock(return_value=[])
    with patch("harness.routes.observability.get_session_turns", new=get_turns):
        res = client.get("/admin/sessions/task:42?runtime_session_id=thread_codex&provider=codex")

    assert res.status_code == 200
    get_turns.assert_awaited_once_with(
        "task:42", runtime_session_id="thread_codex", provider="codex"
    )


def test_get_stats():
    fake_stats = {
        "past_24h": {"total_requests": 5, "successful": 5, "failed": 0,
                     "total_tokens_in": 100, "total_tokens_out": 30,
                     "avg_duration_ms": 1000, "by_model": {}, "by_source": {}},
        "past_7d": {"total_requests": 10, "successful": 10, "failed": 0,
                    "total_tokens_in": 200, "total_tokens_out": 60,
                    "avg_duration_ms": 1100, "by_model": {}, "by_source": {}},
    }
    with patch(
        "harness.routes.observability.compute_stats",
        new=AsyncMock(return_value=fake_stats),
    ):
        res = client.get("/admin/stats")
    assert res.status_code == 200
    body = res.json()
    assert body["past_24h"]["total_requests"] == 5
    assert body["past_7d"]["total_requests"] == 10
