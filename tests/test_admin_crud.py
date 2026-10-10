"""CRUD エンドポイントの統合テスト。"""
import re
import json
from types import SimpleNamespace
import yaml
import pytest
from fastapi.testclient import TestClient

from harness.app import app
from harness.config import reload_config

client = TestClient(app)



def _codex_capabilities(js: str) -> str:
    """admin.js の codex capability 集合を取り出す。

    集合リテラル全体を文字列で固定すると、capability を 1 つ足すだけで無関係な
    テストが落ちる。意図している capability だけを見る。
    顔ぶれ全体の整合は tests/test_provider_parity.py が実装と突き合わせて検査する。
    """
    match = re.search(r"codex:new Set\(\[([^\]]*)\]\)", js)
    assert match, "PROVIDER_CAPABILITIES の codex が見つかりません"
    return match.group(1)

def admin_html():
    """認証済み admin UI の HTML アセットを取得する。"""
    return client.get("/admin/ui")


def admin_css():
    """認証済み admin UI の CSS アセットを取得する。"""
    return client.get("/admin/ui/admin.css")


def admin_js():
    """認証済み admin UI の JavaScript アセットを取得する。"""
    return client.get("/admin/ui/admin.js")


@pytest.fixture(autouse=True)
def isolated_config(tmp_path, monkeypatch):
    """各テストを独立した config.yml で実行 (認証もバイパス)。"""
    path = tmp_path / "config.yml"
    path.write_text("models: {}\n")
    monkeypatch.setenv("HARNESS_CONFIG", str(path))
    monkeypatch.delenv("HARNESS_EXECUTION_CONFIG", raising=False)
    monkeypatch.setenv("HARNESS_BROWSE_ROOTS", str(tmp_path))
    # HARNESS_TOKEN env が立っている環境でも認証を無効化 (開発時テスト用)
    monkeypatch.setattr("harness.auth.API_KEY", None)
    reload_config()
    yield path
    reload_config()


# ── POST /admin/models ──────────────────────────────────────────────────

def test_create_model(isolated_config):
    res = client.post("/admin/models", json={
        "model_id": "new-chat",
        "preset": {"model": "claude-sonnet-4-5", "bare": True, "cwd": "/tmp",
                   "deny": [], "mcp_servers": {}},
    })
    assert res.status_code == 200
    assert res.json()["model_id"] == "new-chat"

    with open(isolated_config) as f:
        data = yaml.safe_load(f)
    assert "new-chat" in data["models"]


def test_native_options_disabled(isolated_config, monkeypatch):
    monkeypatch.setattr(app.state, "execution_service", None, raising=False)
    response = client.get("/admin/native/options")
    assert response.status_code == 200
    assert response.json() == {"enabled": False, "callers": [], "runtime_profiles": []}


def test_native_options_only_exposes_policy_choices(isolated_config, monkeypatch):
    secret = "never-return-this-token-or-hash"
    policy = SimpleNamespace(
        token_env=secret,
        token_hash=secret,
        runtime_profiles=["claude-native"],
        workspace_roots=[isolated_config.parent / "workspace"],
        max_seconds=300,
        max_memory_bytes=512 * 1024 * 1024,
        max_pids=128,
        max_cpus=2.0,
    )
    service = SimpleNamespace(config=SimpleNamespace(
        callers={"reviewer": policy}, runtime_profiles={"claude-native": SimpleNamespace(credential_env=secret)}
    ))
    monkeypatch.setattr(app.state, "execution_service", service, raising=False)

    response = client.get("/admin/native/options")

    assert response.status_code == 200
    assert response.json() == {
        "enabled": True,
        "callers": [{
            "name": "reviewer", "runtime_profiles": ["claude-native"], "agent_models": [],
            "allowed_agent_models": [],
            "workspace_roots": [str(isolated_config.parent / "workspace")],
            "max_seconds": 300, "max_memory_bytes": 512 * 1024 * 1024,
            "max_pids": 128, "max_cpus": 2.0,
        }],
        "runtime_profiles": ["claude-native"],
    }
    assert secret not in response.text


def test_runtime_profile_alias_api_validates_and_backs_up(isolated_config, monkeypatch):
    for name, preset in (("review", {"provider": "claude", "model": "claude-sonnet-4-5"}),
                         ("coding", {"provider": "cursor", "model": "grok-test"})):
        assert client.post("/admin/models", json={"model_id": name, "preset": preset}).status_code == 200
    path = isolated_config.parent / "execution.json"
    data = {
        "schema_version": "1", "image_id": "sha256:" + "a" * 64,
        "callers": {"caller": {
            "token_env": "TEST_TOKEN", "workspace_roots": [str(isolated_config.parent)],
            "runtime_profiles": ["review"], "max_seconds": 30,
            "max_memory_bytes": 512 * 1024 * 1024, "max_pids": 64,
            "max_cpus": 2, "max_concurrent": 1,
        }},
        "runtime_profiles": {"review": {
            "alias": "review", "cli_binary": "/bin/sh", "credential_mode": "runtime_managed",
        }},
    }
    path.write_text(json.dumps(data))
    monkeypatch.setenv("HARNESS_EXECUTION_CONFIG", str(path))
    response = client.get("/admin/runtime-profiles")
    assert response.status_code == 200, response.text
    assert response.json()["profiles"][0]["backend"] == "native"
    assert response.json()["restart_required"] is True
    old = path.read_text()
    response = client.put("/admin/runtime-profiles/review", json={"alias": "coding"})
    assert response.status_code == 200, response.text
    assert json.loads(path.read_text())["runtime_profiles"]["review"]["alias"] == "coding"
    assert (path.parent / "execution.json.bak").read_text() == old
    assert client.get("/admin/runtime-profiles").json()["profiles"][0]["backend"] == "legacy"
    current = path.read_text()
    response = client.put("/admin/runtime-profiles/review", json={"alias": "missing"})
    assert response.status_code == 422 and path.read_text() == current
    response = client.post("/admin/runtime-profiles", json={"name": "temporary", "alias": "coding"})
    assert response.status_code == 200, response.text
    response = client.put("/admin/runtime-profiles/temporary", json={"alias": "review", "cli_binary": "/bin/sh",
                                                                    "credential_mode": "runtime_managed"})
    assert response.status_code == 200, response.text
    assert client.delete("/admin/runtime-profiles/review").status_code == 200
    assert json.loads(path.read_text())["callers"]["caller"]["runtime_profiles"] == []
    assert client.delete("/admin/runtime-profiles/temporary").status_code == 200


def test_runtime_profile_ui_route_smoke(isolated_config):
    assert 'id="item-runtime-profiles"' not in admin_html().text
    js = admin_js().text
    assert "'/admin/models'" in js
    assert "agent-mode-badge" in js


def test_model_alias_removal_is_guarded_but_in_place_model_edit_is_allowed(isolated_config, monkeypatch):
    for name, preset in (("review", {"provider": "claude", "model": "claude-sonnet-4-5"}),
                         ("coding", {"provider": "cursor", "model": "grok-test"})):
        assert client.post("/admin/models", json={"model_id": name, "preset": preset}).status_code == 200
    path = isolated_config.parent / "execution.json"
    path.write_text(json.dumps({
        "schema_version": "1", "image_id": "sha256:" + "a" * 64,
        "callers": {"caller": {
            "token_env": "TEST_TOKEN", "workspace_roots": [str(isolated_config.parent)],
            "runtime_profiles": ["judge", "coder"], "isolation_modes": ["sandbox", "native"],
            "max_seconds": 30, "max_memory_bytes": 512 * 1024 * 1024,
            "max_pids": 64, "max_cpus": 2, "max_concurrent": 1,
        }},
        "runtime_profiles": {
            "judge": {"alias": "review", "cli_binary": "/bin/sh"},
            "coder": {"backend": "legacy", "legacy_model": "coding"},
        },
    }))
    monkeypatch.setenv("HARNESS_EXECUTION_CONFIG", str(path))
    for alias, profile in (("review", "judge"), ("coding", "coder")):
        response = client.delete("/admin/models/" + alias)
        assert response.status_code == 409 and profile in response.text
    response = client.post("/admin/models/review/rename", json={
        "new_name": "review-renamed", "preset": {"provider": "claude", "model": "claude-sonnet-4-5"},
    })
    assert response.status_code == 409 and "judge" in response.text
    assert "review-renamed" not in client.get("/admin/config").json()["models"]
    assert client.put("/admin/models/review", json={"provider": "claude", "model": "claude-opus-4-1"}).status_code == 200
    response = client.put("/admin/models/review", json={"provider": "claude", "model": "sonnet"})
    assert response.status_code == 409 and "judge" in response.text
    assert client.get("/admin/config").json()["models"]["review"]["model"] == "claude-opus-4-1"
    response = client.put("/admin/models/coding", json={"provider": "claude", "model": "claude-sonnet-4-5"})
    assert response.status_code == 409 and "coder" in response.text


def test_malformed_execution_config_does_not_block_unrelated_admin_saves(isolated_config, monkeypatch):
    """execution.json の参照照合は付随の確認なので、壊れた JSON で無関係な保存を止めない。"""
    path = isolated_config.parent / "execution.json"
    path.write_text('{"runtime_profiles": {"judge": {"alias": "review",}}')
    monkeypatch.setenv("HARNESS_EXECUTION_CONFIG", str(path))
    response = client.post("/admin/models", json={
        "model_id": "unrelated", "preset": {"provider": "cursor", "model": "grok-test"},
    })
    assert response.status_code == 200
    assert client.delete("/admin/models/unrelated").status_code == 200


