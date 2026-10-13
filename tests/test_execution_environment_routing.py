"""Explicit execution environments: pure routing, with no provider/auth/OS calls."""

from copy import deepcopy
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock

import pytest
from pydantic import ValidationError

from harness.config import HarnessConfig, ModelPreset, RuntimeModelDefinition
from harness.execution_resources import (
    AliasRuntimeProfile, LegacyRuntimeProfile, NativeRuntimeProfile, ResolvedCodexRuntimeProfile,
    agent_execution_mode, content_digest, resolve_agent_model, resolve_runtime_profile,
)
from harness.legacy_runtime import legacy_runtime_snapshot, resolve_legacy_model


def preset(**changes):
    return ModelPreset(provider="codex", model="gpt-6-luna", cwd="/fixture", **changes)


def profile(**changes):
    values = dict(provider="codex", model="gpt-6-luna", cli_binary="/fixture/codex",
                  codex_execution_mode="host_native_coding_v1", credential_mode="chatgpt_subscription",
                  credential_name="CODEX_CHATGPT_AUTH", codex_auth_file="/fixture/auth-not-read.json")
    return NativeRuntimeProfile(**(values | changes))


def settings(reviewed=None, *, mapped=True):
    return SimpleNamespace(
        agent_sandbox_profiles={"coding": "reviewed"} if mapped else {},
        runtime_profiles={"reviewed": reviewed or profile()}, agent_cli_binary=None,
        agent_credential_mode="runtime_managed", agent_credential_env=None,
        agent_credential_name="CLAUDE_CODE_OAUTH_TOKEN", agent_compression_mode="runtime_managed",
    )


@pytest.mark.parametrize("choice", [None, "host", "isolated"])
def test_choice_round_trip_and_historical_omission(choice):
    saved = preset(execution_environment=choice)
    encoded = saved.model_dump(mode="json")
    assert ("execution_environment" in encoded) is (choice is not None)
    assert ModelPreset.model_validate(encoded).execution_environment == choice
    assert saved.execution == "legacy"


@pytest.mark.parametrize("provider", ["codex", "cursor", "gemini", "antigravity", "claude"])
@pytest.mark.parametrize("choice", ["host", "isolated"])
def test_new_provider_matrix(provider, choice):
    allowed = provider == "codex" or (choice == "host" and provider != "claude")
    if allowed:
        assert ModelPreset(provider=provider, cwd="/fixture", execution_environment=choice).execution_environment == choice
    else:
        with pytest.raises(ValidationError, match="not supported"):
            ModelPreset(provider=provider, cwd="/fixture", execution_environment=choice)


def test_runtime_reference_provider_owns_matrix_and_preserves_inheritance():
    saved = ModelPreset(runtime_ref="codex-route", cwd="/fixture", execution_environment="host")
    definition = RuntimeModelDefinition(provider="codex", model="gpt-6-luna", model_provider={"id": "fixture"})
    config = HarnessConfig(models={"coding": saved}, runtime_models={"codex-route": definition})
    effective = config.preset_for("coding")
    assert effective.provider == "codex" and effective.model == "gpt-6-luna"
    assert effective.codex == {"model_provider": {"id": "fixture"}, "sandbox": "workspace-write"}
    assert config.models["coding"].provider == "claude" and config.models["coding"].codex == {}
    bad = preset(runtime_ref="claude-route", execution_environment="host")
    with pytest.raises(ValidationError, match="not supported for claude"):
        HarnessConfig(models={"coding": bad}, runtime_models={
            "claude-route": RuntimeModelDefinition(provider="claude", model="claude-fixture")})


@pytest.mark.parametrize("saved", [{}, {"sandbox": None}, {"sandbox": "read-only"},
                                   {"sandbox": "workspace-write"}, {"sandbox": "danger-full-access"}])
