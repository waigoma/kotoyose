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
from harness.session import session_cache_identities, session_last_used, sessions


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
    """ヘッダなし + preset.fixed_conversation_key 設定 → 固定キーで get_or_resume_client が呼ばれる。"""
    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(fixed_conversation_key="airi:default"),
        patch("harness.routes.chat.get_or_resume_client") as mock_resume,
        patch(
            "harness.routes.chat.ask_claude",
            new=AsyncMock(return_value=("ok", None, None)),
        ),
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

    assert resp.status_code == 200
    # preset 由来の固定キーで get_or_resume_client が呼ばれていること
    mock_resume.assert_awaited_once()
    args, _kwargs = mock_resume.call_args
    assert args[0] == "airi:default"


@pytest.mark.asyncio
async def test_header_overrides_fixed_conversation_key():
    """ヘッダがあれば preset.fixed_conversation_key より優先される (ヘッダ値で get_or_resume_client)。"""
    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(fixed_conversation_key="airi:default"),
        patch("harness.routes.chat.get_or_resume_client") as mock_resume,
        patch(
            "harness.routes.chat.ask_claude",
            new=AsyncMock(return_value=("ok", None, None)),
        ),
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
                headers={"X-Conversation-Key": "explicit:override"},
            )

    assert resp.status_code == 200
    mock_resume.assert_awaited_once()
    args, _kwargs = mock_resume.call_args
    # ヘッダ由来の値が採用される (preset の固定キーは使われない)
    assert args[0] == "explicit:override"