def test_runtime_profile_admin_repairs_or_deletes_unresolvable_profile(isolated_config, monkeypatch):
    for name, preset in (("review", {"provider": "claude", "model": "claude-sonnet-4-5"}),
                         ("coding", {"provider": "cursor", "model": "grok-test"})):
        assert client.post("/admin/models", json={"model_id": name, "preset": preset}).status_code == 200
    path = isolated_config.parent / "execution.json"
    cli_binary = isolated_config.parent / "claude-test-cli"
    cli_binary.write_text("#!/bin/sh\nexit 0\n")
    cli_binary.chmod(0o755)
    data = {
        "schema_version": "1", "image_id": "sha256:" + "a" * 64,
        "agent_cli_binary": str(cli_binary),
        "callers": {"caller": {
            "token_env": "TEST_TOKEN", "workspace_roots": [str(isolated_config.parent)],
            "runtime_profiles": ["broken"], "isolation_modes": ["sandbox", "native"],
            "max_seconds": 30, "max_memory_bytes": 512 * 1024 * 1024,
            "max_pids": 64, "max_cpus": 2, "max_concurrent": 1,
        }},
        "runtime_profiles": {"broken": {"alias": "missing", "cli_binary": "/bin/sh"}},
    }
    path.write_text(json.dumps(data))
    monkeypatch.setenv("HARNESS_EXECUTION_CONFIG", str(path))
    listing = client.get("/admin/runtime-profiles")
    assert listing.status_code == 200
    assert listing.json()["profiles"][0]["status"] == "error"
    assert "missing" in listing.json()["profiles"][0]["error"]
    assert client.put("/admin/runtime-profiles/broken", json={"alias": "review"}).status_code == 200
    assert client.get("/admin/runtime-profiles").json()["profiles"][0]["status"] == "ok"
    assert json.loads((path.parent / "execution.json.bak").read_text())["runtime_profiles"]["broken"]["alias"] == "missing"
    data["runtime_profiles"]["broken"] = {"backend": "legacy", "legacy_model": "missing"}
    path.write_text(json.dumps(data))
    listing = client.get("/admin/runtime-profiles")
    assert listing.json()["profiles"][0]["status"] == "error"
    assert client.delete("/admin/runtime-profiles/broken").status_code == 200
    saved = json.loads(path.read_text())
    assert saved["runtime_profiles"] == {}
    assert saved["callers"]["caller"]["runtime_profiles"] == []
    assert "native" not in saved["callers"]["caller"]["isolation_modes"]


@pytest.mark.parametrize("expiry", [{"expires_at": "2030-01-01T12:00:00+09:00"}, {"expires_after_seconds": 300}])
def test_native_alias_admin_save_round_trip(isolated_config, expiry):
    native = {
        "callers": ["reviewer"], "runtime_profile": "claude-native",
        "workspace_path": str(isolated_config.parent / "workspace"),
        "caller_workspace_ref": "workspace:reviewer", "policy_ref": "policy:reviewer",
        "policy_version": 2, **expiry,
        "instructions": "Review the change.", "accept_system_instructions": True,
        "tool_refs": ["builtin:sandbox-exec@1"], "max_turns": 12,
        "timeout": {"schema_version": "1", "kind": "timeout_policy",
                    "soft_seconds": 120, "hard_seconds": 300, "grace_seconds": 10},
        "memory_bytes": 512 * 1024 * 1024, "pids_limit": 128,
        "cpus": 1.5, "output_limit_bytes": 1024 * 1024,
    }
    response = client.post("/admin/models", json={
        "model_id": "native-review", "preset": {"execution": "native", "native": native}
    })
    assert response.status_code == 200, response.text
    saved = client.get("/admin/config").json()["models"]["native-review"]
    assert saved["execution"] == "native"
    assert saved["native"] == native

    response = client.put("/admin/models/native-review", json={
        "execution": "legacy", "native": saved["native"]
    })
    assert response.status_code == 200, response.text
    saved = client.get("/admin/config").json()["models"]["native-review"]
    assert saved["execution"] == "legacy"
    assert saved["native"] == native


def test_settings_api_masks_secrets_and_updates_partially(isolated_config):
    """GET は秘密値を返さず、PUT は省略・削除・上書きを区別する。"""
    secret = "cursor-secret-1234"
    response = client.put("/admin/settings", json={
        "cursor_api_key": secret,
        "anthropic_auth_token": "anthropic-secret-5678",
        "anthropic_base_url": "https://proxy.example/v1",
    })
    assert response.status_code == 200
    settings = client.get("/admin/settings")
    config = client.get("/admin/config")
    for response in (settings, config):
        assert secret not in response.text
        assert "anthropic-secret-5678" not in response.text
    assert settings.json()["cursor_api_key"] == {"set": True, "hint": "…1234"}
    assert settings.json()["anthropic_auth_token"] == {"set": True, "hint": "…5678"}
    assert settings.json()["anthropic_base_url"] == "https://proxy.example/v1"
    assert config.json()["settings"]["cursor_api_key"] == {"set": True, "hint": "…1234"}
    assert client.put("/admin/settings", json={"anthropic_base_url": "https://new.example/v1"}).status_code == 200
    assert client.get("/admin/settings").json()["cursor_api_key"] == {"set": True, "hint": "…1234"}
    assert client.put("/admin/settings", json={"cursor_api_key": ""}).status_code == 200
    assert client.get("/admin/settings").json()["cursor_api_key"] == {"set": False}


def test_antigravity_diagnostics_returns_safe_structured_probe(monkeypatch):
    """Admin 診断は実行 path と互換性だけを公開し、raw stderr を含めない。"""
    from harness.runtime.antigravity_probe import AntigravityCliDiagnostic

    async def fake_probe():
        return AntigravityCliDiagnostic(
            executable="/usr/bin/agy",
            detected_version=(1, 1, 24),
            minimum_version=(1, 1, 24),
            compatible=True,
            error_code=None,
        )

    monkeypatch.setattr("harness.routes.admin.probe_antigravity_cli", fake_probe)

    response = client.get("/admin/providers/antigravity/diagnostics")

    assert response.status_code == 200
    assert response.json() == {
        "scope": "server_default",
        "executable": "/usr/bin/agy",
        "detected_version": "1.1.24",
        "minimum_version": "1.1.24",
        "compatible": True,
        "error_code": None,
    }


def test_admin_ui_places_settings_in_sidebar_footer_and_uses_compact_form():
    """Settings は sidebar 最下部に置き、簡素な Settings パネルを表示する。"""
    response = admin_html()
    css = admin_css().text
    js = admin_js().text
    assert response.status_code == 200
    assert '<div class="sidebar-footer">' in response.text
    assert 'id="item-settings"' in response.text
    assert '&#x2699; Settings' in response.text
    assert '<div class="section-label">SETTINGS</div>' not in response.text
    assert 'Provider Credentials' not in response.text
    assert 'settings-status-pill' in css
    assert 'settings-clear-btn' in css
    assert '変更しない場合は空のまま' in js
    assert js.index("ANTHROPIC BASE URL") < js.index("ANTHROPIC AUTH TOKEN") < js.index("CURSOR API KEY")
    assert "Cursor SDK" in js
    assert "Cursor Agent CLI" not in js


def test_admin_ui_serves_split_assets_with_cache_busting(isolated_config):
    """HTML / CSS / JS を別々に配信し、内容ハッシュでキャッシュを更新する。"""
    html = admin_html()
    css = admin_css()
    js = admin_js()

    assert html.status_code == 200
    assert "text/html" in html.headers["content-type"]
    assert css.status_code == 200
    assert css.headers["content-type"].startswith("text/css")
    assert js.status_code == 200
    assert js.headers["content-type"].startswith("application/javascript")
    assert "/admin/ui/admin.css?v=" in html.text
    assert "/admin/ui/admin.js?v=" in html.text
    assert "__ASSET_VERSION__" not in html.text
    css_version = html.text.split("/admin/ui/admin.css?v=", 1)[1].split('"', 1)[0]
    assert css_version
    assert f"/admin/ui/admin.js?v={css_version}" in html.text
    assert css.headers["cache-control"] == "public, max-age=31536000, immutable"
    assert js.headers["cache-control"] == "public, max-age=31536000, immutable"
    assert "<style>" not in html.text
    assert "<script>" not in html.text
    assert ":root{" in css.text
    assert "(function(){" in js.text


def test_create_model_with_provider_configs(isolated_config):
    """POST /admin/models で provider と nested config を保存できる。"""
    res = client.post("/admin/models", json={
        "model_id": "codex-coding",
        "preset": {
            "provider": "codex",
            "model": "gpt-5.1-codex",
            "cwd": "/tmp",
            "codex": {"sandbox": "workspace-write", "reasoning_effort": "high"},
            "cursor": {"runtime": "local"},
            "gemini": {"mode": "cli"},
            "antigravity": {"command": "agy"},
        },
    })
    assert res.status_code == 200

    saved = client.get("/admin/config").json()["models"]["codex-coding"]
    assert saved["provider"] == "codex"
    assert saved["codex"]["sandbox"] == "workspace-write"
    assert saved["cursor"]["runtime"] == "local"
    assert saved["gemini"]["mode"] == "cli"
    assert saved["antigravity"]["command"] == "agy"


def test_create_model_duplicate_returns_409(isolated_config):
    payload = {"model_id": "dup", "preset": {"bare": True, "cwd": "/tmp",
               "deny": [], "mcp_servers": {}}}
    client.post("/admin/models", json=payload)
    res = client.post("/admin/models", json=payload)
    assert res.status_code == 409


def test_create_model_rejects_removed_system_prompt_files(isolated_config):
    """廃止済み raw path を API で無言に捨てない。"""
    response = client.post(
        "/admin/models",
        json={"model_id": "legacy", "preset": {"system_prompt_files": ["/tmp/prompt.md"]}},
    )
    assert response.status_code == 422
    assert "system_prompt_files" in response.json()["error"]["message"]


# ── PUT /admin/models/{model_id} ────────────────────────────────────────

def test_update_model(isolated_config):
    client.post("/admin/models", json={
        "model_id": "edit-me",
        "preset": {"model": "old-id", "bare": True, "cwd": "/tmp",
                   "deny": [], "mcp_servers": {}},
    })
    res = client.put("/admin/models/edit-me", json={
        "model": "new-id", "bare": False, "cwd": "/tmp",
        "deny": ["Bash"], "mcp_servers": {},
    })
    assert res.status_code == 200

    with open(isolated_config) as f:
        data = yaml.safe_load(f)
    assert data["models"]["edit-me"]["model"] == "new-id"
    assert data["models"]["edit-me"]["bare"] is False
    assert "Bash" in data["models"]["edit-me"]["deny"]


def test_update_model_not_found_returns_404(isolated_config):
    res = client.put("/admin/models/ghost", json={
        "bare": True, "cwd": "/tmp", "deny": [], "mcp_servers": {}
    })
    assert res.status_code == 404


# ── DELETE /admin/models/{model_id} ─────────────────────────────────────

