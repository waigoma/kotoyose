"""新しい管理 console (/admin/ui)・旧 UI (/admin/legacy)・pool 状態 API の配信と認証。"""
from datetime import datetime, timezone
import re
from types import SimpleNamespace
from unittest.mock import AsyncMock, MagicMock, patch

import pytest
from fastapi.testclient import TestClient

from harness.app import app
from harness.config import reload_config
from harness.execution_resources import (
    AgentContainerConfig,
    CallerPolicy,
    CodexEgressLimits,
    DriverCell,
    DriverCredential,
    DriverInstall,
    NativeExecutionConfig,
)
from harness.plugins.manifest import GrantScope, PluginGrant

client = TestClient(app)
AUTH = ("harness-service", "secret-token")
VERSION_RE = re.compile(r"/admin/ui/console/([0-9a-f]{12})/")


@pytest.fixture(autouse=True)
def secured_config(tmp_path, monkeypatch):
    path = tmp_path / "config.yml"
    path.write_text("models: {}\n")
    monkeypatch.setenv("HARNESS_CONFIG", str(path))
    monkeypatch.setattr("harness.auth.API_KEY", "secret-token")
    monkeypatch.setattr("harness.auth.BASIC_AUTH_USER", "harness-service")
    reload_config()
    yield
    reload_config()


def _version() -> str:
    html = client.get("/admin/ui", auth=AUTH).text
    match = VERSION_RE.search(html)
    assert match, "console の HTML が内容ハッシュ付きの URL を含まない"
    return match.group(1)


@pytest.mark.parametrize("path", ["/admin/ui", "/admin/legacy", "/admin/pools/state", "/admin/machine"])
def test_console_pages_require_basic_auth(path):
    res = client.get(path)
    assert res.status_code == 401
    assert res.headers.get("WWW-Authenticate", "").lower().startswith("basic")


def test_console_shell_references_hashed_assets():
    res = client.get("/admin/ui", auth=AUTH)
    assert res.status_code == 200
    assert "text/html" in res.headers["content-type"]
    assert "AHS Console" in res.text
    assert "__ASSET_BASE__" not in res.text
    version = _version()
    assert f"/admin/ui/console/{version}/console.css" in res.text
    assert f"/admin/ui/console/{version}/js/main.js" in res.text


def test_console_assets_are_served_by_hash():
    version = _version()
    css = client.get(f"/admin/ui/console/{version}/console.css", auth=AUTH)
    assert css.status_code == 200
    assert "text/css" in css.headers["content-type"]
    assert "immutable" in css.headers["cache-control"]
    assert "--accent: #3fb9a6" in css.text

    module = client.get(f"/admin/ui/console/{version}/js/main.js", auth=AUTH)
    assert module.status_code == 200
    assert "parseHash" in module.text


def test_console_assets_with_a_stale_hash_are_not_found():
    res = client.get("/admin/ui/console/000000000000/console.css", auth=AUTH)
    assert res.status_code == 404


def test_console_index_template_is_not_served_as_an_asset():
    version = _version()
    res = client.get(f"/admin/ui/console/{version}/index.html", auth=AUTH)
    assert res.status_code == 404


def test_console_asset_path_cannot_leave_the_console_folder():
    version = _version()
    # 同じ版の下から、console の外にある実在のファイルを指す。ガードが無ければ配ってしまう。
    res = client.get(f"/admin/ui/console/{version}/%2e%2e/%2e%2e/routes/admin_ui.py", auth=AUTH)
    assert res.status_code == 404


def test_console_assets_require_basic_auth():
    version = _version()
    assert client.get(f"/admin/ui/console/{version}/console.css").status_code == 401


def test_legacy_admin_serves_the_old_ui_unchanged():
    res = client.get("/admin/legacy", auth=AUTH)
    assert res.status_code == 200
    assert "Harness Admin" in res.text
    assert "/admin/ui/admin.css?v=" in res.text
    assert "/admin/ui/admin.js?v=" in res.text


def test_console_sidebar_has_the_fixed_order_and_legacy_footer():
    version = _version()
    nav = client.get(f"/admin/ui/console/{version}/js/nav.js", auth=AUTH).text
    labels = ["Dashboard", "Providers", "Endpoint", "Routes", "Combos", "Aliases",
              "Prompts", "Skills", "MCPs", "Agents", "Usage", "Executions", "Machine", "Secrets"]
    positions = [nav.index(f'label: "{label}"') for label in labels]
    assert positions == sorted(positions)
    assert '"Legacy admin"' in nav
    assert 'LEGACY_HREF = "/admin/legacy"' in nav


