"""Provider model discovery の契約テスト。"""

import asyncio
import json
import urllib.error
from datetime import datetime

import pytest
from fastapi.testclient import TestClient

from harness.app import app
from harness.config import reload_config
from harness.model_discovery import (
    BUNDLED_CATALOGS,
    CAPTURE_LIMIT_BYTES,
    CODEX_MODELS_CACHE_DISPLAY_PATH,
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
    """Cursor SDK の SDKModel.id から候補と取得元を返す。"""

    class FakeClient:
        closed = False

        async def aclose(self):
            self.closed = True

    client = FakeClient()

    async def fake_launch_bridge():
        return client

    async def fake_list(*, client, api_key=None):
        assert api_key == "test"
        return [type("Model", (), {"id": "cursor-fast"})(), type("Model", (), {"id": "cursor-smart"})()]

    monkeypatch.setenv("CURSOR_API_KEY", "test")
    monkeypatch.setattr("harness.model_discovery.AsyncClient.launch_bridge", fake_launch_bridge)
    monkeypatch.setattr("harness.model_discovery.AsyncCursor.models.list", fake_list)

    result = await discover_models("cursor")

    assert result["models"] == ["cursor-fast", "cursor-smart"]
    assert result["source"] == "cursor-sdk"
    assert result["warning"] is None
    assert result["error_code"] is None
    assert client.closed is True
    datetime.fromisoformat(result["fetched_at"].replace("Z", "+00:00"))


@pytest.mark.asyncio
async def test_discover_cursor_models_uses_settings_key_over_environment(monkeypatch):
    """Cursor model discovery も Settings 優先で SDK に key を渡す。"""
    from harness.config import HarnessConfig

    captured = {}

    class FakeClient:
        async def aclose(self):
            pass

    async def fake_launch_bridge():
        return FakeClient()

    async def fake_list(*, client, api_key=None):
        captured["api_key"] = api_key
        return []

    monkeypatch.setenv("CURSOR_API_KEY", "env-key")
    monkeypatch.setattr("harness.model_discovery.get_config", lambda: HarnessConfig(settings={"cursor_api_key": "settings-key"}))
    monkeypatch.setattr("harness.model_discovery.AsyncClient.launch_bridge", fake_launch_bridge)
    monkeypatch.setattr("harness.model_discovery.AsyncCursor.models.list", fake_list)
    await discover_models("cursor")
    assert captured["api_key"] == "settings-key"


@pytest.mark.asyncio
async def test_discover_cursor_models_uses_settings_key_without_environment(monkeypatch):
    """環境変数がなくても Settings の key だけでモデル一覧を取得できる。"""
    from harness.config import HarnessConfig

    captured = {}

    class FakeClient:
        async def aclose(self):
            pass

    async def fake_launch_bridge():
        return FakeClient()

    async def fake_list(*, client, api_key=None):
        captured["api_key"] = api_key
        return []

    monkeypatch.delenv("CURSOR_API_KEY", raising=False)
    monkeypatch.setattr("harness.model_discovery.get_config", lambda: HarnessConfig(settings={"cursor_api_key": "settings-key"}))
    monkeypatch.setattr("harness.model_discovery.AsyncClient.launch_bridge", fake_launch_bridge)
    monkeypatch.setattr("harness.model_discovery.AsyncCursor.models.list", fake_list)
    await discover_models("cursor")
    assert captured["api_key"] == "settings-key"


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
async def test_discover_cursor_models_timeout_is_warning(monkeypatch):
    """SDK timeout を API error にせず手入力 fallback へ変換する。"""

    async def timed_out():
        raise TimeoutError

    monkeypatch.setenv("CURSOR_API_KEY", "test")
    monkeypatch.setattr("harness.model_discovery.AsyncClient.launch_bridge", timed_out)

    result = await discover_models("cursor")

    assert result["models"] == []
    assert "timeout" in result["warning"]
    assert result["error_code"] == "timeout"


@pytest.mark.asyncio
async def test_discover_cursor_models_without_api_key_is_warning(monkeypatch):
    """Cursor SDK の認証キー未設定も手入力可能な degraded response にする。"""
    monkeypatch.delenv("CURSOR_API_KEY", raising=False)

    result = await discover_models("cursor")

    assert result["models"] == []
    assert "CURSOR_API_KEY" in result["warning"]
    assert result["error_code"] == "authentication_missing"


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


def test_claude_bundled_catalog_includes_current_opus_model():
    """Claude の bundled catalog に公式の Opus 5 model ID を含める。"""
    assert "claude-opus-5" in BUNDLED_CATALOGS["claude"]


def test_provider_models_endpoint_returns_bundled_catalog_for_gemini():
    """一覧手段を持たない gemini は常に保守的な bundled catalog を返す。"""
    response = client.get("/admin/providers/gemini/models")

    assert response.status_code == 200
    body = response.json()
    assert body["provider"] == "gemini"
    assert body["models"] == BUNDLED_CATALOGS["gemini"]
    assert body["source"] == "bundled_catalog"
    assert "account" in body["warning"]
    assert body["error_code"] is None


def test_provider_models_endpoint_forwards_runtime_endpoint(monkeypatch):
    """管理 API は Runtime Model の endpoint context を discovery 層へ渡す。"""
    captured: dict = {}

    async def fake_discover_models(
        provider, endpoint_base_url=None, endpoint_api_key_env=None
    ):
        captured.update(
            {
                "provider": provider,
                "endpoint_base_url": endpoint_base_url,
                "endpoint_api_key_env": endpoint_api_key_env,
            }
        )
        return {"provider": provider, "models": ["endpoint-model"]}

    monkeypatch.setattr("harness.routes.admin.discover_models", fake_discover_models)

    response = client.get(
        "/admin/providers/codex/models",
        params={
            "endpoint_base_url": "https://router.example/v1",
            "endpoint_api_key_env": "ROUTER_TOKEN",
        },
    )

    assert response.status_code == 200
    assert captured == {
        "provider": "codex",
        "endpoint_base_url": "https://router.example/v1",
        "endpoint_api_key_env": "ROUTER_TOKEN",
    }


@pytest.fixture
def clear_claude_auth_env(monkeypatch):
    """テストごとに ANTHROPIC_* 環境変数を既知の状態 (未設定) にリセットする。

    .env に実運用の ANTHROPIC_* が定義されている
    環境で pytest を実行しても、このテストファイルが実ネットワークへ
    出ないようにするための隔離。
    """
    for var in ("ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL"):
        monkeypatch.delenv(var, raising=False)


@pytest.mark.asyncio
async def test_discover_claude_models_without_token_falls_back_to_bundled_catalog(
    clear_claude_auth_env, monkeypatch
):
    """認証情報が一切ない場合はネットワークへ出ずに bundled catalog を返す。"""
    # _build_auth_env() は harness.config モジュール内で _get_oauth_token() を
    # 未修飾呼び出しするため、パッチ対象は harness.config 側にする必要がある
    # (harness.model_discovery 側には同名の名前は存在しない)。
    monkeypatch.setattr("harness.config._get_oauth_token", lambda: None)

    result = await discover_models("claude")

    assert result["models"] == BUNDLED_CATALOGS["claude"]
    assert result["source"] == "bundled_catalog"
    assert "認証情報" in result["warning"]
    assert result["error_code"] is None


@pytest.mark.asyncio
async def test_discover_claude_models_queries_base_url_with_both_auth_headers(
    clear_claude_auth_env, monkeypatch
):
    """Runtime Model の endpoint と token env で /models を照会する。"""
    monkeypatch.setenv("RUNTIME_ROUTER_TOKEN", "test-token")
    captured: dict = {}

    def unexpected_default_auth():
        pytest.fail("endpoint 専用 token env がある場合は標準認証を解決しない")

    async def fake_fetch_url(url, headers):
        captured["url"] = url
        captured["headers"] = headers
        return b'{"data":[{"id":"router-model-a"},{"id":"router-model-b"}]}'

    monkeypatch.setattr("harness.model_discovery._fetch_url", fake_fetch_url)
    monkeypatch.setattr("harness.model_discovery._build_auth_env", unexpected_default_auth)

    result = await discover_models(
        "claude",
        endpoint_base_url="https://9router.example.net/v1",
        endpoint_api_key_env="RUNTIME_ROUTER_TOKEN",
    )

    assert captured["url"] == "https://9router.example.net/v1/models"
    assert captured["headers"]["Authorization"] == "Bearer test-token"
    assert captured["headers"]["x-api-key"] == "test-token"
    assert result["models"] == ["router-model-a", "router-model-b"]
    assert result["source"] == "https://9router.example.net/v1/models"
    assert result["warning"] is None


@pytest.mark.asyncio
async def test_discover_claude_models_queries_api_anthropic_com_without_base_url(
    clear_claude_auth_env, monkeypatch
):
    """明示 endpoint がなければ host の ANTHROPIC_BASE_URL を無視して公式 API を照会する。"""
    monkeypatch.setenv("ANTHROPIC_API_KEY", "test-key")
    monkeypatch.setenv("ANTHROPIC_BASE_URL", "https://ignored.example/v1")
    captured: dict = {}

    async def fake_fetch_url(url, headers):
        captured["url"] = url
        captured["headers"] = headers
        return b'{"data":[{"id":"claude-sonnet-5"}]}'

    monkeypatch.setattr("harness.model_discovery._fetch_url", fake_fetch_url)

    result = await discover_models("claude")

    assert captured["url"] == "https://api.anthropic.com/v1/models"
    assert captured["headers"]["x-api-key"] == "test-key"
    assert result["models"] == ["claude-sonnet-5"]
    assert result["source"] == "https://api.anthropic.com/v1/models"


@pytest.mark.asyncio
async def test_discover_claude_models_fetch_error_falls_back_to_bundled_catalog(
    clear_claude_auth_env, monkeypatch
):
    """接続失敗時は例外の詳細を warning に漏らさず bundled catalog へ fallback する。"""
    monkeypatch.setenv("ANTHROPIC_API_KEY", "test-key")

    async def failing_fetch_url(url, headers):
        raise urllib.error.URLError("connection refused")

    monkeypatch.setattr("harness.model_discovery._fetch_url", failing_fetch_url)

    result = await discover_models("claude")

    assert result["models"] == BUNDLED_CATALOGS["claude"]
    assert result["source"] == "bundled_catalog"
    assert "connection refused" not in result["warning"]


@pytest.mark.asyncio
async def test_discover_claude_models_malformed_response_falls_back_to_bundled_catalog(
    clear_claude_auth_env, monkeypatch
):
    """CAPTURE_LIMIT_BYTES 切り詰め等で JSON が壊れた場合、CLI 経路の行分割 fallback
    (ゴミ行を model ID として拾ってしまう) を使わず、素直に bundled catalog へ fallback する。
    """
    monkeypatch.setenv("ANTHROPIC_API_KEY", "test-key")

    async def truncated_fetch_url(url, headers):
        # 途中で切れた JSON。行分割 fallback を通すとこの 1 行がそのまま
        # model ID 扱いされてしまうため、JSON parse 失敗として検出できるか検証する。
        return b'{"data":[{"id":"router-model-a"},{"id":"trunca'

    monkeypatch.setattr("harness.model_discovery._fetch_url", truncated_fetch_url)

    result = await discover_models("claude")

    assert result["models"] == BUNDLED_CATALOGS["claude"]
    assert result["source"] == "bundled_catalog"
    assert "解析" in result["warning"]


@pytest.mark.asyncio
async def test_discover_claude_models_retries_with_v1_suffix_when_base_url_lacks_it(
    clear_claude_auth_env, monkeypatch
):
    """base_url が /v1 で終わらない場合、{base}/models が失敗したら {base}/v1/models を試す。"""
    monkeypatch.setenv("ANTHROPIC_AUTH_TOKEN", "test-token")
    calls: list[str] = []

    async def fake_fetch_url(url, headers):
        calls.append(url)
        if url == "https://9router.example.net/models":
            raise urllib.error.URLError("404 not found")
        return b'{"data":[{"id":"router-model-a"}]}'

    monkeypatch.setattr("harness.model_discovery._fetch_url", fake_fetch_url)

    result = await discover_models(
        "claude", endpoint_base_url="https://9router.example.net"
    )

    assert calls == [
        "https://9router.example.net/models",
        "https://9router.example.net/v1/models",
    ]
    assert result["models"] == ["router-model-a"]
    assert result["source"] == "https://9router.example.net/v1/models"


@pytest.mark.asyncio
async def test_discover_codex_models_queries_runtime_endpoint(monkeypatch):
    """Codex は Runtime Model の endpoint と token env から候補を取得する。"""
    monkeypatch.setenv("CODEX_ROUTER_TOKEN", "codex-token")
    captured: dict = {}

    async def fake_fetch_url(url, headers):
        captured["url"] = url
        captured["headers"] = headers
        return b'{"models":[{"id":"gpt-router-a"}]}'

    monkeypatch.setattr("harness.model_discovery._fetch_url", fake_fetch_url)

    result = await discover_models(
        "codex",
        endpoint_base_url="https://router.example/v1",
        endpoint_api_key_env="CODEX_ROUTER_TOKEN",
    )

    assert captured["url"] == "https://router.example/v1/models"
    assert captured["headers"]["Authorization"] == "Bearer codex-token"
    assert result["models"] == ["gpt-router-a"]
    assert result["source"] == "https://router.example/v1/models"


@pytest.mark.asyncio
@pytest.mark.parametrize("provider", ["claude", "codex"])
async def test_runtime_endpoint_with_unknown_token_env_falls_back(
    provider, monkeypatch
):
    """未定義の token env は外部照会せず、安全な候補と警告へ fallback する。"""
    monkeypatch.delenv("MISSING_ROUTER_TOKEN", raising=False)

    async def unexpected_fetch_url(url, headers):
        pytest.fail(f"unexpected endpoint request: {url} {headers}")

    monkeypatch.setattr("harness.model_discovery._fetch_url", unexpected_fetch_url)

    result = await discover_models(
        provider,
        endpoint_base_url="https://router.example/v1",
        endpoint_api_key_env="MISSING_ROUTER_TOKEN",
    )

    assert result["models"] == BUNDLED_CATALOGS[provider]
    assert result["source"] == "bundled_catalog"
    assert "MISSING_ROUTER_TOKEN" in result["warning"]


@pytest.mark.asyncio
async def test_discover_codex_models_filters_by_visibility(monkeypatch, tmp_path):
    """visibility が list 以外 (hide 等) の内部限定モデルは候補から除外する。"""
    codex_dir = tmp_path / ".codex"
    codex_dir.mkdir()
    (codex_dir / "models_cache.json").write_text(
        json.dumps({
            "models": [
                {"slug": "gpt-5.5", "visibility": "list"},
                {"slug": "codex-auto-review", "visibility": "hide"},
                {"slug": "legacy-model"},  # visibility キー欠落 → list 扱い (旧形式互換)
            ]
        })
    )
    # Path.expanduser() は Path.home() ではなく HOME 環境変数を直接見るため、
    # monkeypatch.setattr(Path, "home", ...) では差し替わらない。
    monkeypatch.setenv("HOME", str(tmp_path))

    result = await discover_models("codex")

    assert result["models"] == ["gpt-5.5", "legacy-model"]
    assert result["source"] == CODEX_MODELS_CACHE_DISPLAY_PATH
    assert result["warning"] is None


@pytest.mark.asyncio
async def test_discover_codex_models_missing_cache_falls_back_to_bundled_catalog(
    monkeypatch, tmp_path
):
    """cache file がない場合は bundled catalog へ fallback する。"""
    # Path.expanduser() は Path.home() ではなく HOME 環境変数を直接見るため、
    # monkeypatch.setattr(Path, "home", ...) では差し替わらない。
    monkeypatch.setenv("HOME", str(tmp_path))

    result = await discover_models("codex")

    assert result["models"] == BUNDLED_CATALOGS["codex"]
    assert result["source"] == "bundled_catalog"
    assert "cache" in result["warning"]


@pytest.mark.asyncio
async def test_discover_codex_models_invalid_utf8_cache_falls_back_to_bundled_catalog(
    monkeypatch, tmp_path
):
    """非 UTF-8 の cache file は UnicodeDecodeError を握りつぶし bundled catalog へ fallback する。

    UnicodeDecodeError は ValueError のサブクラスだが JSONDecodeError ではないため、
    except 節が (OSError, json.JSONDecodeError) のままだと未捕捉のまま discover_models()
    の外へ漏れてしまう回帰を防ぐ。
    """
    codex_dir = tmp_path / ".codex"
    codex_dir.mkdir()
    (codex_dir / "models_cache.json").write_bytes(b"\xff\xfe\x00invalid-utf8")
    monkeypatch.setenv("HOME", str(tmp_path))

    result = await discover_models("codex")

    assert result["models"] == BUNDLED_CATALOGS["codex"]
    assert result["source"] == "bundled_catalog"
    assert "cache" in result["warning"]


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