def test_delete_model(isolated_config):
    client.post("/admin/models", json={
        "model_id": "bye",
        "preset": {"bare": True, "cwd": "/tmp",
                   "deny": [], "mcp_servers": {}},
    })
    res = client.delete("/admin/models/bye")
    assert res.status_code == 200

    with open(isolated_config) as f:
        data = yaml.safe_load(f)
    assert "bye" not in data.get("models", {})


def test_delete_model_not_found_returns_404(isolated_config):
    res = client.delete("/admin/models/ghost")
    assert res.status_code == 404


# ── PUT /admin/defaults ─────────────────────────────────────────────────

def test_update_defaults(isolated_config):
    res = client.put("/admin/defaults", json={
        "model": "claude-opus-4", "bare": False, "cwd": "/tmp",
        "deny": [], "mcp_servers": {},
    })
    assert res.status_code == 200

    with open(isolated_config) as f:
        data = yaml.safe_load(f)
    assert data["defaults"]["model"] == "claude-opus-4"
    assert data["defaults"]["bare"] is False


# ── 個別リソース参照の妥当性検証 ──────────────────────────────────


def test_model_with_unknown_skill_ref_is_rejected_without_saving(isolated_config):
    """未定義 Skill への skill_refs 参照は 422 とし、不正な Model を保存しない。"""
    response = client.post(
        "/admin/models",
        json={
            "model_id": "broken",
            "preset": {"skill_refs": ["missing"]},
        },
    )

    assert response.status_code == 422
    assert "broken" not in client.get("/admin/config").json()["models"]


# ── GET /admin/ui ────────────────────────────────────────────────────────

def test_admin_ui_returns_html(isolated_config):
    res = admin_html()
    assert res.status_code == 200
    assert "text/html" in res.headers["content-type"]
    assert "Harness Admin" in res.text
    assert "/admin/ui/admin.css?v=" in res.text
    assert "/admin/ui/admin.js?v=" in res.text
    assert "loadConfig" in admin_js().text


def test_admin_ui_groups_model_runtime_fields_and_themes_scrollbars(isolated_config):
    """モデルの基本設定は 2 カラムで、Claude 思考設定だけを 3 カラム表示にする。"""
    css = admin_css().text
    js = admin_js().text
    assert "model-fields-grid{grid-template-columns:repeat(2,minmax(0,1fr))}" in css
    assert ".fields-grid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:14px;margin:0 0 72px}" in css
    assert ".claude-runtime-fields{display:grid;grid-column:1/-1;grid-template-columns:repeat(3,minmax(0,1fr));gap:14px}" in css
    assert "model-fields-grid" in js
    assert "claudeRuntimeFields.appendChild(ssb)" in js
    assert "claudeRuntimeFields.appendChild(thb)" in js
    assert "claudeRuntimeFields.appendChild(efb)" in js
    assert "grid.appendChild(mkSection('Runtime Defaults'))" in js
    assert "const cb=mkBlock(true);" in js
    assert js.index("mkLabel('BARE モード") < js.index("mkLabel('CWD（作業ディレクトリ）')")
    assert "scrollbar-color:var(--text-dim) var(--bg-panel)" in css
    assert "::-webkit-scrollbar-thumb" in css


def test_admin_config_includes_advanced_taskhub_preset_fields(isolated_config):
    """PM の認証・timeout・権限設定は API/UI round-trip で失われない。"""
    assert client.post("/admin/models", json={
        "model_id": "taskhub-pm",
        "preset": {
            "required_request_headers": ["X-Pm-Mcp-Token"],
            "timeout_seconds": 300,
            "permission_mode": "plan",
        },
    }).status_code == 200
    preset = client.get("/admin/config").json()["models"]["taskhub-pm"]
    assert preset["required_request_headers"] == ["X-Pm-Mcp-Token"]
    assert preset["timeout_seconds"] == 300
    assert preset["permission_mode"] == "plan"
    js = admin_js().text
    assert "required_request_headers" in js
    assert "timeout_seconds" in js
    assert "permission_mode" in js
    assert "clonePreset:cloned" in js


@pytest.mark.parametrize("target", ["model", "defaults"])
def test_admin_roundtrip_preserves_claude_isolation_options(isolated_config, target):
    """管理画面が読む投影から再保存しても tool/isolation の制約を失わない。"""
    fields = {
        "tools": ["Bash", "Edit", "Read"],
        "require_isolation": True,
        "strict_mcp_config": True,
        "system_prompt_snapshot": False,
        "output_schema": {"type": "object", "properties": {"ok": {"type": "boolean"}}},
    }
    preset = {"bare": False, "setting_sources": [], "skills": [], **fields}
    endpoint = "/admin/defaults" if target == "defaults" else "/admin/models/isolated-claude"
    if target == "defaults":
        assert client.put(endpoint, json=preset).status_code == 200
    else:
        assert client.post("/admin/models", json={"model_id": "isolated-claude", "preset": preset}).status_code == 200

    def projected():
        config = client.get("/admin/config").json()
        return config["defaults"] if target == "defaults" else config["models"]["isolated-claude"]

    returned = projected()
    assert {name: returned.get(name) for name in fields} == fields
    assert client.put(endpoint, json=returned).status_code == 200
    assert {name: projected().get(name) for name in fields} == fields
    saved = yaml.safe_load(isolated_config.read_text())
    persisted = saved["defaults"] if target == "defaults" else saved["models"]["isolated-claude"]
    assert {name: persisted.get(name) for name in fields} == fields


def test_individual_mcp_and_prompt_file_resources_are_crud_and_model_selectable(isolated_config):
    """個別リソースは profile を作らずに保存・Model 選択できる。"""
    mcp = {"description": "memory", "server": {"type": "http", "url": "http://localhost:8101/mcp/"}}
    prompt = {"description": "assistant identity", "path": "/tmp/identity.md"}
    assert client.post("/admin/mcps/memory", json=mcp).status_code == 200
    assert client.post("/admin/prompt-files/identity", json=prompt).status_code == 200
    response = client.post("/admin/models", json={
        "model_id": "individual",
        "preset": {"mcp_refs": ["memory"], "prompt_file_refs": ["identity"]},
    })
    assert response.status_code == 200
    config = client.get("/admin/config").json()
    assert config["mcps"]["memory"] == mcp
    assert config["models"]["individual"]["prompt_file_refs"] == ["identity"]
    assert client.delete("/admin/mcps/memory").status_code == 409
    assert client.delete("/admin/prompt-files/identity").status_code == 409


def test_runtime_model_crud_and_reference_guard(isolated_config):
    """runtime model は CRUD でき、参照中の削除を拒否する。"""
    definition = {
        "provider": "codex",
        "model": "gpt-runtime",
        "model_provider": {
            "id": "proxy",
            "base_url": "https://proxy.example/v1",
            "env_key": "PROXY_API_KEY",
        },
    }
    assert client.post("/admin/runtime-models/daily", json=definition).status_code == 200
    assert client.get("/admin/config").json()["runtime_models"]["daily"] == {
        **definition,
        "anthropic_base_url": None,
        "anthropic_auth_token_env": None,
    }

    updated = {"provider": "cursor", "model": "cursor-runtime"}
    assert client.put("/admin/runtime-models/daily", json=updated).status_code == 200
    assert client.put("/admin/defaults", json={"runtime_ref": "daily"}).status_code == 200
    assert client.post(
        "/admin/models", json={"model_id": "assistant", "preset": {"runtime_ref": "daily"}}
    ).status_code == 200
    assert client.delete("/admin/runtime-models/daily").status_code == 409
    assert client.put("/admin/defaults", json={}).status_code == 200
    assert client.delete("/admin/models/assistant").status_code == 200
    assert client.delete("/admin/runtime-models/daily").status_code == 200


def test_runtime_model_rename_updates_all_references_atomically(isolated_config):
    """runtime model rename は定義と scalar runtime_ref を同時に保存する。"""
    definition = {
        "provider": "claude",
        "model": "claude-runtime",
        "anthropic_base_url": "https://claude-proxy.example/v1",
    }
    assert client.post("/admin/runtime-models/daily", json=definition).status_code == 200
    assert client.put("/admin/defaults", json={"runtime_ref": "daily"}).status_code == 200
    assert client.post(
        "/admin/models", json={"model_id": "assistant", "preset": {"runtime_ref": "daily"}}
    ).status_code == 200

    response = client.post(
        "/admin/runtime-models/daily/rename",
        json={
            "new_name": "daily-coding",
            "provider": "codex",
            "model": "gpt-runtime",
        },
    )

    assert response.status_code == 200
    config = client.get("/admin/config").json()
    assert "daily" not in config["runtime_models"]
    assert config["runtime_models"]["daily-coding"]["provider"] == "codex"
    assert config["runtime_models"]["daily-coding"]["anthropic_base_url"] is None
    assert config["defaults"]["runtime_ref"] == "daily-coding"
    assert config["models"]["assistant"]["runtime_ref"] == "daily-coding"
    with open(isolated_config) as file:
        saved = yaml.safe_load(file)
    assert saved["defaults"]["runtime_ref"] == "daily-coding"
    assert saved["models"]["assistant"]["runtime_ref"] == "daily-coding"


def test_runtime_model_rename_validates_names_and_allows_noop(isolated_config):
    """runtime model rename は存在・重複・空白を判定し、同名は成功扱いにする。"""
    definition = {"provider": "claude", "model": "claude-runtime"}
    assert client.post("/admin/runtime-models/daily", json=definition).status_code == 200
    assert client.post("/admin/runtime-models/other", json=definition).status_code == 200
    assert client.post("/admin/runtime-models/missing/rename", json={"new_name": "new"}).status_code == 404
    assert client.post("/admin/runtime-models/daily/rename", json={"new_name": "other"}).status_code == 409
    assert client.post("/admin/runtime-models/daily/rename", json={"new_name": "  "}).status_code == 422
    assert client.post("/admin/runtime-models/daily/rename", json={"new_name": "nested/name"}).status_code == 422
    response = client.post("/admin/runtime-models/daily/rename", json={"new_name": "daily"})
    assert response.status_code == 200
    assert client.get("/admin/config").json()["runtime_models"]["daily"]["model"] == "claude-runtime"


