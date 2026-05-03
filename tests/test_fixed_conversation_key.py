"""
fixed_conversation_key と /admin/sessions/clear のテスト。

- ModelPreset 拡張のユニットテスト
- chat ルートでのヘッダ vs preset 由来キーの解決ロジック
- /admin/sessions/clear エンドポイントの挙動
- /admin CRUD で fixed_conversation_key が保存・往復できること
"""

from unittest.mock import AsyncMock, MagicMock, patch

import pytest
from fastapi.testclient import TestClient
from httpx import ASGITransport, AsyncClient

from harness.app import app
from harness.config import ModelPreset, reload_config


# ── ユニットテスト: ModelPreset ────────────────────────────────────────


def test_model_preset_default_fixed_conversation_key_is_none():
    """fixed_conversation_key の既定値は None。"""
    p = ModelPreset()
    assert p.fixed_conversation_key is None


def test_model_preset_accepts_fixed_conversation_key():
    """fixed_conversation_key を文字列で受け取れる。"""
    p = ModelPreset(fixed_conversation_key="airi:default")
    assert p.fixed_conversation_key == "airi:default"


# ── chat ルート: キー解決ロジック ─────────────────────────────────────


def _patch_preset(
    *,
    memory_enabled: bool = False,
    memory_force: bool = False,
    fixed_conversation_key: str | None = None,
):
    """get_config().preset_for(...) を mock するヘルパ。"""
    fake_preset = ModelPreset(
        bare=True,
        cwd="/tmp",
        memory_enabled=memory_enabled,
        memory_force=memory_force,
        fixed_conversation_key=fixed_conversation_key,
    )
    fake_config = MagicMock()
    fake_config.preset_for = MagicMock(return_value=fake_preset)
    return patch("harness.routes.chat.get_config", return_value=fake_config)


@pytest.mark.asyncio
async def test_no_header_with_fixed_key_uses_v1_path():
    """ヘッダなし + preset.fixed_conversation_key 設定 → v1 ヘッダパス (get_or_create_client) に合流する。"""
    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(fixed_conversation_key="airi:default"),
        patch("harness.routes.chat.get_or_create_client") as mock_v1,
        patch("harness.routes.chat.get_or_resume_client") as mock_v2,
        patch(
            "harness.routes.chat.ask_claude",
            new=AsyncMock(return_value=("ok", None)),
        ),
    ):
        mock_v1.return_value = AsyncMock()
        mock_v2.return_value = (AsyncMock(), False)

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

    assert resp.status_code == 200
    # v1 パスに合流していること (preset の固定キーで)
    mock_v1.assert_awaited_once()
    args, _kwargs = mock_v1.call_args
    assert args[0] == "airi:default"
    # v2 ハッシュパスは使われない
    mock_v2.assert_not_awaited()


@pytest.mark.asyncio
async def test_header_overrides_fixed_conversation_key():
    """ヘッダがあれば preset.fixed_conversation_key より優先される (v1 パスでヘッダ値を採用)。"""
    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(fixed_conversation_key="airi:default"),
        patch("harness.routes.chat.get_or_create_client") as mock_v1,
        patch(
            "harness.routes.chat.ask_claude",
            new=AsyncMock(return_value=("ok", None)),
        ),
    ):
        mock_v1.return_value = AsyncMock()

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
                headers={"X-Conversation-Key": "explicit:override"},
            )

    assert resp.status_code == 200
    mock_v1.assert_awaited_once()
    args, _kwargs = mock_v1.call_args
    # ヘッダ由来の値が採用される (preset の固定キーは使われない)
    assert args[0] == "explicit:override"


@pytest.mark.asyncio
async def test_no_header_no_fixed_key_falls_back_to_v2_hash():
    """ヘッダなし + preset.fixed_conversation_key=None → 既存挙動 (v2 ハッシュパス)。"""
    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(fixed_conversation_key=None),
        patch("harness.routes.chat.get_or_create_client") as mock_v1,
        patch("harness.routes.chat.get_or_resume_client") as mock_v2,
        patch(
            "harness.routes.chat.ask_claude",
            new=AsyncMock(return_value=("ok", None)),
        ),
        patch("harness.routes.chat._rotate_hash_key", new=AsyncMock()),
    ):
        mock_v2.return_value = (AsyncMock(), False)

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

    assert resp.status_code == 200
    mock_v2.assert_awaited_once()
    mock_v1.assert_not_awaited()


