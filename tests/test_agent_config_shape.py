"""新しい route / agent / drivers は足すだけ。古い形の解決は変えない。

A0 の写しを新しい形へ変換しても、黄金値の表は旧のまま解いたときと一致する。
"""

from __future__ import annotations

import json
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import pytest
from pydantic import ValidationError

from harness.agent_config_convert import convert_agent_config, sanction_reasons
from harness.agent_route import published_agent, resolve_declared_agent
from harness.agent_spec import accepted_runs
from harness.config import AgentRoute, AliasAgent, HarnessConfig, ModelPreset
from harness.execution_resources import (
    CallerPolicy, DriverInstall, NativeExecutionConfig, NativeRuntimeProfile,
    permitted_agent_execution, resolve_agent_model,
)
from tests.test_agent_resolution_golden import (
    FIXTURE, GOLDEN, _plugin_dir_present, _plugin_manifest_present, _which_claude, resolution_table,
)

SECRET = "super-secret-token-value"
CURSOR_SECRET = "cursor-secret-value"


def _fragment():
    config = yaml_config()
    execution = json.loads(FIXTURE.joinpath("execution.json").read_text(encoding="utf-8"))
    return config, execution, convert_agent_config(config, execution)


def yaml_config() -> dict:
    import yaml
    return yaml.safe_load(FIXTURE.joinpath("config.yml").read_text(encoding="utf-8"))


def _apply(config: dict, execution: dict, fragment: dict) -> tuple[dict, dict]:
    config = deepcopy(config)
    execution = deepcopy(execution)
    config["routes"] = fragment["config"]["routes"]
    for alias, patch in fragment["config"]["models"].items():
        config["models"][alias].update(patch)
    execution["drivers"] = fragment["execution"]["drivers"]
    for name, patch in fragment["execution"]["callers"].items():
        execution["callers"][name].update(patch)
    return config, execution


def _load_pair(config: dict, execution: dict):
    with patch.object(Path, "is_dir", _plugin_dir_present), patch.object(Path, "is_file", _plugin_manifest_present):
        loaded = HarnessConfig.model_validate(config)
    with patch("harness.execution_resources.shutil.which", _which_claude):
        settings = NativeExecutionConfig.model_validate(execution)
    return loaded, settings


def _caller(tmp_path, **extra):
    return CallerPolicy(
        token_env="HARNESS_TOKEN", workspace_roots=[tmp_path], agent_models=["*"],
        isolation_modes=["sandbox", "native"], max_seconds=60, max_memory_bytes=16 * 1024 * 1024,
        max_pids=16, max_cpus=1, max_concurrent=1, **extra,
    )


def test_old_shape_omits_new_keys_and_matches_golden():
    """古い dump に新しい key は出ない。黄金値は旧の解決のまま。"""
    assert "route" not in ModelPreset(cwd="/tmp").model_dump()
    assert "agent" not in ModelPreset(cwd="/tmp").model_dump()
    assert "routes" not in HarnessConfig().model_dump()
    table = resolution_table()
    assert json.loads(GOLDEN.read_text(encoding="utf-8")) == table
    from tests.test_agent_resolution_golden import load_settings
    settings = load_settings()
    dumped = settings.model_dump()
    assert "drivers" not in dumped
    assert "places" not in dumped["callers"]["taskhub"]
    assert "max_surface" not in dumped["callers"]["taskhub"]


def test_converted_fixture_matches_golden_from_both_shapes():
    """変換した写しと、変換前の写しは同じ黄金値になる。"""
    config, execution, fragment = _fragment()
    old = resolution_table()
    merged_config, merged_execution = _apply(config, execution, fragment)
    loaded, settings = _load_pair(merged_config, merged_execution)
    new = resolution_table(loaded, settings)
    golden = json.loads(GOLDEN.read_text(encoding="utf-8"))
    assert old == golden
    assert new == golden
    policy = settings.callers["taskhub"]
    assert published_agent("taskhub-coding", policy, settings, config=loaded) == {
        "place": "isolated", "surface": "write", "provider": "codex",
        "driver": "codex.app-server", "enforced": True,
    }
    assert published_agent("taskhub-coding-grok", policy, settings, config=loaded) == {
        "place": "host", "surface": "write", "provider": "cursor",
        "driver": "cursor.sdk", "enforced": False,
    }
    assert published_agent("taskhub-review-terra", policy, settings, config=loaded)["surface"] == "exec"