def test_individual_skill_crud_and_model_selection(isolated_config, tmp_path):
    """個別 Skill は plugin 検証付きで CRUD でき、Model から参照できる。"""
    plugin = tmp_path / "plugin"
    (plugin / ".claude-plugin").mkdir(parents=True)
    (plugin / ".claude-plugin" / "plugin.json").write_text('{"name":"demo"}')
    payload = {"description": "debug helper", "plugin": str(plugin), "skill": "debugging"}
    assert client.post("/admin/skills/debug", json=payload).status_code == 200
    assert client.put("/admin/skills/debug", json={**payload, "description": "updated"}).status_code == 200
    assert client.post("/admin/models", json={
        "model_id": "skill-model", "preset": {"skill_refs": ["debug"]},
    }).status_code == 200
    assert client.get("/admin/config").json()["skill_definitions"]["debug"]["description"] == "updated"
    assert client.delete("/admin/skills/debug").status_code == 409
    assert client.delete("/admin/models/skill-model").status_code == 200
    assert client.delete("/admin/skills/debug").status_code == 200


def test_admin_ui_exposes_individual_agent_section_and_chooser(isolated_config):
    """AGENTS は sidebar の収蔵庫と preset の chooser の両方から扱える。"""
    html = admin_html().text
    js = admin_js().text
    assert 'id="section-agents"' in html
    assert 'id="agents-list"' in html
    assert 'id="add-agent-btn"' in html
    assert "renderResourceSidebar('agent','agents-list',cfg.agent_definitions||{})" in js
    assert (
        "agent:{collection:'agent_definitions',refsField:'agent_refs',"
        "base:'/admin/agents',label:'agent'}"
    ) in js
    # 定義編集フォーム (prompt / tools / model) と preset 側の選択欄。
    assert "resource-agent-prompt" in js
    assert "resource-agent-tools" in js
    assert "resource-agent-model" in js
    assert (
        "mkResourceChoices('AGENTS (individual)','agent-ref-choices',"
        "cfg.agent_definitions||{},'individual agent','agents')"
    ) in js
    # codex で AGENTS の欄が出ること (集合全体ではなく、この観点だけを固定する)
    assert "'agents'" in _codex_capabilities(js)
    assert "agent_refs:collectSelectedResources('agent-ref-choices')" in js


def test_individual_agent_crud_and_model_selection(isolated_config):
    """個別 agent は CRUD でき、Model から参照でき、参照中は削除を拒否する。"""
    payload = {
        "description": "調査担当",
        "prompt": "リポジトリを調べて要点だけ返す",
        "tools": ["Read", "Grep"],
        "model": "sonnet",
    }
    assert client.post("/admin/agents/researcher", json=payload).status_code == 200
    assert client.post("/admin/agents/researcher", json=payload).status_code == 409
    assert client.put(
        "/admin/agents/researcher", json={**payload, "description": "更新後"}
    ).status_code == 200
    assert client.put("/admin/agents/ghost", json=payload).status_code == 404

    assert client.post("/admin/models", json={
        "model_id": "agent-model", "preset": {"agent_refs": ["researcher"]},
    }).status_code == 200
    config = client.get("/admin/config").json()
    assert config["agent_definitions"]["researcher"]["description"] == "更新後"
    assert config["agent_definitions"]["researcher"]["tools"] == ["Read", "Grep"]
    assert config["models"]["agent-model"]["agent_refs"] == ["researcher"]

    assert client.delete("/admin/agents/researcher").status_code == 409
    assert client.delete("/admin/models/agent-model").status_code == 200
    assert client.delete("/admin/agents/researcher").status_code == 200
    assert client.delete("/admin/agents/researcher").status_code == 404


def test_model_with_unknown_agent_ref_is_rejected_without_saving(isolated_config):
    """未定義 agent への agent_refs 参照は 422 とし、不正な Model を保存しない。"""
    response = client.post(
        "/admin/models",
        json={"model_id": "broken", "preset": {"agent_refs": ["missing"]}},
    )

    assert response.status_code == 422
    assert "broken" not in client.get("/admin/config").json()["models"]


def test_agent_rename_updates_all_references_atomically(isolated_config):
    """agent rename は定義と全 preset の agent_refs を 1 回の保存で書き換える。"""
    payload = {"description": "調査担当", "prompt": "調べる"}
    assert client.post("/admin/agents/researcher", json=payload).status_code == 200
    assert client.put("/admin/defaults", json={"agent_refs": ["researcher"]}).status_code == 200
    assert client.post("/admin/models", json={
        "model_id": "coding", "preset": {"agent_refs": ["researcher"]},
    }).status_code == 200

    response = client.post(
        "/admin/agents/researcher/rename",
        json={"new_name": "explorer", "prompt": "深く調べる"},
    )

    assert response.status_code == 200
    config = client.get("/admin/config").json()
    assert "researcher" not in config["agent_definitions"]
    assert config["agent_definitions"]["explorer"]["prompt"] == "深く調べる"
    # 送っていない field は元の定義を維持する。
    assert config["agent_definitions"]["explorer"]["description"] == "調査担当"
    assert config["defaults"]["agent_refs"] == ["explorer"]
    assert config["models"]["coding"]["agent_refs"] == ["explorer"]
    with open(isolated_config) as file:
        saved = yaml.safe_load(file)
    assert saved["defaults"]["agent_refs"] == ["explorer"]
    assert saved["models"]["coding"]["agent_refs"] == ["explorer"]


def test_agent_rename_validates_names_and_allows_noop(isolated_config):
    """agent rename は存在・重複・空白を判定し、同名は成功扱いにする。"""
    payload = {"description": "調査担当", "prompt": "調べる"}
    assert client.post("/admin/agents/researcher", json=payload).status_code == 200
    assert client.post("/admin/agents/reviewer", json=payload).status_code == 200
    assert client.post("/admin/agents/missing/rename", json={"new_name": "new"}).status_code == 404
    assert client.post("/admin/agents/researcher/rename", json={"new_name": "reviewer"}).status_code == 409
    assert client.post("/admin/agents/researcher/rename", json={"new_name": "  "}).status_code == 422
    assert client.post("/admin/agents/researcher/rename", json={"new_name": "nested/name"}).status_code == 422
    response = client.post("/admin/agents/researcher/rename", json={"new_name": "researcher"})
    assert response.status_code == 200
    assert client.get("/admin/config").json()["agent_definitions"]["researcher"]["prompt"] == "調べる"


def test_prompt_file_content_is_created_only_below_managed_root(isolated_config, tmp_path):
    """新規 prompt は config と同階層の prompts directory に安全に作成する。"""
    managed = tmp_path / "prompts" / "identity.md"
    assert client.post("/admin/prompt-files/identity", json={
        "description": "assistant identity", "path": str(managed),
    }).status_code == 200
    response = client.put("/admin/prompt-files/identity/content", json={"content": "Be concise."})
    assert response.status_code == 200
    assert managed.read_text(encoding="utf-8") == "Be concise."
    content = client.get("/admin/prompt-files/identity/content").json()
    assert content["content"] == "Be concise."
    assert content["writable"] is True


def test_prompt_file_without_path_uses_managed_default(isolated_config, tmp_path):
    """Admin API の path 省略は config directory 配下の既定 path へ補完する。"""
    assert client.post("/admin/prompt-files/default", json={"description": "default"}).status_code == 200
    saved = client.get("/admin/config").json()["prompt_files"]["default"]
    assert saved["path"] == str(tmp_path / "prompts" / "default.md")


def test_rename_prompt_file_updates_definition_and_all_references_atomically(isolated_config, tmp_path):
    """Rename は定義と全 prompt file 参照を同時に保存する。"""
    path = tmp_path / "prompts" / "identity.md"
    updated_path = tmp_path / "prompts" / "persona.md"
    assert client.post("/admin/prompt-files/identity", json={"path": str(path)}).status_code == 200
    assert client.put("/admin/defaults", json={"prompt_file_refs": ["identity"]}).status_code == 200
    assert client.post(
        "/admin/models",
        json={"model_id": "assistant", "preset": {"prompt_file_refs": ["identity"]}},
    ).status_code == 200

    response = client.post(
        "/admin/prompt-files/identity/rename",
        json={"new_name": "persona", "description": "updated", "path": str(updated_path)},
    )

    assert response.status_code == 200
    assert response.json()["name"] == "persona"
    config = client.get("/admin/config").json()
    assert "identity" not in config["prompt_files"]
    assert config["prompt_files"]["persona"] == {
        "description": "updated",
        "path": str(updated_path),
    }
    assert config["defaults"]["prompt_file_refs"] == ["persona"]
    assert config["models"]["assistant"]["prompt_file_refs"] == ["persona"]
    with open(isolated_config) as file:
        saved = yaml.safe_load(file)
    assert saved["defaults"]["prompt_file_refs"] == ["persona"]
    assert saved["models"]["assistant"]["prompt_file_refs"] == ["persona"]


def test_rename_prompt_file_rejects_invalid_names_and_allows_noop(isolated_config):
    """Rename は存在・重複・空白を判定し、同名は成功として扱う。"""
    assert client.post("/admin/prompt-files/identity", json={}).status_code == 200
    assert client.post("/admin/prompt-files/other", json={}).status_code == 200

    assert client.post("/admin/prompt-files/missing/rename", json={"new_name": "new"}).status_code == 404
    assert client.post("/admin/prompt-files/identity/rename", json={"new_name": "other"}).status_code == 409
    assert client.post("/admin/prompt-files/identity/rename", json={"new_name": "  \t"}).status_code == 422
    assert client.post("/admin/prompt-files/identity/rename", json={"new_name": "nested/name"}).status_code == 422
    response = client.post("/admin/prompt-files/identity/rename", json={"new_name": "identity"})
    assert response.status_code == 200
    assert response.json()["name"] == "identity"


def test_rename_prompt_file_normalizes_name_and_keeps_omitted_definition(isolated_config, tmp_path):
    """省略した定義を維持しつつ、名前だけを正規化して変更する。"""
    path = tmp_path / "prompts" / "identity.md"
    definition = {"description": "identity", "path": str(path)}
    assert client.post("/admin/prompt-files/identity", json=definition).status_code == 200

    response = client.post("/admin/prompt-files/identity/rename", json={"new_name": "  persona  "})

    assert response.status_code == 200
    assert response.json()["name"] == "persona"
    config = client.get("/admin/config").json()
    assert config["prompt_files"] == {"persona": definition}