def test_console_js_does_not_assign_innerhtml():
    version = _version()
    for name in ("main.js", "api.js", "dom.js", "format.js", "nav.js", "library.js",
                 "pages/dashboard.js", "pages/providers.js", "pages/endpoint.js",
                 "pages/routes.js", "pages/combos.js", "pages/aliases.js",
                 "pages/prompts.js", "pages/skills.js", "pages/mcps.js",
                 "pages/agents.js", "pages/usage.js", "pages/executions.js",
                 "pages/machine.js", "pages/secrets.js", "pages/placeholder.js"):
        body = client.get(f"/admin/ui/console/{version}/js/{name}", auth=AUTH).text
        assert not re.search(r"\.innerHTML\s*=", body), name


def test_console_combos_and_aliases_modules_are_referenced_and_served():
    html = client.get("/admin/ui", auth=AUTH).text
    version = _version()
    for module_path, symbol in (("js/pages/combos.js", "renderCombos"),
                                ("js/pages/aliases.js", "renderAliases")):
        url = f"/admin/ui/console/{version}/{module_path}"
        assert url in html
        res = client.get(url, auth=AUTH)
        assert res.status_code == 200
        assert "immutable" in res.headers["cache-control"]
        assert symbol in res.text

    main_js = client.get(f"/admin/ui/console/{version}/js/main.js", auth=AUTH).text
    assert "./pages/combos.js" in main_js
    assert "./pages/aliases.js" in main_js

    nav_js = client.get(f"/admin/ui/console/{version}/js/nav.js", auth=AUTH).text
    assert 'key: "combos", label: "Combos", count: "pools"' in nav_js
    assert 'key: "aliases", label: "Aliases", count: "models"' in nav_js


def test_console_library_modules_are_referenced_and_served():
    html = client.get("/admin/ui", auth=AUTH).text
    version = _version()
    for module_path, symbol in (("js/pages/prompts.js", "renderPrompts"),
                                ("js/pages/skills.js", "renderSkills"),
                                ("js/pages/mcps.js", "renderMcps"),
                                ("js/pages/agents.js", "renderAgents")):
        url = f"/admin/ui/console/{version}/{module_path}"
        assert url in html
        res = client.get(url, auth=AUTH)
        assert res.status_code == 200
        assert "immutable" in res.headers["cache-control"]
        assert symbol in res.text

    helper_res = client.get(f"/admin/ui/console/{version}/js/library.js", auth=AUTH)
    assert helper_res.status_code == 200
    assert "immutable" in helper_res.headers["cache-control"]

    main_js = client.get(f"/admin/ui/console/{version}/js/main.js", auth=AUTH).text
    for page_file in ("./pages/prompts.js", "./pages/skills.js", "./pages/mcps.js", "./pages/agents.js"):
        assert page_file in main_js

    nav_js = client.get(f"/admin/ui/console/{version}/js/nav.js", auth=AUTH).text
    assert 'key: "prompts", label: "Prompts", count: "prompt_files"' in nav_js
    assert 'key: "skills", label: "Skills", count: "skill_definitions"' in nav_js
    assert 'key: "mcps", label: "MCPs", count: "mcps"' in nav_js
    assert 'key: "agents", label: "Agents", count: "agent_definitions"' in nav_js


def test_pool_state_returns_empty_without_an_execution_service():
    res = client.get("/admin/pools/state", auth=AUTH)
    assert res.status_code == 200
    assert res.json() == {"pools": {}}


def test_console_monitor_modules_are_referenced_and_served():
    html = client.get("/admin/ui", auth=AUTH).text
    version = _version()
    for module_path, symbol in (("js/pages/usage.js", "renderUsage"),
                                ("js/pages/executions.js", "renderExecutions")):
        url = f"/admin/ui/console/{version}/{module_path}"
        assert url in html
        res = client.get(url, auth=AUTH)
        assert res.status_code == 200
        assert "immutable" in res.headers["cache-control"]
        assert symbol in res.text

    main_js = client.get(f"/admin/ui/console/{version}/js/main.js", auth=AUTH).text
    assert "./pages/usage.js" in main_js
    assert "./pages/executions.js" in main_js

    nav_js = client.get(f"/admin/ui/console/{version}/js/nav.js", auth=AUTH).text
    assert 'key: "usage", label: "Usage"' in nav_js
    assert 'key: "executions", label: "Executions"' in nav_js