def test_conversion_reports_ack_candidates_and_hides_secrets():
    """承諾候補は一覧にするだけ。設定に紛れた秘密の値は出さない。"""
    config, _execution, fragment = _fragment()
    config = deepcopy(config)
    config["settings"] = {"anthropic_auth_token": SECRET, "cursor_api_key": CURSOR_SECRET}
    execution = json.loads(FIXTURE.joinpath("execution.json").read_text(encoding="utf-8"))
    fragment = convert_agent_config(config, execution)
    text = json.dumps(fragment)
    assert SECRET not in text
    assert CURSOR_SECRET not in text
    assert {item["alias"] for item in fragment["sanction_acknowledgements"]} == {
        "harness-oneshot", "taskhub-coding-sonnet",
    }
    reasons = {item["alias"]: item["reasons"] for item in fragment["sanction_acknowledgements"]}
    assert reasons["taskhub-coding-sonnet"] == ["cross_provider_model"]
    assert reasons["harness-oneshot"] == ["cross_provider_model"]
    assert fragment["config"]["models"]["taskhub-coding"]["agent"] == {"place": "isolated", "surface": "write"}
    assert fragment["config"]["models"]["taskhub-review-terra"]["agent"] == {"place": "isolated", "surface": "exec"}
    assert fragment["config"]["models"]["taskhub-coding-grok"]["agent"] == {"place": "host", "surface": "write"}
    assert fragment["execution"]["callers"]["taskhub"] == {
        "places": ["isolated", "host"], "max_surface": "write",
    }
    codex = fragment["execution"]["drivers"]["codex.app-server"]
    assert codex["credentials"]["codex-chatgpt"]["mode"] == "chatgpt_subscription"
    assert codex["credentials"]["codex-chatgpt"]["auth_file"].endswith("auth.json")
    assert "claude-oauth" in fragment["execution"]["drivers"]["claude.agent-sdk"]["credentials"]
    shared = fragment["config"]["models"]["taskhub-review"]["route"]
    assert fragment["config"]["models"]["taskhub-pm"]["route"] == shared
    assert sanction_reasons("claude.agent-sdk", "claude-sonnet-5", "https://9router.example/v1") == [
        "unofficial_endpoint",
    ]
    assert sanction_reasons("claude.agent-sdk", "cc/claude-sonnet-5-5", None) == []
    assert sanction_reasons("cursor.sdk", "grok-4.7", None) == []


def test_old_shape_still_rejects_profile_model_mismatch():
    """古い形の R3 は残す。"""
    config = HarnessConfig(models={"coding": ModelPreset(
        provider="codex", model="gpt-6-luna", cwd="/tmp", execution_environment="isolated", effort="max",
    )})
    profile = NativeRuntimeProfile(
        provider="codex", model="gpt-6.1-terra", cli_binary="/tmp/codex",
        codex_execution_mode="host_native_coding_v1", credential_mode="chatgpt_subscription",
        credential_name="CODEX_CHATGPT_AUTH", codex_auth_file="/tmp/auth.json",
    )
    settings = type("Settings", (), {
        "agent_sandbox_profiles": {"coding": "reviewed"},
        "runtime_profiles": {"reviewed": profile},
        "agent_cli_binary": None,
        "agent_credential_mode": "runtime_managed",
        "agent_credential_env": None,
        "agent_credential_name": "CLAUDE_CODE_OAUTH_TOKEN",
        "agent_compression_mode": "runtime_managed",
    })()
    with pytest.raises(ValueError, match="differs from the reviewed profile"):
        resolve_agent_model("coding", settings, config=config, resolve_prompts=False)