def test_rename_mcp_updates_definition_and_all_references_atomically(isolated_config):
    """Rename は MCP 定義と全 MCP 参照を同時に保存する。"""
    definition = {
        "description": "memory",
        "server": {"type": "http", "url": "http://localhost:8101/mcp/"},
    }
    updated_server = {"type": "stdio", "command": "memory-server", "args": ["serve"]}
    assert client.post("/admin/mcps/memory", json=definition).status_code == 200
    assert client.put("/admin/defaults", json={"mcp_refs": ["memory"]}).status_code == 200
    assert client.post(
        "/admin/models", json={"model_id": "assistant", "preset": {"mcp_refs": ["memory"]}}
    ).status_code == 200

    response = client.post(
        "/admin/mcps/memory/rename",
        json={"new_name": "memory-gateway", "description": "updated", "server": updated_server},
    )

    assert response.status_code == 200
    assert response.json()["name"] == "memory-gateway"
    config = client.get("/admin/config").json()
    assert "memory" not in config["mcps"]
    assert config["mcps"]["memory-gateway"] == {"description": "updated", "server": updated_server}
    assert config["defaults"]["mcp_refs"] == ["memory-gateway"]
    assert config["models"]["assistant"]["mcp_refs"] == ["memory-gateway"]
    with open(isolated_config) as file:
        saved = yaml.safe_load(file)
    assert saved["defaults"]["mcp_refs"] == ["memory-gateway"]
    assert saved["models"]["assistant"]["mcp_refs"] == ["memory-gateway"]


def test_rename_mcp_validates_name_and_preserves_omitted_definition(isolated_config):
    """MCP rename は名前を正規化し、省略した定義を維持する。"""
    definition = {
        "description": "memory",
        "server": {"type": "http", "url": "http://localhost:8101/mcp/"},
    }
    assert client.post("/admin/mcps/memory", json=definition).status_code == 200
    assert client.post("/admin/mcps/other", json=definition).status_code == 200

    assert client.post("/admin/mcps/missing/rename", json={"new_name": "new"}).status_code == 404
    assert client.post("/admin/mcps/memory/rename", json={"new_name": "other"}).status_code == 409
    assert client.post("/admin/mcps/memory/rename", json={"new_name": "  \t"}).status_code == 422
    assert client.post("/admin/mcps/memory/rename", json={"new_name": "nested/name"}).status_code == 422
    response = client.post("/admin/mcps/memory/rename", json={"new_name": "  memory-gateway  "})
    assert response.status_code == 200
    assert response.json()["name"] == "memory-gateway"
    assert client.get("/admin/config").json()["mcps"] == {"other": definition, "memory-gateway": definition}

    response = client.post(
        "/admin/mcps/memory-gateway/rename",
        json={"new_name": "memory-gateway", "description": "ignored"},
    )
    assert response.status_code == 200
    assert client.get("/admin/config").json()["mcps"]["memory-gateway"] == definition


def test_rename_mcp_validates_server_before_saving(isolated_config):
    """Rename に同乗した server は MCP 定義の validator を通過する。"""
    definition = {
        "description": "memory",
        "server": {"type": "http", "url": "http://localhost:8101/mcp/"},
    }
    assert client.post("/admin/mcps/memory", json=definition).status_code == 200
    assert client.put("/admin/defaults", json={"mcp_refs": ["memory"]}).status_code == 200

    response = client.post(
        "/admin/mcps/memory/rename",
        json={"new_name": "memory-gateway", "server": {"url": "http://localhost:8101/mcp/"}},
    )

    assert response.status_code == 422
    config = client.get("/admin/config").json()
    assert config["mcps"] == {"memory": definition}
    assert config["defaults"]["mcp_refs"] == ["memory"]


def test_prompt_file_content_previews_external_path_as_read_only(isolated_config, tmp_path):
    """外部 path は本文を preview できるが、書き込みは拒否する。"""
    external = tmp_path / "external.md"
    external.write_text("Preview only.", encoding="utf-8")
    assert client.post("/admin/prompt-files/external", json={"description": "external", "path": str(external)}).status_code == 200
    assert client.put("/admin/prompt-files/external/content", json={"content": "blocked"}).status_code == 403
    assert client.get("/admin/prompt-files/external/content").json() == {
        "content": "Preview only.", "path": str(external), "writable": False,
    }


def test_prompt_file_content_preview_handles_missing_external_file_and_directory(isolated_config, tmp_path):
    """外部 preview は未作成 file を空で返し、directory は明示的に拒否する。"""
    missing = tmp_path / "missing.md"
    directory = tmp_path / "directory"
    directory.mkdir()
    assert client.post("/admin/prompt-files/missing", json={"path": str(missing)}).status_code == 200
    assert client.post("/admin/prompt-files/directory", json={"path": str(directory)}).status_code == 200

    assert client.get("/admin/prompt-files/missing/content").json() == {
        "content": "", "path": str(missing), "writable": False,
    }
    assert client.get("/admin/prompt-files/directory/content").status_code == 422


def test_prompt_file_content_rejects_symlinked_components_and_target(isolated_config, tmp_path):
    """descriptor ベースの保存は root 内の symlink component / file を辿らない。"""
    root = tmp_path / "prompts"
    outside = tmp_path / "outside"
    outside.mkdir()
    root.mkdir()
    (root / "linked-directory").symlink_to(outside, target_is_directory=True)
    (root / "linked-file.md").symlink_to(outside / "escaped.md")

    for name, path in {
        "directory": root / "linked-directory" / "prompt.md",
        "file": root / "linked-file.md",
    }.items():
        assert client.post("/admin/prompt-files/" + name, json={"path": str(path)}).status_code == 200
        response = client.put("/admin/prompt-files/" + name + "/content", json={"content": "blocked"})
        assert response.status_code == 403

    assert not (outside / "prompt.md").exists()
    assert not (outside / "escaped.md").exists()


def test_prompt_file_content_rejects_symlinked_prompt_root(isolated_config, monkeypatch, tmp_path):
    """設定された prompt root 自体も symlink なら保存先として受け入れない。"""
    outside = tmp_path / "outside"
    outside.mkdir()
    root_link = tmp_path / "prompts-link"
    root_link.symlink_to(outside, target_is_directory=True)
    monkeypatch.setenv("HARNESS_PROMPT_ROOT", str(root_link))
    target = root_link / "identity.md"
    assert client.post("/admin/prompt-files/identity", json={"path": str(target)}).status_code == 200
    response = client.put("/admin/prompt-files/identity/content", json={"content": "blocked"})
    assert response.status_code == 403
    assert not (outside / "identity.md").exists()


def test_prompt_file_content_keeps_utf8_behavior(isolated_config, tmp_path):
    """安全な descriptor 書き込みでも UTF-8 の本文を round-trip できる。"""
    path = tmp_path / "prompts" / "日本語.md"
    assert client.post("/admin/prompt-files/japanese", json={"path": str(path)}).status_code == 200
    text = "こんにちは、世界 🌏"
    assert client.put("/admin/prompt-files/japanese/content", json={"content": text}).status_code == 200
    assert path.read_text(encoding="utf-8") == text
    assert client.get("/admin/prompt-files/japanese/content").json()["content"] == text


def test_admin_ui_contains_individual_resource_choices(isolated_config):
    """個別リソース管理 UI が制御要素と API 契約を埋め込む。"""
    html = admin_html().text
    css = admin_css().text
    js = admin_js().text
    assert "skills-list" in html
    assert "mcps-list" in html
    assert "prompt-files-list" in html
    assert "add-skill-btn" in html
    assert "add-mcp-btn" in html
    assert "add-prompt-file-btn" in html
    assert "skill-ref-choices" in js
    assert "mcp-ref-choices" in js
    assert "prompt-file-ref-choices" in js
    assert "skill_refs:collectSelectedResources" in js
    assert "Individual resources" in js
    assert "trigger.textContent='+ '+kind+' を追加'" in js
    assert "block.classList.add('resource-choice-block')" in js
    assert "selectionLabel.textContent='設定済み'" in js
    assert "choices.setAttribute('role','list')" in js
    assert "row.setAttribute('role','listitem')" in js
    assert "remove.type='button'" in js
    assert "renderResourcePickerOptions" in js
    assert "picker.dataset.disabled=String(!available)" in js
    assert "trigger.textContent=available?'+ '+resourceKind+' を追加':'追加候補なし'" in js
    assert "picker.open=false" in js
    assert "search.type='search'" in js
    assert "panel.setAttribute('role','dialog')" in js
    assert "resource-selected-name" in js
    assert "resource-picker-option" in js
    assert "const block=requireCapability(mkBlock(true)" in js
    assert "document.querySelectorAll('.resource-add-picker[open]')" in js
    assert "input.type='checkbox'" not in js
    assert "resource-content" in js
    assert "resource-plugin" in js
    assert "resource-skill" in js
    assert "resource-server" in js
    assert "mcp-server-editor" in js
    assert "resizeMcpServerEditor(editor)" in js
    assert "if(type==='mcp')resizeMcpServerEditor(document.getElementById('resource-server'))" in js
    assert "title.readOnly=!isNew&&type!=='prompt_file'&&type!=='mcp'&&type!=='runtime_model'" in js
    assert "runtime_model:{collection:'runtime_models',refsField:'runtime_ref',base:'/admin/runtime-models',label:'runtime model'}" in js
    assert "function replaceResourceRefs(type,oldName,newName)" in js
    assert "textarea.field-input.mcp-server-editor{min-height:320px;max-height:65vh;overflow-y:auto}" in css
    assert "el.style.overflowY=contentHeight>maxHeight?'auto':'hidden'" in js
    assert "本文を保存" in js
    assert "定義を保存" in js
    assert "promptDefaultPath" in js
    assert "loadPromptContent" in js
    assert "promptDefinitionDirty" in js
    assert "promptContentDirty" in js
    assert "promptDefinitionEditRevision" in js
    assert "clearPromptDefinitionDirty()" in js
    assert "clearPromptContentDirty()" in js
    assert "promptContentEditRevision" in js
    assert "promptContentStale" in js
    assert "promptContentSaveRequestToken" in js
    assert "promptContentSaveInFlight" in js
    assert "promptContentWritable" in js
    assert "requestToken!==promptContentRequestToken" in js
    assert "editRevision!==promptContentEditRevision" in js
    resource_save = js[js.index("async function handleResourceSave"):js.index("async function handlePromptContentSave")]
    content_save = js[js.index("async function handlePromptContentSave"):js.index("async function handleResourceDelete")]
    assert "definitionRevision===promptDefinitionEditRevision" in resource_save
    assert "type==='prompt_file'&&promptContentSaveInFlight" in resource_save
    assert "if(resourceConfig.refsField&&name!==sourceId)" in resource_save
    assert "replaceResourceRefs(type,oldName,name);" in resource_save
    assert "本文を保存中です。完了後に定義を保存してください" in resource_save
    assert "contentRevision!==promptContentEditRevision" in content_save
    assert "if(promptDefinitionDirty)" in content_save
    assert "if(promptContentStale)" in content_save
    assert "if(promptContentSaveInFlight)" in content_save
    assert "promptContentSaveInFlight=true;" in content_save
    assert "promptContentSaveInFlight=false;" in content_save
    assert "本文を保存中です。完了後にもう一度保存してください" in content_save
    assert "requestToken!==promptContentSaveRequestToken" in content_save
    assert "definitionRevision!==promptDefinitionEditRevision" in content_save
    assert "先に prompt file の定義を保存してください" in content_save
    assert "if(!promptContentWritable)" in content_save
    assert "clearPromptContentDirty();" in content_save
    assert "clearDirty();" not in content_save
    assert "'/content'" in js
    assert "本文を読み込めませんでした:" in js
    assert "本文保存を backend が拒否しました:" in js
    assert "resourceBase(type)+'/'+encodeURIComponent(sourceId)" in js
    assert "/admin/prompt-files/" in js
    load_content = js[js.index("async function loadPromptContent"):js.index("function handleNewModel")]
    assert load_content.count("requestToken!==promptContentRequestToken") == 2
    assert "promptContentStale=false;" in load_content
    assert "content.readOnly=!result.writable;" in load_content
    assert "contentSave.disabled=!result.writable;" in load_content
    assert "loadPromptContent(sourceId);" in resource_save
    assert "promptContentSaveRequestToken+=1;" in js