# ── /admin/sessions/clear エンドポイント ───────────────────────────────


@pytest.fixture
def clean_admin(tmp_path, monkeypatch):
    """admin ルート系テスト用: 隔離 config + 認証バイパス + sessions dict をクリア。"""
    from harness.session import sessions, session_last_used

    path = tmp_path / "config.yml"
    path.write_text("models: {}\n")
    monkeypatch.setenv("HARNESS_CONFIG", str(path))
    monkeypatch.setattr("harness.auth.API_KEY", None)
    reload_config()
    sessions.clear()
    session_last_used.clear()
    yield
    sessions.clear()
    session_last_used.clear()
    reload_config()


def test_clear_session_removes_in_memory_client(clean_admin):
    """インメモリ sessions に登録済みのセッションを clear すると disconnect + 削除される。"""
    from harness.session import sessions, session_last_used

    fake_client = MagicMock()
    fake_client.disconnect = AsyncMock()
    sessions["airi:default"] = fake_client
    session_last_used["airi:default"] = 12345.0

    client = TestClient(app)
    res = client.post(
        "/admin/sessions/clear",
        json={"conversation_key": "airi:default"},
    )
    assert res.status_code == 200
    body = res.json()
    assert body["status"] == "ok"
    assert body["conversation_key"] == "airi:default"
    assert body["memory_cleared"] is True
    assert body["disconnect_error"] is None
    # disconnect が呼ばれ、辞書からも消えている
    fake_client.disconnect.assert_awaited_once()
    assert "airi:default" not in sessions
    assert "airi:default" not in session_last_used


def test_clear_session_nonexistent_returns_ok_with_false_flags(clean_admin):
    """存在しない key を clear しても 200 で false フラグが返る。"""
    client = TestClient(app)
    res = client.post(
        "/admin/sessions/clear",
        json={"conversation_key": "ghost:key"},
    )
    assert res.status_code == 200
    body = res.json()
    assert body["status"] == "ok"
    assert body["memory_cleared"] is False
    # DB 未設定環境なので db_deleted も False
    assert body["db_deleted"] is False


def test_clear_session_empty_key_returns_400(clean_admin):
    """空文字や空白のみの key は 400。"""
    client = TestClient(app)
    res = client.post(
        "/admin/sessions/clear",
        json={"conversation_key": "   "},
    )
    assert res.status_code == 400


def test_clear_session_disconnect_failure_still_removes(clean_admin):
    """disconnect が例外を投げても sessions からは削除され、disconnect_error が返る。"""
    from harness.session import sessions

    fake_client = MagicMock()
    fake_client.disconnect = AsyncMock(side_effect=ConnectionError("kaboom"))
    sessions["airi:default"] = fake_client

    client = TestClient(app)
    res = client.post(
        "/admin/sessions/clear",
        json={"conversation_key": "airi:default"},
    )
    assert res.status_code == 200
    body = res.json()
    assert body["memory_cleared"] is True
    assert body["disconnect_error"] is not None
    assert "kaboom" in body["disconnect_error"]
    assert "airi:default" not in sessions


# ── /admin CRUD: fixed_conversation_key の保存・取得 ───────────────────


def test_get_config_includes_fixed_conversation_key(clean_admin):
    """GET /admin/config が fixed_conversation_key を返す。"""
    client = TestClient(app)
    res = client.get("/admin/config")
    assert res.status_code == 200
    data = res.json()
    assert "fixed_conversation_key" in data["defaults"]
    assert data["defaults"]["fixed_conversation_key"] is None


def test_create_model_with_fixed_conversation_key(clean_admin):
    """POST /admin/models で fixed_conversation_key を保存できる。"""
    client = TestClient(app)
    res = client.post(
        "/admin/models",
        json={
            "model_id": "airi-test",
            "preset": {
                "model": "claude-sonnet-4-6",
                "bare": True,
                "cwd": "/tmp",
                "deny": [],
                "system_prompt_files": [],
                "mcp_servers": {},
                "memory_enabled": True,
                "memory_force": True,
                "fixed_conversation_key": "airi:default",
            },
        },
    )
    assert res.status_code == 200

    cfg = client.get("/admin/config").json()
    saved = cfg["models"]["airi-test"]
    assert saved["fixed_conversation_key"] == "airi:default"
    assert saved["memory_force"] is True
