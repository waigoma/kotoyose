"""Provider model discovery の契約テスト。"""

import asyncio
from datetime import datetime

import pytest
from fastapi.testclient import TestClient

from harness.app import app
from harness.config import reload_config
from harness.model_discovery import (
    CAPTURE_LIMIT_BYTES,
    _read_limited,
    _run_command,
    discover_models,
)


client = TestClient(app)


@pytest.mark.asyncio
async def test_run_command_returns_real_stdout_and_stderr():
    """mock では隠れる subprocess 成功経路の戻り値を実 process で検証する。"""
    return_code, stdout, stderr = await _run_command(
        "/bin/sh", "-c", "printf model-a; printf warning >&2"
    )

    assert return_code == 0
    assert stdout == b"model-a"
    assert stderr == b"warning"


@pytest.fixture(autouse=True)
def isolated_config(tmp_path, monkeypatch):
    """認証状態と設定ファイルをテストごとに分離する。"""
    path = tmp_path / "config.yml"
    path.write_text("models: {}\n")
    monkeypatch.setenv("HARNESS_CONFIG", str(path))
    monkeypatch.setattr("harness.auth.API_KEY", None)
    reload_config()
    yield path
    reload_config()


@pytest.mark.asyncio
async def test_discover_cursor_models_from_json(monkeypatch):
    """Cursor CLI の JSON 出力から候補と取得元を返す。"""

    async def fake_run(*command):
        assert command == ("cursor-agent", "models")
        return 0, b'{"models":[{"id":"cursor-fast"},"cursor-smart"]}', b""

    monkeypatch.setattr("harness.model_discovery._run_command", fake_run)

    result = await discover_models("cursor")

    assert result["models"] == ["cursor-fast", "cursor-smart"]
    assert result["source"] == "cursor-agent models"
    assert result["warning"] is None
    assert result["error_code"] is None
    datetime.fromisoformat(result["fetched_at"].replace("Z", "+00:00"))


@pytest.mark.asyncio
async def test_discover_models_command_failure_is_warning(monkeypatch):
    """CLI 障害時も手入力を妨げない正常レスポンスを返す。"""

    async def missing_command(*command):
        raise FileNotFoundError(command[0])

    monkeypatch.setattr("harness.model_discovery._run_command", missing_command)

    result = await discover_models("antigravity")

    assert result["models"] == []
    assert result["source"] == "agy models"
    assert result["warning"] == (
        "モデル一覧を取得できませんでした。Model ID を手入力してください。"
    )
    assert result["error_code"] == "command_not_found"


@pytest.mark.asyncio
async def test_discover_models_timeout_is_warning(monkeypatch):
    """CLI timeout を API error にせず手入力 fallback へ変換する。"""

    async def timed_out(*command):
        raise TimeoutError

    monkeypatch.setattr("harness.model_discovery._run_command", timed_out)

    result = await discover_models("cursor")

    assert result["models"] == []
    assert "timeout" in result["warning"]
    assert result["error_code"] == "timeout"


@pytest.mark.asyncio
async def test_discover_models_nonzero_exit_is_warning(monkeypatch):
    """CLI の非 0 終了と標準エラーを警告として返す。"""

    async def unauthenticated(*command):
        return 1, b"", b"authentication required"

    monkeypatch.setattr("harness.model_discovery._run_command", unauthenticated)

    result = await discover_models("antigravity")

    assert result["models"] == []
    assert result["warning"] == (
        "モデル一覧の取得に失敗しました。Model ID を手入力してください。"
    )
    assert "authentication required" not in result["warning"]
    assert result["error_code"] == "nonzero_exit"


@pytest.mark.parametrize(
    ("provider", "expected_model"),
    [
        ("claude", "claude-sonnet-5"),
        ("codex", "gpt-5.1-codex"),
        ("gemini", "gemini-2.5-flash"),
    ],
)
def test_provider_models_endpoint_returns_bundled_catalog(provider, expected_model):
    """list command がない Provider は保守的な bundled catalog を返す。"""
    response = client.get(f"/admin/providers/{provider}/models")

    assert response.status_code == 200
    body = response.json()
    assert body["provider"] == provider
    assert body["models"] == [expected_model]
    assert body["source"] == "bundled_catalog"
    assert "account" in body["warning"]
    assert body["error_code"] is None


def test_provider_models_endpoint_rejects_unknown_provider():
    """未対応 Provider は設定ミスを隠さず 404 にする。"""
    response = client.get("/admin/providers/unknown/models")

    assert response.status_code == 404


def test_v1_models_still_returns_preset_ids(isolated_config):
    """互換 API は discovery 候補ではなく従来の preset ID を返す。"""
    isolated_config.write_text(
        "models:\n"
        "  coding:\n"
        "    provider: cursor\n"
        "    model: cursor-smart\n"
        "  review:\n"
        "    provider: claude\n"
        "    model: claude-review\n"
    )
    reload_config()

    response = client.get("/v1/models")

    assert response.status_code == 200
    assert [item["id"] for item in response.json()["data"]] == ["coding", "review"]


@pytest.mark.asyncio
async def test_stream_capture_is_bounded_while_input_is_drained():
    """巨大な CLI 出力を最後まで drain しても保持量は上限を超えない。"""
    reader = asyncio.StreamReader()
    reader.feed_data(b"a" * CAPTURE_LIMIT_BYTES)
    reader.feed_data(b"secret" * CAPTURE_LIMIT_BYTES)
    reader.feed_eof()

    captured = await _read_limited(reader)

    assert len(captured) == CAPTURE_LIMIT_BYTES
    assert await reader.read() == b""