def test_only_explicit_host_defaults_missing_sandbox_without_mutating_saved_config(saved):
    original = deepcopy(saved)
    for choice in (None, "isolated", "host"):
        config = HarnessConfig(models={"coding": preset(codex=deepcopy(saved), execution_environment=choice)})
        effective = config.preset_for("coding")
        expected = (saved.get("sandbox") or "workspace-write") if choice == "host" else saved.get("sandbox")
        assert effective.codex.get("sandbox") == expected
        assert config.models["coding"].codex == original
    assert saved == original


@pytest.mark.parametrize("choice", ["isolated", "host"])
@pytest.mark.parametrize("sandbox", ["externalSandbox", {}, 1])
def test_new_choice_rejects_unknown_sdk_sandbox(choice, sandbox):
    with pytest.raises(ValidationError, match="codex.sandbox requires"):
        preset(execution_environment=choice, codex={"sandbox": sandbox})


@pytest.mark.parametrize("choice", ["isolated", "host"])
def test_new_choice_cannot_bypass_saved_sandbox(choice):
    with pytest.raises(ValidationError, match="dangerously_bypass"):
        preset(execution_environment=choice, codex={"dangerously_bypass_approvals_and_sandbox": True})
    # The new choice is not an implicit migration of historical settings.
    assert preset(codex={"sandbox": "full-access", "dangerously_bypass_approvals_and_sandbox": True})


def test_only_inactive_isolated_preference_accepts_historical_full_access_alias():
    with pytest.raises(ValidationError, match="codex.sandbox requires"):
        preset(execution_environment="host", codex={"sandbox": "full-access"})
    config = HarnessConfig(models={"coding": preset(execution_environment="isolated", codex={"sandbox": "full-access"})})
    resolved = resolve_agent_model("coding", settings(), config=config)
    assert resolved.codex_sandbox == "danger-full-access"
    assert config.models["coding"].codex["sandbox"] == "full-access"


def test_explicit_host_disallows_sdk_auto_review_escalation():
    with pytest.raises(ValidationError, match="approval_mode=deny_all"):
        preset(execution_environment="host", codex={"approval_mode": "auto_review"})
    assert preset(execution_environment="host", codex={"approval_mode": "deny_all"})
    assert preset(codex={"approval_mode": "auto_review"})
    assert preset(execution_environment="isolated", codex={"approval_mode": "auto_review"})


@pytest.mark.parametrize("sandbox", [None, "read-only", "workspace-write", "danger-full-access"])
def test_isolated_retains_only_saved_host_preference_and_does_not_mutate_reviewed_profile(sandbox):
    saved = {} if sandbox is None else {"sandbox": sandbox}
    reviewed = profile()
    original = reviewed.model_dump()
    config = HarnessConfig(models={"coding": preset(execution_environment="isolated", codex=saved)})
    resolved = resolve_agent_model("coding", settings(reviewed), config=config)
    assert isinstance(resolved, ResolvedCodexRuntimeProfile)
    assert resolved.execution_environment == "isolated" and resolved.codex_sandbox == sandbox
    assert resolved.codex_preferences.effort == "low"
    assert reviewed.model_dump() == original and not hasattr(reviewed, "execution_environment")
    assert config.models["coding"].codex == saved
    assert agent_execution_mode("coding", settings(reviewed), config=config) == "sandbox"


def test_isolated_requires_existing_mapping_and_never_falls_back():
    config = HarnessConfig(models={"coding": preset(execution_environment="isolated")})
    with pytest.raises(ValueError, match="reviewed agent_sandbox_profiles mapping"):
        resolve_agent_model("coding", settings(mapped=False), config=config)
    assert agent_execution_mode("coding", settings(mapped=False), config=config) is None
    for direct in (AliasRuntimeProfile(alias="coding"), LegacyRuntimeProfile(backend="legacy", legacy_model="coding")):
        with pytest.raises(ValueError, match="[Ii]solated"):
            resolve_runtime_profile(direct, config=config)