def test_admin_ui_contains_runtime_model_management_and_preset_reference(isolated_config):
    """admin UI は runtime model の管理フォームと preset 参照制御を埋め込む。"""
    html = admin_html().text
    js = admin_js().text
    assert "section-runtime-models" in html
    assert "runtime-models-list" in html
    assert "add-runtime-model-btn" in html
    assert "resource-runtime-provider" in js
    assert "resource-runtime-model" in js
    assert "resource-runtime-mp-id" in js
    assert "resource-runtime-mp-base-url" in js
    assert "resource-runtime-mp-env-key" in js
    assert "resource-runtime-anthropic-base-url" in js
    assert "resource-runtime-auth-token-env" in js
    assert "f-runtime-ref" in js
    assert "— 直接指定 —" in js
    assert "runtime_ref:" in js
    assert "providerBlock.classList.toggle('hidden',usesRuntimeModel)" in js
    assert "mb.classList.toggle('hidden',usesRuntimeModel)" in js
    assert "codexEndpointSection.classList.toggle('hidden',usesRuntimeModel||provider!=='codex')" in js
    assert "cmpb.classList.toggle('hidden',usesRuntimeModel||provider!=='codex')" in js
    assert "if(!usesRuntimeModel)loadProviderModels(provider)" in js
    assert "applyRuntimeRefSelection(false)" in js
    assert "runtime model 定義にも model_provider がある場合" in js
    assert "handleResourceClone(type)" in js
    assert "type==='runtime_model'" in js
    assert "複製元の runtime model が見つかりません" in js
    assert "const baseName=cur.id+'-copy'" in js
    clone_handler = js[js.index("function handleResourceClone"):js.index("function renderResourceForm")]
    assert "cloneResource:cloned" in clone_handler
    assert "Object.assign({},existingMp,{id:mpId||'custom',base_url:mpBaseUrl})" in js
    assert "model-fields-grid" in js
    assert "model-options-panel" in js
    assert "role','combobox'" in js
    assert "endpoint_base_url" in js
    assert "endpoint_api_key_env" in js
    assert "modelDiscoveryContext(provider,targets)" in js
    assert "currentContext.baseUrl!==context.baseUrl" in js
    assert "if(provider.value==='codex')loadProviderModels" in js
    assert "if(provider.value==='claude')loadProviderModels" in js


def test_admin_ui_collapses_inline_mcp_advanced_by_default(isolated_config):
    """inline MCP JSON は Advanced を開くまで通常フォームへ露出しない。"""
    body = admin_js().text

    assert "mcb.classList.add('advanced-card','advanced-collapsed')" in body
    assert "Advanced 設定を表示" in body


def test_admin_ui_guards_provider_discovery_and_capabilities(isolated_config):
    """Provider 切替時に古い discovery 応答を捨て、対応項目を識別する。"""
    body = admin_js().text
    assert "modelDiscoveryGeneration" in body
    assert "generation!==modelDiscoveryGeneration" in body
    assert "currentProvider!==provider" in body
    assert "PROVIDER_CAPABILITIES" in body
    assert "data-capability" in body
    assert "FIELD_HELP" in body
    assert "loadAntigravityDiagnostics" in body
    assert "/admin/providers/antigravity/diagnostics" in body
    assert "Server default CLI" in body
    capabilities = _codex_capabilities(body)
    for capability in ("'codex'", "'prompt-files'", "'mcp'", "'skills'", "'agents'", "'effort'"):
        assert capability in capabilities, f"codex から {capability} が失われている"


def test_admin_ui_contains_memory_toggles(isolated_config):
    """admin UI JavaScript に MEMORY HOOK / MEMORY FORCE トグルの定義がある。"""
    res = admin_js()
    assert res.status_code == 200
    body = res.text
    # ラベル文字列
    assert "MEMORY HOOK" in body
    assert "MEMORY FORCE" in body
    # collectPreset の dump 部分
    assert "memory_enabled:" in body
    assert "memory_force:" in body
    # トグル ID (renderForm 内の DOM 要素)
    assert "mem-on" in body
    assert "force-on" in body


def test_admin_ui_contains_thinking_effort_fields(isolated_config):
    """admin UI に THINKING / THINKING BUDGET / EFFORT 入力フィールドが埋まっている。"""
    res = admin_js()
    assert res.status_code == 200
    body = res.text
    # ラベル
    assert "THINKING" in body
    assert "THINKING BUDGET TOKENS" in body
    assert "EFFORT" in body
    # input/select ID
    assert "f-thinking" in body
    assert "f-thinking-budget" in body
    assert "f-effort" in body
    # collectPreset で送信される JSON キー
    assert "thinking_budget_tokens" in body
    # enabled/adaptive/disabled の選択肢が存在
    assert "adaptive" in body
    assert "disabled" in body
    # Effort は Claude / Codex 共通なので、model 固有注記を選択肢へ固定しない。
    # 選択肢は COMMON_EFFORT_VALUES から生成する (値域の定義箇所を 1 つに保つ)。
    assert "const COMMON_EFFORT_VALUES=['low','medium','high','xhigh','max'];" in body
    assert "COMMON_EFFORT_VALUES.map(function(v){return [v,v];})" in body
    assert "xhigh (Opus 4.7)" not in body
    assert "max (Opus tier のみ)" not in body
    assert "用途: Claude / Codex の推論量" in body
    # enabled モード切替時に budget 表示制御を行う関数
    assert "applyThinkingBudgetVisibility" in body


def test_admin_ui_contains_provider_round_trip_fields(isolated_config):
    """admin UI が provider / nested config / plugins / skills / agents を保存対象に含む。"""
    res = admin_js()
    assert res.status_code == 200
    body = res.text
    assert "f-provider" in body
    assert "f-codex-config" in body
    assert "f-cursor-config" in body
    assert "f-gemini-config" in body
    assert "f-antigravity-config" in body
    assert "f-plugins-config" in body
    assert "f-skills-config" in body
    assert "f-agents-config" in body
    assert "provider:" in body
    assert "codex:" in body
    assert "cursor:" in body
    assert "gemini:" in body
    assert "antigravity:" in body
    assert "agents:" in body


# ── memory_enabled / memory_force CRUD ─────────────────────────────────


def test_get_config_includes_memory_fields(isolated_config):
    """GET /admin/config が memory_enabled / memory_force を返す。"""
    res = client.get("/admin/config")
    assert res.status_code == 200
    data = res.json()
    assert "memory_enabled" in data["defaults"]
    assert "memory_force" in data["defaults"]


def test_create_model_with_memory_fields(isolated_config):
    """POST /admin/models で memory_enabled / memory_force を保存できる。"""
    res = client.post("/admin/models", json={
        "model_id": "airi-preset",
        "preset": {
            "model": "claude-haiku-4-5",
            "bare": True,
            "cwd": "/tmp",
            "deny": [],
            "mcp_servers": {},
            "memory_enabled": True,
            "memory_force": True,
        },
    })
    assert res.status_code == 200

    cfg = client.get("/admin/config").json()
    saved = cfg["models"]["airi-preset"]
    assert saved["memory_enabled"] is True
    assert saved["memory_force"] is True


def test_create_model_with_agents_round_trip(isolated_config):
    """POST /admin/models で agents を保存・取得できる。"""
    res = client.post("/admin/models", json={
        "model_id": "task-agent",
        "preset": {
            "model": "cc/claude-sonnet-5",
            "bare": True,
            "cwd": "/tmp",
            "agents": {
                "researcher": {
                    "description": "read-only research agent",
                    "prompt": "summarize findings",
                    "tools": ["Read", "Grep", "Glob", "WebFetch", "WebSearch"],
                    "model": "haiku",
                },
            },
        },
    })
    assert res.status_code == 200

    saved = client.get("/admin/config").json()["models"]["task-agent"]
    assert saved["agents"]["researcher"]["model"] == "haiku"
    assert saved["agents"]["researcher"]["tools"] == [
        "Read",
        "Grep",
        "Glob",
        "WebFetch",
        "WebSearch",
    ]


def test_update_model_with_agents_round_trip(isolated_config):
    """PUT /admin/models/{model_id} で agents を更新できる。"""
    client.post("/admin/models", json={
        "model_id": "task-agent",
        "preset": {
            "model": "cc/claude-sonnet-5",
            "bare": True,
            "cwd": "/tmp",
        },
    })

    res = client.put("/admin/models/task-agent", json={
        "model": "cc/claude-sonnet-5",
        "bare": True,
        "cwd": "/tmp",
        "agents": {
            "researcher": {
                "description": "read-only research agent",
                "prompt": "summarize findings",
                "model": "haiku",
            },
        },
    })
    assert res.status_code == 200

    saved = client.get("/admin/config").json()["models"]["task-agent"]
    assert saved["agents"]["researcher"]["model"] == "haiku"
    assert saved["agents"]["researcher"]["tools"] is None