def test_hourly_stats_requires_basic_auth():
    unauth = client.get("/admin/stats/hourly")
    assert unauth.status_code == 401
    assert unauth.headers.get("WWW-Authenticate", "").lower().startswith("basic")

    bearer = client.get("/admin/stats/hourly", headers={"Authorization": "Bearer secret-token"})
    assert bearer.status_code == 401

    wrong = client.get("/admin/stats/hourly", auth=("harness-service", "wrong"))
    assert wrong.status_code == 401


def test_hourly_stats_aggregates_24h_buckets():
    current_hour = datetime.now(timezone.utc).replace(minute=0, second=0, microsecond=0)
    fake_pool = MagicMock()
    fake_pool.fetch = AsyncMock(return_value=[
        {
            "hour": current_hour,
            "requests": 4,
            "successful": 3,
            "failed": 1,
            "tokens_in": 1200,
            "tokens_out": 450,
        },
    ])

    with patch("harness.interactions._get_pool", return_value=fake_pool):
        res = client.get("/admin/stats/hourly?hours=24", auth=AUTH)

    assert res.status_code == 200
    body = res.json()
    assert body["hours"] == 24
    assert len(body["items"]) == 24
    assert body["items"][-1]["hour"] == current_hour.isoformat()
    assert body["items"][-1]["requests"] == 4
    assert body["items"][-1]["successful"] == 3
    assert body["items"][-1]["failed"] == 1
    assert body["items"][-1]["tokens_in"] == 1200
    assert body["items"][-1]["tokens_out"] == 450
    assert body["items"][0]["requests"] == 0
    sql = fake_pool.fetch.await_args.args[0]
    assert "deleted_at IS NULL" in sql
    assert client.get("/admin/stats/hourly?hours=0", auth=AUTH).status_code == 422


def test_console_connect_and_settings_modules_are_referenced_and_served():
    html = client.get("/admin/ui", auth=AUTH).text
    version = _version()
    for module_path, symbol in (("js/pages/providers.js", "renderProviders"),
                                ("js/pages/endpoint.js", "renderEndpoint"),
                                ("js/pages/machine.js", "renderMachine"),
                                ("js/pages/secrets.js", "renderSecrets")):
        url = f"/admin/ui/console/{version}/{module_path}"
        assert url in html
        res = client.get(url, auth=AUTH)
        assert res.status_code == 200
        assert "immutable" in res.headers["cache-control"]
        assert symbol in res.text

    main_js = client.get(f"/admin/ui/console/{version}/js/main.js", auth=AUTH).text
    for page_file in ("./pages/providers.js", "./pages/endpoint.js", "./pages/machine.js", "./pages/secrets.js"):
        assert page_file in main_js
    assert "placeholder" not in main_js

    nav_js = client.get(f"/admin/ui/console/{version}/js/nav.js", auth=AUTH).text
    assert 'key: "providers", label: "Providers"' in nav_js
    assert 'key: "endpoint", label: "Endpoint"' in nav_js
    assert 'key: "machine", label: "Machine"' in nav_js
    assert 'key: "secrets", label: "Secrets"' in nav_js


def test_machine_endpoint_requires_basic_auth():
    unauth = client.get("/admin/machine")
    assert unauth.status_code == 401
    assert unauth.headers.get("WWW-Authenticate", "").lower().startswith("basic")

    bearer = client.get("/admin/machine", headers={"Authorization": "Bearer secret-token"})
    assert bearer.status_code == 401

    wrong = client.get("/admin/machine", auth=("harness-service", "wrong"))
    assert wrong.status_code == 401


def test_machine_endpoint_returns_empty_without_execution_service():
    res = client.get("/admin/machine", auth=AUTH)
    assert res.status_code == 200
    body = res.json()
    assert body["enabled"] is False
    assert body["drivers"] == {}
    assert body["callers"] == []
    assert body["plugins"] == []
    assert body["legacy_bearer"] is True
    assert body["sanction_enforcement"] == "off"