def test_new_shape_skips_profile_model_equality():
    """route に model がある alias は、古い profile の model と違っても解ける。"""
    config = HarnessConfig(
        routes={"terra": AgentRoute(driver="codex.app-server", model="gpt-6.1-terra", credential="codex-chatgpt")},
        models={"coding": ModelPreset(
            provider="codex", model="gpt-6-luna", cwd="/tmp", effort="high", route="terra",
            agent=AliasAgent(place="isolated", surface="write"),
        )},
    )
    profile = NativeRuntimeProfile(
        provider="codex", model="gpt-6-luna", cli_binary="/tmp/codex",
        codex_execution_mode="host_native_coding_v1", credential_mode="chatgpt_subscription",
        credential_name="CODEX_CHATGPT_AUTH", codex_auth_file="/tmp/auth.json",
    )
    settings = type("Settings", (), {
        "drivers": {"codex.app-server": DriverInstall(
            cli_binary=Path("/tmp/codex"),
            credentials={"codex-chatgpt": {"mode": "chatgpt_subscription", "auth_file": "/tmp/auth.json"}},
        )},
        "agent_sandbox_profiles": {"coding": "reviewed"},
        "runtime_profiles": {"reviewed": profile},
        "agent_compression_mode": "runtime_managed",
    })()
    resolved = resolve_agent_model("coding", settings, config=config, resolve_prompts=False)
    assert resolved.model == "gpt-6.1-terra"
    assert resolved.codex_execution_mode == "host_native_coding_v1"
    assert resolved.backend == "native"


def test_declared_surface_is_a_ceiling(monkeypatch):
    """Claude の surface は選ばれた 1 面ではなく上限。read はまだ受付しない。"""
    monkeypatch.setattr("harness.provider_jail._trusted_binary", lambda value: Path(value))
    config = HarnessConfig(
        routes={"sonnet": AgentRoute(driver="claude.agent-sdk", model="claude-sonnet-5", credential="claude-oauth")},
        models={
            "wide": ModelPreset(cwd="/tmp", route="sonnet", agent=AliasAgent(place="isolated", surface="write")),
            "narrow": ModelPreset(cwd="/tmp", route="sonnet", agent=AliasAgent(place="isolated", surface="none")),
            "reading": ModelPreset(cwd="/tmp", route="sonnet", agent=AliasAgent(place="isolated", surface="read")),
        },
    )
    settings = type("Settings", (), {
        "drivers": {"claude.agent-sdk": DriverInstall(
            cli_binary=Path("/bin/sh"), credentials={"claude-oauth": {"mode": "runtime_managed"}},
        )},
        "agent_cli_binary": Path("/bin/sh"),
        "agent_credential_mode": "runtime_managed",
        "agent_credential_env": None,
        "agent_credential_name": "CLAUDE_CODE_OAUTH_TOKEN",
        "agent_compression_mode": "runtime_managed",
        "agent_sandbox_profiles": {},
        "runtime_profiles": {},
    })()
    wide = resolve_declared_agent(
        "wide", config.preset_for("wide"), settings, config, resolve_preferences=False, resolve_prompts=False,
    )
    narrow = resolve_declared_agent(
        "narrow", config.preset_for("narrow"), settings, config, resolve_preferences=False, resolve_prompts=False,
    )
    assert [item["accepted_tools"] for item in accepted_runs(wide, agent_container=True)] == [
        "none", "exactly host-coding",
    ]
    assert accepted_runs(narrow, agent_container=True) == [{"accepted_tools": "none", "place": "jail"}]
    with pytest.raises(ValueError, match="not admitted"):
        resolve_declared_agent(
            "reading", config.preset_for("reading"), settings, config,
            resolve_preferences=False, resolve_prompts=False,
        )