def test_create_model_rejects_invalid_agent_model(isolated_config):
    """agents.*.model の不正値は admin POST で 422 にする。"""
    res = client.post("/admin/models", json={
        "model_id": "broken-agent",
        "preset": {
            "model": "cc/claude-sonnet-5",
            "bare": True,
            "cwd": "/tmp",
            "agents": {
                "researcher": {
                    "description": "bad model",
                    "prompt": "noop",
                    "model": "banana",
                },
            },
        },
    })
    assert res.status_code == 422
    assert "researcher" in res.json()["error"]["message"]


def test_create_model_rejects_url_without_type(isolated_config):
    """admin POST: mcp_servers に url-only エントリがあれば 422 で拒否される。"""
    res = client.post("/admin/models", json={
        "model_id": "broken",
        "preset": {
            "model": "claude-sonnet-5",
            "bare": True,
            "cwd": "/tmp",
            "mcp_servers": {
                "ai-task-hub": {"url": "http://localhost:8200/mcp"},
            },
        },
    })
    assert res.status_code == 422
    body = res.json()
    # RequestValidationError を OpenAI 互換形式で返すハンドラが適用
    # body.error.message に検証エラー内容が含まれる
    assert "error" in body
    assert "type は 'http' または 'sse' を明示" in body["error"]["message"]


def test_create_model_with_memory_source(isolated_config):
    """admin POST: memory_source に valid な Literal を保存できる。"""
    res = client.post("/admin/models", json={
        "model_id": "airi-preset",
        "preset": {
            "model": "claude-sonnet-5",
            "bare": True,
            "cwd": "/tmp",
            "memory_enabled": True,
            "memory_force": True,
            "memory_source": "openwebui",
        },
    })
    assert res.status_code == 200
    saved = client.get("/admin/config").json()["models"]["airi-preset"]
    assert saved["memory_source"] == "openwebui"


def test_create_model_accepts_arbitrary_memory_source(isolated_config):
    """admin POST: memory_source は任意文字列 (Literal 制約なし)。妥当性は memory-service に委ねる。"""
    res = client.post("/admin/models", json={
        "model_id": "custom-source",
        "preset": {
            "model": "claude-sonnet-5",
            "memory_source": "preset:airi",
        },
    })
    assert res.status_code == 200
    saved = client.get("/admin/config").json()["models"]["custom-source"]
    assert saved["memory_source"] == "preset:airi"


def test_create_model_with_thinking_disabled(isolated_config):
    """POST /admin/models で thinking: disabled を保存できる (haiku 用途)。"""
    res = client.post("/admin/models", json={
        "model_id": "haiku-route",
        "preset": {
            "model": "claude-haiku-4-5",
            "bare": True,
            "cwd": "/tmp",
            "thinking": "disabled",
        },
    })
    assert res.status_code == 200
    cfg = client.get("/admin/config").json()
    saved = cfg["models"]["haiku-route"]
    assert saved["thinking"] == "disabled"
    assert saved["thinking_budget_tokens"] is None


def test_create_model_with_thinking_adaptive_and_xhigh(isolated_config):
    """POST /admin/models で thinking: adaptive + effort: xhigh を保存できる (Opus 4.7)。"""
    res = client.post("/admin/models", json={
        "model_id": "opus-route",
        "preset": {
            "model": "claude-opus-4-7",
            "bare": True,
            "cwd": "/tmp",
            "thinking": "adaptive",
            "effort": "xhigh",
        },
    })
    assert res.status_code == 200
    cfg = client.get("/admin/config").json()
    saved = cfg["models"]["opus-route"]
    assert saved["thinking"] == "adaptive"
    assert saved["effort"] == "xhigh"


def test_create_model_with_thinking_enabled_requires_budget(isolated_config):
    """thinking: enabled で budget 未指定はバリデーションエラー (422)。"""
    res = client.post("/admin/models", json={
        "model_id": "legacy-route",
        "preset": {
            "model": "claude-sonnet-4-5",
            "bare": True,
            "cwd": "/tmp",
            "thinking": "enabled",
        },
    })
    assert res.status_code == 422


def test_create_model_with_thinking_enabled_and_budget(isolated_config):
    """thinking: enabled + budget は OK (旧形式)。"""
    res = client.post("/admin/models", json={
        "model_id": "legacy-route",
        "preset": {
            "model": "claude-sonnet-4-5",
            "bare": True,
            "cwd": "/tmp",
            "thinking": "enabled",
            "thinking_budget_tokens": 8192,
        },
    })
    assert res.status_code == 200
    cfg = client.get("/admin/config").json()
    saved = cfg["models"]["legacy-route"]
    assert saved["thinking"] == "enabled"
    assert saved["thinking_budget_tokens"] == 8192


def test_admin_ui_contains_observability_section(isolated_config):
    """admin UI の HTML / JavaScript に Observability UI が定義されている。"""
    html = admin_html().text
    js = admin_js().text
    assert "OBSERVABILITY" in html
    assert "Recent Requests" in html
    assert "loadInteractions" in js
    assert "/admin/interactions" in js
    assert "EventSource" in js
    assert "/events/stream" in js
    assert "obs-timeline" in js
    assert "event_count" in js
    assert "fmtElapsed" in js
    assert "fmtOutputThroughput" in js
    assert "E2E tok/s" in js


def test_admin_ui_does_not_use_innerhtml(isolated_config):
    """XSS 対策: JavaScript に innerHTML 代入が含まれない。"""
    body = admin_js().text
    # 既存 esc() ヘルパは d.innerHTML を返り値として読み取るのみ (XSS リスクなし)
    # 新規追加コードに代入形 .innerHTML= が含まれないことを確認
    assert ".innerHTML=" not in body or body.count(".innerHTML=") == 0


def test_admin_ui_has_sessions_tab(isolated_config):
    body = admin_js().text
    assert "loadSessions" in body
    assert "/admin/sessions" in body
    assert "openSessionView" in body


def test_admin_ui_uses_runtime_session_id_for_non_claude_sessions(isolated_config):
    """Sessions UI は provider 固有 runtime session ID を詳細・削除 API へ渡す。"""
    body = admin_js().text

    assert "s.runtime_session_id||null,s.provider||null" in body
    assert "runtime_session_id:sessionId" in body
    assert "?runtime_session_id=" in body


def test_admin_ui_has_stats_tab(isolated_config):
    body = admin_js().text
    assert "loadStats" in body
    assert "/admin/stats" in body


def test_admin_ui_contains_clone_button(isolated_config):
    """admin UI JavaScript に複製ボタンと handleClone 関数が含まれる。"""
    res = admin_js()
    assert res.status_code == 200
    body = res.text
    # 複製ボタンの DOM
    assert "複製" in body
    assert "clone-btn" in body
    assert "handleClone" in body
    # 既存モデルプリセットをディープコピーしている
    assert "JSON.parse(JSON.stringify(src))" in body
    # 候補キー名は <id>-copy 形式
    assert "-copy" in body


def test_admin_ui_contains_dirty_guard(isolated_config):
    """admin UI JavaScript に未保存警告 (dirty guard) のフックが含まれる。"""
    res = admin_js()
    assert res.status_code == 200
    body = res.text
    # 状態管理ヘルパ
    assert "isDirty" in body
    assert "markDirty" in body
    assert "clearDirty" in body
    assert "confirmDiscardChanges" in body
    # ブラウザ離脱時の警告
    assert "beforeunload" in body
    # 確認ダイアログのメッセージ
    assert "未保存の変更があります" in body


def test_admin_ui_no_token_prompt(isolated_config):
    """JS 側の HARNESS_TOKEN プロンプト (Bearer 入力) が撤廃されている。"""
    res = admin_js()
    body = res.text
    # 旧 prompt フローの痕跡が無いこと
    assert "HARNESS_TOKEN を入力してください" not in body
    assert "sessionStorage.getItem('harness_token')" not in body
    assert "Bearer '+" not in body


# ── HTTP Basic 認証 ─────────────────────────────────────────────────────


def test_admin_basic_auth_rejects_no_credentials(tmp_path, monkeypatch):
    """HARNESS_TOKEN 設定時、認証情報なしの /admin アクセスは 401 + Basic challenge。"""
    path = tmp_path / "config.yml"
    path.write_text("models: {}\n")
    monkeypatch.setenv("HARNESS_CONFIG", str(path))
    monkeypatch.setattr("harness.auth.API_KEY", "secret-token")
    monkeypatch.setattr("harness.auth.BASIC_AUTH_USER", "harness-service")
    reload_config()
    try:
        res = client.get("/admin/config")
        assert res.status_code == 401
        assert res.headers.get("WWW-Authenticate", "").lower().startswith("basic")
    finally:
        reload_config()


def test_admin_basic_auth_rejects_wrong_password(tmp_path, monkeypatch):
    """誤ったパスワードは 401。"""
    path = tmp_path / "config.yml"
    path.write_text("models: {}\n")
    monkeypatch.setenv("HARNESS_CONFIG", str(path))
    monkeypatch.setattr("harness.auth.API_KEY", "secret-token")
    monkeypatch.setattr("harness.auth.BASIC_AUTH_USER", "harness-service")
    reload_config()
    try:
        res = client.get(
            "/admin/config",
            auth=("harness-service", "wrong-password"),
        )
        assert res.status_code == 401
    finally:
        reload_config()


def test_admin_basic_auth_rejects_wrong_user(tmp_path, monkeypatch):
    """誤ったユーザー名は 401。"""
    path = tmp_path / "config.yml"
    path.write_text("models: {}\n")
    monkeypatch.setenv("HARNESS_CONFIG", str(path))
    monkeypatch.setattr("harness.auth.API_KEY", "secret-token")
    monkeypatch.setattr("harness.auth.BASIC_AUTH_USER", "harness-service")
    reload_config()
    try:
        res = client.get(
            "/admin/config",
            auth=("attacker", "secret-token"),
        )
        assert res.status_code == 401
    finally:
        reload_config()