def test_machine_endpoint_never_leaks_tokens_or_token_env(tmp_path, monkeypatch):
    fake_secret = "super-secret-caller-token-9999"
    auth_secret = "never-read-auth-file-secret"
    monkeypatch.setenv("FAKE_CALLER_TOKEN_ENV", fake_secret)

    auth_file = tmp_path / "codex_auth.json"
    auth_file.write_text(f'{{"token": "{auth_secret}"}}\n', encoding="utf-8")

    fake_cli = tmp_path / "fake-claude"
    fake_cli.write_text("#!/bin/sh\necho 'fake-cli 1.2.3'\n", encoding="utf-8")
    fake_cli.chmod(0o755)

    exec_config = NativeExecutionConfig.model_construct(
        schema_version="1",
        legacy_bearer=False,
        image_id="sha256:" + "0" * 64,
        sanction_enforcement="agent",
        native_worker="systemd-bwrap-v1",
        callers={
            "hub": CallerPolicy(
                token_env="FAKE_CALLER_TOKEN_ENV",
                workspace_roots=[tmp_path],
                places=["isolated"],
                max_surface="write",
                agent_models=["chat-a"],
                max_seconds=60.0,
                max_memory_bytes=64 * 1024 * 1024,
                max_pids=32,
                max_cpus=1.0,
                max_concurrent=3,
            ),
        },
        drivers={
            "claude.agent-sdk": DriverInstall(
                cli_binary=fake_cli,
                credentials={"oauth": DriverCredential(mode="runtime_managed")},
            ),
            "codex.app-server": DriverInstall(
                cli_binary=tmp_path / "missing-codex",
                credentials={"codex-host": DriverCredential(mode="chatgpt_subscription", auth_file=auth_file)},
                cells={
                    "coding": DriverCell(
                        rootfs=tmp_path / "rootfs",
                        rootfs_digest="a" * 64,
                        codex_egress_limits=CodexEgressLimits(
                            version=1,
                            total_bytes=1024,
                            total_connections=4,
                            request_bytes=512,
                            response_bytes=512,
                        ),
                    ),
                },
            ),
        },
        agent_container=AgentContainerConfig(
            agent_root=str(tmp_path / "agent"),
            home_root=str(tmp_path / "home"),
            max_containers=4,
        ),
        plugins={
            "demo-plugin": PluginGrant(
                version="1.0.0",
                manifest_digest="b" * 64,
                grant=GrantScope(
                    places=["host"],
                    max_surface="read",
                    drivers=["demo.driver"],
                    routers=["demo-router"],
                ),
            ),
        },
    )
    monkeypatch.setattr(app.state, "execution_service", SimpleNamespace(config=exec_config), raising=False)

    res = client.get("/admin/machine", auth=AUTH)
    assert res.status_code == 200
    assert fake_secret not in res.text
    assert "FAKE_CALLER_TOKEN_ENV" not in res.text
    assert auth_secret not in res.text
    assert "token_env" not in res.text

    body = res.json()
    assert body["enabled"] is True
    assert body["legacy_bearer"] is False
    assert body["sanction_enforcement"] == "agent"
    assert body["native_worker"] == "systemd-bwrap-v1"
    assert body["drivers"]["claude.agent-sdk"]["cli_version"] == "fake-cli 1.2.3"
    assert body["drivers"]["codex.app-server"]["cli_version"] is None
    assert body["drivers"]["codex.app-server"]["cli_version_note"]
    assert body["drivers"]["codex.app-server"]["credentials"]["codex-host"] == {
        "mode": "chatgpt_subscription",
        "auth_file": str(auth_file),
    }
    assert body["drivers"]["codex.app-server"]["cells"]["coding"]["rootfs_digest_prefix"] == "a" * 12
    assert body["callers"] == [
        {
            "name": "hub",
            "places": ["isolated"],
            "max_surface": "write",
            "agent_models": ["chat-a"],
            "max_concurrent": 3,
            "max_seconds": 60.0,
            "max_memory_bytes": 64 * 1024 * 1024,
            "max_pids": 32,
            "max_cpus": 1.0,
        },
    ]
    assert body["agent_container"]["max_containers"] == 4
    assert body["plugins"] == [
        {
            "name": "demo-plugin",
            "version": "1.0.0",
            "loaded": False,
            "drivers": ["demo.driver"],
            "routers": ["demo-router"],
            "places": ["host"],
            "max_surface": "read",
        },
    ]