@pytest.mark.asyncio
async def test_no_header_no_fixed_key_falls_back_to_v2_hash():
    """ヘッダなし + preset.fixed_conversation_key=None → messages ハッシュ由来 lookup_key で get_or_resume_client。"""
    with (
        patch("harness.auth.API_KEY", None),
        _patch_preset(fixed_conversation_key=None),
        patch("harness.routes.chat.get_or_resume_client") as mock_resume,
        patch(
            "harness.routes.chat.ask_claude",
            new=AsyncMock(return_value=("ok", None, None)),
        ),
        patch("harness.routes.chat._rotate_hash_key", new=AsyncMock()),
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

    assert resp.status_code == 200
    mock_resume.assert_awaited_once()
    # 単一メッセージ (履歴なし) → lookup_key は None → get_or_resume_client(None, model) が呼ばれる
    args, _kwargs = mock_resume.call_args
    assert args[0] is None  # lookup_key=None (single message, no history)


# ── /admin/sessions/clear エンドポイント ───────────────────────────────


@pytest.fixture
def clean_admin(tmp_path, monkeypatch):
    """admin ルート系テスト用: 隔離 config + 認証バイパス + sessions dict をクリア。"""
    path = tmp_path / "config.yml"
    path.write_text("models: {}\n")
    monkeypatch.setenv("HARNESS_CONFIG", str(path))
    monkeypatch.setattr("harness.auth.API_KEY", None)
    reload_config()
    sessions.clear()
    session_cache_identities.clear()
    session_last_used.clear()
    yield
    sessions.clear()
    session_cache_identities.clear()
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


# ── /admin/sessions/delete エンドポイント (soft-delete) ────────────────


def test_delete_session_calls_soft_delete(clean_admin):
    """soft_delete_session が呼ばれ件数が返る。"""
    with (
        patch("harness.routes.admin.soft_delete_session", new=AsyncMock(return_value=3)),
        patch("harness.routes.admin.lookup_session", new=AsyncMock(return_value=None)),
    ):
        client = TestClient(app)
        res = client.post(
            "/admin/sessions/delete",
            json={"conversation_key": "airi:default", "claude_session_id": "sess_old"},
        )
    assert res.status_code == 200
    body = res.json()
    assert body["status"] == "ok"
    assert body["interactions_marked_deleted"] == 3
    assert body["active_session_cleared"] is False
    assert body["client_disconnected"] is False
    assert body["claude_session_id"] == "sess_old"


def test_delete_session_active_match_disconnects_client(clean_admin):
    """active な session_id と一致するなら client 切断 + DB 行削除も走る。"""
    from harness.session import sessions, session_last_used

    fake_client = MagicMock()
    fake_client.disconnect = AsyncMock()
    sessions["airi:default"] = fake_client
    session_last_used["airi:default"] = 12345.0

    with (
        patch("harness.routes.admin.soft_delete_session", new=AsyncMock(return_value=2)),
        patch("harness.routes.admin.lookup_session", new=AsyncMock(return_value="sess_active")),
        patch("harness.routes.admin.delete_session", new=AsyncMock(return_value=True)),
    ):
        client = TestClient(app)
        res = client.post(
            "/admin/sessions/delete",
            json={"conversation_key": "airi:default", "claude_session_id": "sess_active"},
        )
    assert res.status_code == 200
    body = res.json()
    assert body["interactions_marked_deleted"] == 2
    assert body["active_session_cleared"] is True
    assert body["client_disconnected"] is True
    assert body["db_session_deleted"] is True
    fake_client.disconnect.assert_awaited_once()
    assert "airi:default" not in sessions
    assert "airi:default" not in session_last_used


def test_delete_session_matches_active_non_claude_runtime(clean_admin):
    """provider を問わず表示中の runtime session を active session として削除する。"""
    fake_client = MagicMock()
    fake_client.disconnect = AsyncMock()
    sessions["codex:task"] = fake_client
    lookup = AsyncMock(return_value="thread_codex")

    with (
        patch("harness.routes.admin.soft_delete_session", new=AsyncMock(return_value=1)),
        patch("harness.routes.admin.lookup_session", new=lookup),
        patch("harness.routes.admin.delete_session", new=AsyncMock(return_value=True)),
    ):
        client = TestClient(app)
        res = client.post(
            "/admin/sessions/delete",
            json={
                "conversation_key": "codex:task",
                "runtime_session_id": "thread_codex",
                "provider": "codex",
            },
        )

    assert res.status_code == 200
    assert res.json()["active_session_cleared"] is True
    lookup.assert_awaited_once_with("codex:task", provider="codex")
    fake_client.disconnect.assert_awaited_once()


def test_delete_session_old_id_does_not_clear_active(clean_admin):
    """古い session_id 削除は active な session を触らない。"""
    from harness.session import sessions

    fake_client = MagicMock()
    fake_client.disconnect = AsyncMock()
    sessions["airi:default"] = fake_client

    with (
        patch("harness.routes.admin.soft_delete_session", new=AsyncMock(return_value=5)),
        patch("harness.routes.admin.lookup_session", new=AsyncMock(return_value="sess_active_now")),
    ):
        client = TestClient(app)
        res = client.post(
            "/admin/sessions/delete",
            json={"conversation_key": "airi:default", "claude_session_id": "sess_OLD_archived"},
        )
    assert res.status_code == 200
    body = res.json()
    assert body["interactions_marked_deleted"] == 5
    assert body["active_session_cleared"] is False
    assert body["client_disconnected"] is False
    fake_client.disconnect.assert_not_awaited()
    assert "airi:default" in sessions  # active のまま


def test_delete_session_disconnect_failure_returns_error(clean_admin):
    """active session の disconnect 失敗時は disconnect_error が返る。"""
    from harness.session import sessions

    fake_client = MagicMock()
    fake_client.disconnect = AsyncMock(side_effect=ConnectionError("kaboom"))
    sessions["airi:default"] = fake_client

    with (
        patch("harness.routes.admin.soft_delete_session", new=AsyncMock(return_value=1)),
        patch("harness.routes.admin.lookup_session", new=AsyncMock(return_value="sess_active")),
        patch("harness.routes.admin.delete_session", new=AsyncMock(return_value=True)),
    ):
        client = TestClient(app)
        res = client.post(
            "/admin/sessions/delete",
            json={"conversation_key": "airi:default", "claude_session_id": "sess_active"},
        )
    assert res.status_code == 200
    body = res.json()
    assert body["client_disconnected"] is False
    assert body["disconnect_error"] is not None
    assert "kaboom" in body["disconnect_error"]
    assert body["active_session_cleared"] is True  # active match 自体は成立
    assert "airi:default" not in sessions


def test_delete_session_empty_key_returns_400(clean_admin):
    """空 key は 400。"""
    client = TestClient(app)
    res = client.post(
        "/admin/sessions/delete",
        json={"conversation_key": "   ", "claude_session_id": "sid"},
    )
    assert res.status_code == 400


def test_delete_session_null_session_id_allowed(clean_admin):
    """claude_session_id 省略 (NULL) も受け付ける (legacy 行の削除用)。"""
    with (
        patch("harness.routes.admin.soft_delete_session", new=AsyncMock(return_value=2)) as mock_soft,
        patch("harness.routes.admin.lookup_session", new=AsyncMock(return_value=None)),
    ):
        client = TestClient(app)
        res = client.post(
            "/admin/sessions/delete",
            json={"conversation_key": "legacy:key"},
        )
    assert res.status_code == 200
    assert res.json()["interactions_marked_deleted"] == 2
    # session_id=None で legacy の ID 未記録行を対象にする
    mock_soft.assert_awaited_once_with("legacy:key", None, provider=None)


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
                "model": "claude-sonnet-5",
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