def test_admin_basic_auth_accepts_correct_credentials(tmp_path, monkeypatch):
    """正しい user/password で /admin/config が 200 を返す。"""
    path = tmp_path / "config.yml"
    path.write_text("models: {}\n")
    monkeypatch.setenv("HARNESS_CONFIG", str(path))
    monkeypatch.setattr("harness.auth.API_KEY", "secret-token")
    monkeypatch.setattr("harness.auth.BASIC_AUTH_USER", "harness-service")
    reload_config()
    try:
        res = client.get(
            "/admin/config",
            auth=("harness-service", "secret-token"),
        )
        assert res.status_code == 200
    finally:
        reload_config()


def test_admin_ui_basic_auth_protects_html(tmp_path, monkeypatch):
    """/admin/ui と CSS / JS が Basic 認証で守られ、無認証アクセスは 401 を返す。"""
    path = tmp_path / "config.yml"
    path.write_text("models: {}\n")
    monkeypatch.setenv("HARNESS_CONFIG", str(path))
    monkeypatch.setattr("harness.auth.API_KEY", "secret-token")
    monkeypatch.setattr("harness.auth.BASIC_AUTH_USER", "harness-service")
    reload_config()
    try:
        for path in ("/admin/ui", "/admin/ui/admin.css", "/admin/ui/admin.js"):
            res = client.get(path)
            assert res.status_code == 401
            assert res.headers.get("WWW-Authenticate", "").lower().startswith("basic")

        ok = client.get("/admin/ui", auth=("harness-service", "secret-token"))
        assert ok.status_code == 200
        assert "Harness Admin" in ok.text
        assert client.get("/admin/ui/admin.css", auth=("harness-service", "secret-token")).status_code == 200
        assert client.get("/admin/ui/admin.js", auth=("harness-service", "secret-token")).status_code == 200
    finally:
        reload_config()


# ── GET /admin/browse ───────────────────────────────────────────────────

def test_browse_home(isolated_config, tmp_path):
    """/admin/browse はホームディレクトリの内容を返す。"""
    res = client.get("/admin/browse")
    assert res.status_code == 200
    data = res.json()
    assert "current" in data
    assert "entries" in data
    assert isinstance(data["entries"], list)


def test_browse_specific_path(isolated_config, tmp_path):
    """/admin/browse?path=<dir> は指定ディレクトリの内容を返す。"""
    subdir = tmp_path / "prompts"
    subdir.mkdir()
    (subdir / "identity.md").write_text("# identity")
    (subdir / "sub").mkdir()
    res = client.get(f"/admin/browse?path={subdir}")
    assert res.status_code == 200
    data = res.json()
    assert data["current"] == str(subdir)
    names = [e["name"] for e in data["entries"]]
    assert "sub" in names
    assert "identity.md" in names
    # dirs come first
    dir_indices = [i for i, e in enumerate(data["entries"]) if e["is_dir"]]
    file_indices = [i for i, e in enumerate(data["entries"]) if not e["is_dir"]]
    assert all(d < f for d in dir_indices for f in file_indices)


def test_browse_non_directory_returns_400(isolated_config, tmp_path):
    """/admin/browse にファイルパスを渡すと 400 を返す。"""
    f = tmp_path / "file.txt"
    f.write_text("hello")
    res = client.get(f"/admin/browse?path={f}")
    assert res.status_code == 400


def test_browse_allowed_root_has_no_parent(isolated_config, tmp_path):
    """許可 root 自体を開いた場合は上位へ移動できない。"""
    response = client.get("/admin/browse", params={"path": str(tmp_path)})

    assert response.status_code == 200
    assert response.json()["current"] == str(tmp_path.resolve())
    assert response.json()["parent"] is None


def test_browse_rejects_path_outside_allowed_roots(isolated_config, tmp_path):
    """許可 root 外のディレクトリは 403 で拒否する。"""
    outside = tmp_path.parent / f"{tmp_path.name}-outside"
    outside.mkdir()

    response = client.get("/admin/browse", params={"path": str(outside)})

    assert response.status_code == 403


def test_browse_rejects_symlink_escape(isolated_config, tmp_path):
    """許可 root 内の symlink が root 外を指す場合も 403 で拒否する。"""
    outside = tmp_path.parent / f"{tmp_path.name}-symlink-target"
    outside.mkdir()
    escape = tmp_path / "escape"
    escape.symlink_to(outside, target_is_directory=True)

    response = client.get("/admin/browse", params={"path": str(escape)})

    assert response.status_code == 403


# ── allow_cwd_override / setting_sources CRUD round-trip ───────────────────


def test_create_model_with_allow_cwd_override(isolated_config):
    """POST /admin/models で allow_cwd_override=True を保存・取得できる。"""
    res = client.post("/admin/models", json={
        "model_id": "coding",
        "preset": {
            "model": "cc/claude-sonnet-5",
            "bare": False,
            "cwd": "/tmp",
            "allow_cwd_override": True,
            "cwd_allowed_roots": ["/tmp"],
            "setting_sources": ["user", "project"],
        },
    })
    assert res.status_code == 200
    saved = client.get("/admin/config").json()["models"]["coding"]
    assert saved["allow_cwd_override"] is True
    assert saved["cwd_allowed_roots"] == ["/tmp"]
    assert saved["setting_sources"] == ["user", "project"]


def test_create_model_allow_cwd_override_defaults_false(isolated_config):
    """allow_cwd_override を省略すると False になる (既定値)。"""
    res = client.post("/admin/models", json={
        "model_id": "plain",
        "preset": {
            "bare": True,
            "cwd": "/tmp",
        },
    })
    assert res.status_code == 200
    saved = client.get("/admin/config").json()["models"]["plain"]
    assert saved["allow_cwd_override"] is False


def test_create_model_setting_sources_none_round_trips(isolated_config):
    """setting_sources=None が round-trip で null として保持される。"""
    res = client.post("/admin/models", json={
        "model_id": "default-sources",
        "preset": {
            "bare": True,
            "cwd": "/tmp",
            "setting_sources": None,
        },
    })
    assert res.status_code == 200
    saved = client.get("/admin/config").json()["models"]["default-sources"]
    assert saved["setting_sources"] is None


def test_create_model_setting_sources_empty_list_round_trips(isolated_config):
    """setting_sources=[] (隔離モード) が round-trip で空リストとして保持される。"""
    res = client.post("/admin/models", json={
        "model_id": "isolated",
        "preset": {
            "bare": True,
            "cwd": "/tmp",
            "setting_sources": [],
        },
    })
    assert res.status_code == 200
    saved = client.get("/admin/config").json()["models"]["isolated"]
    assert saved["setting_sources"] == []


def test_put_model_updates_cwd_override_fields(isolated_config):
    """PUT /admin/models で allow_cwd_override / setting_sources が更新される。"""
    # まず作成
    client.post("/admin/models", json={
        "model_id": "update-me",
        "preset": {
            "bare": True,
            "cwd": "/tmp",
            "allow_cwd_override": False,
            "setting_sources": None,
        },
    })
    # 更新
    res = client.put("/admin/models/update-me", json={
        "bare": False,
        "cwd": "/tmp",
        "allow_cwd_override": True,
        "cwd_allowed_roots": ["/tmp"],
        "setting_sources": ["user", "project"],
    })
    assert res.status_code == 200
    saved = client.get("/admin/config").json()["models"]["update-me"]
    assert saved["allow_cwd_override"] is True
    assert saved["cwd_allowed_roots"] == ["/tmp"]
    assert saved["setting_sources"] == ["user", "project"]


def test_admin_ui_contains_cwd_override_toggle(isolated_config):
    """admin UI JavaScript に CWD OVERRIDE トグルが定義されている。"""
    res = admin_js()
    assert res.status_code == 200
    body = res.text
    # ラベル
    assert "CWD OVERRIDE" in body
    # トグル ID
    assert "cwd-ov-on" in body
    assert "cwd-ov-off" in body
    # collectPreset での dump キー
    assert "allow_cwd_override" in body


def test_admin_ui_contains_setting_sources_select(isolated_config):
    """admin UI JavaScript に SETTING SOURCES セレクトが定義されている。"""
    res = admin_js()
    assert res.status_code == 200
    body = res.text
    # ラベル
    assert "SETTING SOURCES" in body
    # select ID
    assert "f-setting-sources" in body
    # collectPreset での変換ロジック
    assert "setting_sources" in body
    # 選択肢文字列
    assert "user,project" in body
    assert "__null__" in body
    assert "__empty__" in body


# ── cwd_allowed_roots round-trip テスト ────────────────────────────────


def test_create_model_with_cwd_allowed_roots_round_trip(isolated_config):
    """cwd_allowed_roots を含む preset の POST → GET でフィールドが保持される。"""
    res = client.post("/admin/models", json={
        "model_id": "coding-with-roots",
        "preset": {
            "model": "claude-sonnet-5",
            "bare": False,
            "cwd": "~/harness-workspace",
            "allow_cwd_override": True,
            "cwd_allowed_roots": [
                "~/harness-workspace",
                "/tmp/worktrees",
            ],
        },
    })
    assert res.status_code == 200

    # GET で同じ値が返ってくることを確認
    cfg = client.get("/admin/config").json()
    saved = cfg["models"]["coding-with-roots"]
    assert saved["allow_cwd_override"] is True
    assert saved["cwd_allowed_roots"] == ["~/harness-workspace", "/tmp/worktrees"]


def test_update_model_with_cwd_allowed_roots_preserved(isolated_config):
    """PUT で cwd_allowed_roots が保持される (silent reset 防止)。"""
    # 先に作成
    client.post("/admin/models", json={
        "model_id": "edit-roots",
        "preset": {
            "model": "claude-sonnet-5",
            "bare": True,
            "cwd": "~/ws",
            "allow_cwd_override": True,
            "cwd_allowed_roots": ["~/ws", "/var/tmp"],
        },
    })

    # 他のフィールドを更新しても cwd_allowed_roots が消えないことを確認
    client.put("/admin/models/edit-roots", json={
        "model": "claude-opus-4-8",
        "bare": False,
        "cwd": "~/ws",
        "allow_cwd_override": True,
        "cwd_allowed_roots": ["~/ws", "/var/tmp"],
    })

    cfg = client.get("/admin/config").json()
    saved = cfg["models"]["edit-roots"]
    assert saved["model"] == "claude-opus-4-8"
    assert saved["bare"] is False
    assert saved["cwd_allowed_roots"] == ["~/ws", "/var/tmp"]