def test_caller_places_replace_isolation_when_present(tmp_path):
    """places がある Caller は isolation_modes ではなく place で上限を見る。"""
    config = HarnessConfig(
        routes={"grok": AgentRoute(driver="cursor.sdk", model="grok-4.7", credential="cursor-api-key")},
        models={"coding": ModelPreset(
            provider="cursor", model="grok-4.7", cwd="/tmp", route="grok",
            agent=AliasAgent(place="host", surface="write"),
        )},
    )
    settings = type("Settings", (), {
        "drivers": None,
        "runtime_profiles": {},
        "agent_sandbox_profiles": {},
        "agent_cli_binary": None,
        "agent_credential_mode": "runtime_managed",
        "agent_credential_env": None,
        "agent_credential_name": "CLAUDE_CODE_OAUTH_TOKEN",
        "agent_compression_mode": "runtime_managed",
    })()
    isolated_only = _caller(tmp_path, places=["isolated"], max_surface="write")
    host_ok = _caller(tmp_path, places=["host"], max_surface="write")
    assert permitted_agent_execution("coding", isolated_only, settings, config=config) is None
    assert permitted_agent_execution("coding", host_ok, settings, config=config) == "host"
    legacy = CallerPolicy(
        token_env="HARNESS_TOKEN", workspace_roots=[tmp_path], agent_models=["*"],
        isolation_modes=["native"], max_seconds=60, max_memory_bytes=16 * 1024 * 1024,
        max_pids=16, max_cpus=1, max_concurrent=1,
    )
    assert "places" not in legacy.model_dump()
    assert permitted_agent_execution("coding", legacy, settings, config=config) == "host"


def test_route_without_agent_is_not_an_agent():
    """route だけで agent が無い alias は chat のままで、agent 実行にはしない。"""
    config = HarnessConfig(
        routes={"sonnet": AgentRoute(driver="claude.agent-sdk", model="claude-sonnet-5", credential="claude-oauth")},
        models={"chat": ModelPreset(cwd="/tmp", route="sonnet")},
    )
    settings = type("Settings", (), {})()
    with pytest.raises(ValueError, match="route and agent"):
        resolve_agent_model("chat", settings, config=config, resolve_prompts=False)


def test_agent_requires_route_and_place_must_fit_the_driver():
    with pytest.raises(ValidationError, match="agent には route"):
        HarnessConfig(models={"coding": ModelPreset(
            cwd="/tmp", agent=AliasAgent(place="host", surface="write"),
        )})
    with pytest.raises(ValidationError, match="claude.agent-sdk"):
        HarnessConfig(
            routes={"sonnet": AgentRoute(driver="claude.agent-sdk", model="claude-sonnet-5", credential="claude-oauth")},
            models={"coding": ModelPreset(
                cwd="/tmp", route="sonnet", agent=AliasAgent(place="host", surface="write"),
            )},
        )


def test_convert_script_stdout_lists_ack_without_secrets(tmp_path):
    import subprocess
    import sys

    config = yaml_config()
    config["settings"] = {"anthropic_auth_token": SECRET}
    config_path = tmp_path / "config.yml"
    execution_path = tmp_path / "execution.json"
    import yaml
    config_path.write_text(yaml.safe_dump(config), encoding="utf-8")
    execution_path.write_text(FIXTURE.joinpath("execution.json").read_text(encoding="utf-8"), encoding="utf-8")
    config_out = tmp_path / "routes.yml"
    execution_out = tmp_path / "drivers.json"
    result = subprocess.run(
        [sys.executable, "scripts/convert_agent_config.py", str(config_path), str(execution_path),
         "--config-out", str(config_out), "--execution-out", str(execution_out)],
        check=False, capture_output=True, text=True,
    )
    assert result.returncode == 0, result.stderr
    assert SECRET not in result.stdout
    assert SECRET not in config_out.read_text(encoding="utf-8")
    assert SECRET not in execution_out.read_text(encoding="utf-8")
    payload = json.loads(result.stdout)
    assert {item["alias"] for item in payload} == {"harness-oneshot", "taskhub-coding-sonnet"}