@pytest.mark.parametrize("reviewed", [
    profile(codex_execution_mode="sandbox_exec_v1"),
    profile(codex_execution_mode="sandbox_exec_v1", credential_mode="environment",
            credential_name="OPENAI_API_KEY", credential_env="NOT_READ", codex_auth_file=None),
    profile(model="different-model"),
])
def test_isolated_rejects_unreviewed_mode_credentials_or_model(reviewed):
    config = HarnessConfig(models={"coding": preset(execution_environment="isolated")})
    with pytest.raises(ValueError):
        resolve_agent_model("coding", settings(reviewed), config=config)


def test_identity_revalidation_does_not_read_current_preferences_or_prompts(monkeypatch):
    import harness.execution_resources as resources
    reviewed = profile()
    config = HarnessConfig(models={"coding": preset(execution_environment="isolated")})
    # Later mutable preference edits must not reinterpret an admitted snapshot.
    config.models["coding"].codex = {"sandbox": "future-setting", "timeout": "invalid"}
    config.models["coding"].effort = "invalid"
    config.models["coding"].prompt_file_refs = ["unavailable"]
    monkeypatch.setattr(resources, "resolve_codex_preferences", Mock(side_effect=AssertionError("preferences read")))
    monkeypatch.setattr(resources, "resolve_preset_prompts", Mock(side_effect=AssertionError("prompts read")))
    resolved = resolve_agent_model("coding", settings(reviewed), config=config, resolve_preferences=False)
    assert resolved.model_dump() == {**reviewed.model_dump(), "execution_environment": "isolated"}


def test_historical_mapping_and_identity_are_unchanged():
    reviewed = profile()
    config = HarnessConfig(models={"coding": preset()})
    resolved = resolve_agent_model("coding", settings(reviewed), config=config)
    assert resolved.execution_environment is None and resolved.codex_sandbox == "workspace-write"
    assert resolve_agent_model("coding", settings(reviewed), config=config, resolve_preferences=False) is reviewed
    assert isinstance(resolve_agent_model("coding", settings(mapped=False), config=config), LegacyRuntimeProfile)


@pytest.mark.parametrize("sandbox", ["workspace-write", "danger-full-access"])
def test_old_sandbox_exec_mode_still_rejects_non_read_only(sandbox):
    reviewed = profile(codex_execution_mode="sandbox_exec_v1")
    config = HarnessConfig(models={"coding": preset(codex={"sandbox": sandbox})})
    with pytest.raises(ValueError, match="requires read-only"):
        resolve_agent_model("coding", settings(reviewed), config=config)


def test_host_bypasses_mapping_even_when_reviewed_model_differs():
    config = HarnessConfig(models={"coding": preset(execution_environment="host")})
    resolved = resolve_agent_model("coding", settings(profile(model="different-model")), config=config)
    assert resolved == LegacyRuntimeProfile(backend="legacy", legacy_model="coding")
    assert agent_execution_mode("coding", settings(), config=config) == "host"
    assert resolve_legacy_model("coding", config)[1].codex["sandbox"] == "workspace-write"


@pytest.mark.parametrize("provider", ["cursor", "gemini", "antigravity"])
def test_other_explicit_host_providers_use_existing_legacy_adapter(provider):
    config = HarnessConfig(models={"coding": ModelPreset(provider=provider, execution_environment="host", cwd="/fixture")})
    assert isinstance(resolve_agent_model("coding", settings(), config=config), LegacyRuntimeProfile)


def test_legacy_snapshot_pins_explicit_host_and_effective_default(monkeypatch):
    import harness.legacy_runtime as legacy
    config = HarnessConfig(models={"coding": preset(execution_environment="host")})
    monkeypatch.setattr(legacy, "get_config", lambda: config)
    monkeypatch.setattr(legacy, "version", lambda package: "fixture-sdk")
    snapshot = legacy_runtime_snapshot("coding")
    assert snapshot["execution_environment"] == "host" and snapshot["isolation"] == "native"
    assert snapshot["runtime_config_digest"] == content_digest({
        "preset": config.models["coding"].model_dump(mode="json"), "runtime_model": None,
        "effective_codex_sandbox": "workspace-write",
    })
    config.models["coding"] = preset()
    historical = legacy_runtime_snapshot("coding")
    assert "execution_environment" not in historical
    assert historical["runtime_config_digest"] == content_digest({
        "preset": config.models["coding"].model_dump(mode="json"), "runtime_model": None,
    })


async def test_session_isolated_rejects_before_cache_database_auth_or_provider(monkeypatch):
    import harness.session as session
    config = HarnessConfig(models={"coding": preset(execution_environment="isolated")})
    monkeypatch.setattr(session, "get_config", lambda: config)
    monkeypatch.setattr(session, "sessions", {"existing": SimpleNamespace(provider="codex")})
    monkeypatch.setattr(session, "_cache_identity", Mock(side_effect=AssertionError("cache lookup")))
    monkeypatch.setattr(session, "lookup_runtime_session", AsyncMock(side_effect=AssertionError("database resume")))
    monkeypatch.setattr(session, "build_options", Mock(side_effect=AssertionError("auth read")))
    monkeypatch.setattr(session, "_build_registered_runtime_session", AsyncMock(side_effect=AssertionError("provider launch")))
    with pytest.raises(session.SDKConnectionError, match="Isolated execution"):
        await session.get_or_resume_client("existing", "coding")


def test_explicit_host_cache_identity_pins_environment_and_sdk_sandbox():
    from harness.session import _cache_identity
    args = ("codex", "coding", "gpt-6-luna", [], None)
    historical = _cache_identity(*args)
    assert _cache_identity(*args, codex_sandbox="danger-full-access") == historical
    identities = {_cache_identity(*args, execution_environment="host", codex_sandbox=value)
                  for value in ("read-only", "workspace-write", "danger-full-access")}
    assert len(identities) == 3 and historical not in identities


async def test_session_explicit_host_passes_effective_sandbox_to_existing_adapter(monkeypatch):
    import harness.session as session
    config = HarnessConfig(models={"coding": preset(execution_environment="host")})
    monkeypatch.setattr(session, "get_config", lambda: config)
    builder = Mock(return_value=SimpleNamespace(provider="codex"))
    monkeypatch.setattr(session, "RUNTIME_PROVIDER_REGISTRY", {
        "codex": session.RuntimeProviderSpec(builder, "codex")})
    await session.get_or_resume_client(None, "coding")
    assert builder.call_args.args[0].codex["sandbox"] == "workspace-write"
    assert config.models["coding"].codex == {}


async def test_switching_to_explicit_host_discards_old_cached_and_persisted_session(monkeypatch):
    import harness.session as session
    config = HarnessConfig(models={"coding": preset(execution_environment="host")})
    monkeypatch.setattr(session, "get_config", lambda: config)
    cached = SimpleNamespace(provider="codex", disconnect=AsyncMock())
    monkeypatch.setattr(session, "sessions", {"existing": cached})
    monkeypatch.setattr(session, "session_last_used", {})
    monkeypatch.setattr(session, "session_cache_identities", {
        "existing": session._cache_identity("codex", "coding", "gpt-6-luna", [], None)})
    resume = AsyncMock(side_effect=AssertionError("old persisted session cannot resume"))
    monkeypatch.setattr(session, "lookup_runtime_session", resume)
    replacement = SimpleNamespace(provider="codex")
    builder = Mock(return_value=replacement)
    monkeypatch.setattr(session, "RUNTIME_PROVIDER_REGISTRY", {"codex": session.RuntimeProviderSpec(builder, "codex")})
    result, was_resumed = await session.get_or_resume_client("existing", "coding")
    assert result is replacement and was_resumed is False
    cached.disconnect.assert_awaited_once()
    assert builder.call_args.args[2] is None
    resume.assert_not_awaited()
