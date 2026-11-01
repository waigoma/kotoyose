"""legacy-backed profile の admission、実 process 停止、durable Attempt を検証する。"""

import asyncio
import copy
import contextlib
import ctypes
from dataclasses import replace
from datetime import datetime, timedelta, timezone
import os
import json
from pathlib import Path
import signal
import sys
from types import SimpleNamespace
from unittest.mock import AsyncMock, MagicMock
from uuid import uuid4

import asyncpg
import pytest
import pytest_asyncio
from fastapi.testclient import TestClient
from pydantic import ValidationError

from harness import config as config_module
from harness import db, agent_interactions, activity
from harness.interactions import list_interactions
from harness import legacy_agent
from harness.capabilities import capability_manifest
from harness.config import HarnessConfig, ModelPreset, RuntimeModelDefinition
from harness.execution_admission import ExecutionAdmission
from harness.execution_contract import AgentExecution, CommandExecution, ExecutionInput, ExecutionRequirements, ResumeRequest
from harness.execution_resources import (
    AgentDefinition, CallerPolicy, ExecutionBudget, ExecutionError, ExecutionGrant, InputText,
    NativeExecutionConfig, TimeoutPolicy, WorkspaceRegistration, agent_model_allowed, canonical_json,
    content_digest, resolve_runtime_profile,
)
from harness.execution_resume import build_resume_manifest
from harness.execution_service import ExecutionService, NATIVE_CLAUDE_SDK_VERSION
from harness.execution_store import ExecutionStore
from harness.execution_snapshot import resolved_attempt_snapshot
from harness.legacy_agent import LegacyAgentJob, LegacyAgentWorker, stop_recovered_group
from harness.legacy_agent_runner import _usage
from harness.legacy_runtime import legacy_runtime_snapshot
from harness.native_claude import NativeAgentResult
from harness.native_claude import _build_options
from harness.provider_jail import provider_environment
from harness.process_identity import capture_process_identity
from harness.runtime.cursor import _normalize_usage
from harness.runtime.resume import ResumeSupport
from harness.session import RUNTIME_PROVIDER_REGISTRY
from tests.test_execution_resources import _MemoryStore


ROOT = Path(__file__).resolve().parents[1]
RUNNER = (sys.executable, "-m", "tests.legacy_provider_runner")


@pytest.fixture
def legacy_config(tmp_path, monkeypatch):
    monkeypatch.setenv("PYTHONPATH", str(ROOT) + os.pathsep + str(ROOT / "src"))
    monkeypatch.setenv("PYTHON_DOTENV_DISABLED", "1")
    monkeypatch.setenv("LEGACY_TEST_TOKEN", "test-only")
    cfg = HarnessConfig(models={"grok": ModelPreset(provider="cursor", model="grok-test")})
    monkeypatch.setattr(config_module, "_config", cfg)
    cli_binary = tmp_path / "claude-test-cli"
    cli_binary.write_text("#!/bin/sh\nexit 0\n")
    cli_binary.chmod(0o755)
    return NativeExecutionConfig.model_validate({
        "schema_version": "1", "image_id": "sha256:" + "a" * 64,
        "agent_cli_binary": str(cli_binary),
        "runtime_profiles": {"coding": {"backend": "legacy", "legacy_model": "grok"}},
        "callers": {"caller": {
            "token_env": "LEGACY_TEST_TOKEN", "workspace_roots": [str(tmp_path)],
            "isolation_modes": ["sandbox", "native"], "runtime_profiles": ["coding"],
            "provenance": ["trusted", "project"], "max_seconds": 30,
            "max_memory_bytes": 512 * 1024 * 1024, "max_pids": 64, "max_cpus": 2, "max_concurrent": 1,
        }},
    })


def _worker():
    return SimpleNamespace(probe=AsyncMock(return_value=True), execute=AsyncMock(), stop=AsyncMock(return_value="confirmed"))


def _case(config, workspace):
    workspace.mkdir(exist_ok=True)
    now = datetime.now(timezone.utc)
    resources = {
        "timeout": TimeoutPolicy(schema_version="1", kind="timeout_policy", soft_seconds=1, hard_seconds=20, grace_seconds=0.1),
        "budget": ExecutionBudget(schema_version="1", kind="budget", reservation_ref="test", mode="observed",
                                  deadline=now + timedelta(minutes=1), memory_bytes=512 * 1024 * 1024,
                                  pids_limit=64, cpus=2, output_limit_bytes=2048),
        "definition": AgentDefinition(schema_version="1", kind="agent_definition", instructions="Implement task.",
                                      output_contract="text", max_turns=3, timeout_policy_ref="timeout"),
        "input": InputText(schema_version="1", kind="text", text="task data", provenance="project"),
        "grant": ExecutionGrant(schema_version="1", kind="grant", grant_id="test", version=1,
                                caller_run_ref="run", workspace_ref="workspace-1", isolation="native", network="none",
                                runtime_profiles=["coding"], resource_refs=["timeout", "budget", "definition", "input", "builtin:sandbox-exec@1"],
                                policy_ref="test", not_before=now - timedelta(seconds=1), expires_at=now + timedelta(minutes=1),
                                max_seconds=30, delegation="none"),
    }
    info = workspace.stat()
    store = _MemoryStore(resources, {"id": "workspace-1", "path": str(workspace), "device": info.st_dev,
                                    "inode": info.st_ino, "generation": 0})
    store.artifact_retention = SimpleNamespace()
    store.workspace_retention = SimpleNamespace()
    service = ExecutionService(config, store, _worker())
    request = AgentExecution(schema_version="1", kind="agent", idempotency_key="one", caller_run_ref="run",
                             workspace_ref="workspace-1", execution_grant_ref="grant", budgets_ref="budget",
                             agent_definition_ref="definition", runtime_profile="coding",
                             requirements=ExecutionRequirements(isolation="native"),
                             inputs=[ExecutionInput(kind="task_request", provenance="project", content_ref="input")],
                             tool_refs=["builtin:sandbox-exec@1"])
    return service, request


def _model_case(config, workspace, alias):
    service, old_request = _case(config, workspace)
    service.config.agent_cli_binary = Path("/bin/sh")
    request = old_request.model_copy(update={
        "runtime_profile": None, "model": alias, "requirements": ExecutionRequirements(),
    })
    return service, request


async def test_agent_model_sandbox_alias_pins_runtime_and_resume_change(legacy_config, tmp_path):
    config_module.get_config().models["claude-agent"] = ModelPreset(
        provider="claude", model="claude-sonnet-4-5", anthropic_base_url="https://router.example/v1",
        anthropic_auth_token_env="ROUTER_TEST_TOKEN",
    )
    service, request = _model_case(legacy_config, tmp_path / "workspace", "claude-agent")
    service.store.resources["grant"].isolation = "sandbox"
    service.store.resources["grant"].agent_models = ["claude-agent"]
    policy = legacy_config.callers["caller"].model_copy(update={"agent_models": ["claude-agent"]})
    snapshot = await service.admission.resolve("caller", policy, request)
    assert (snapshot["alias"], snapshot["backend"], snapshot["model"], snapshot["isolation"]) == (
        "claude-agent", "native", "claude-sonnet-4-5", "sandbox",
    )
    assert snapshot["base_url"] == "https://router.example/v1"
    assert snapshot["credential_env"] == "ROUTER_TEST_TOKEN"
    assert snapshot["credential_name"] == "ANTHROPIC_AUTH_TOKEN"
    assert snapshot["cli_binary"] == str(Path("/bin/sh").resolve())
    config_module.get_config().models["claude-agent"].model = "claude-changed"
    changed = await service.admission.resolve("caller", policy, request)
    changed["generation"] = snapshot["generation"] + 1
    resume = ResumeRequest(schema_version="1", execution=request,
                           predecessor_snapshot_digest=content_digest(snapshot))
    previous = {"id": "attempt", "snapshot": snapshot, "request": {"caller_run_ref": "run"},
                "workspace_id": snapshot["workspace_id"], "generation": snapshot["generation"]}
    with pytest.raises(ExecutionError) as mismatch:
        build_resume_manifest("caller", previous, [], resume, changed,
                              ResumeSupport(("durable_state",), "test"))
    assert mismatch.value.reason_code == "runtime_mismatch"


async def test_agent_model_host_alias_uses_legacy_backend(legacy_config, tmp_path):
    service, request = _model_case(legacy_config, tmp_path / "workspace", "grok")
    assert AgentExecution.model_validate(request.model_dump(mode="json")).model == "grok"
    for names in ({"model": None, "runtime_profile": None}, {"model": "grok", "runtime_profile": "coding"}):
        with pytest.raises(ValidationError, match="Exactly one of model or runtime_profile"):
            AgentExecution.model_validate({**request.model_dump(mode="json"), **names})
    snapshot = await service.admission.resolve("caller", legacy_config.callers["caller"], request)
    assert (snapshot["alias"], snapshot["backend"], snapshot["legacy_model"], snapshot["isolation"]) == (
        "grok", "legacy", "grok", "native",
    )
    assert snapshot["worker_id"] == "local-legacy-agent"
    assert "runtime_profile" not in snapshot


async def test_agent_model_isolation_and_allowlist_bounds(legacy_config, tmp_path):
    service, request = _model_case(legacy_config, tmp_path / "workspace", "grok")
    policy = legacy_config.callers["caller"]
    explicit = request.model_copy(update={"requirements": ExecutionRequirements(isolation="sandbox")})
    with pytest.raises(ExecutionError, match="requires isolation=native") as mismatch:
        await service.admission.resolve("caller", policy, explicit)
    assert mismatch.value.status == 422
    with pytest.raises(ExecutionError, match="Isolation mode is outside caller ceiling"):
        await service.admission.resolve("caller", policy.model_copy(update={"isolation_modes": ["sandbox"]}), request)
    with pytest.raises(ExecutionError, match="outside caller or grant scope"):
        await service.admission.resolve("caller", policy.model_copy(update={"agent_models": ["other"]}), request)
    with pytest.raises(ExecutionError, match="outside caller or grant scope"):
        await service.admission.resolve("caller", policy.model_copy(update={"agent_models": []}), request)
    unrestricted = policy.model_copy(update={"agent_models": ["*"]})
    assert (await service.admission.resolve("caller", unrestricted, request))["backend"] == "legacy"


async def test_agent_access_requires_caller_and_grant_authority(legacy_config, tmp_path, monkeypatch):
    service, request = _model_case(legacy_config, tmp_path / "workspace", "grok")
    old_request = request.model_copy(update={"model": None, "runtime_profile": "coding",
                                     "requirements": ExecutionRequirements(isolation="native")})
    policy = legacy_config.callers["caller"]
    no_access = policy.model_copy(update={"runtime_profiles": []})
    with pytest.raises(ExecutionError, match="outside caller or grant scope") as denied:
        await service.admission.resolve("caller", no_access, request)
    assert denied.value.status == 403
    with pytest.raises(ExecutionError, match="outside caller or grant scope") as denied:
        await service.admission.resolve("caller", no_access, old_request)
    assert denied.value.status == 403
    grant = service.store.resources["grant"]
    grant.runtime_profiles = []
    with pytest.raises(ExecutionError, match="outside caller or grant scope"):
        await service.admission.resolve("caller", policy, request)
    grant.agent_models = []
    with pytest.raises(ExecutionError, match="outside caller or grant scope"):
        await service.admission.resolve("caller", policy, request)

    data = legacy_config.model_dump(mode="json")
    data["callers"]["caller"].pop("runtime_profiles")
    config = NativeExecutionConfig.model_validate(data)
    with pytest.raises(ValueError, match="explicitly configured native worker"):
        config.validate_credentials()

    config_module.get_config().models["claude-agent"] = ModelPreset(provider="claude", model="claude-sonnet-4-5")
    monkeypatch.setattr("harness.execution_resources.shutil.which", lambda _: None)
    data.pop("agent_cli_binary", None)
    NativeExecutionConfig.model_validate(data)  # Claude alias にアクセス権がない Caller は CLI を要求しない。
    data["callers"]["caller"]["agent_models"] = ["claude-agent"]
    with pytest.raises(ValidationError, match="agent_cli_binary is required"):
        NativeExecutionConfig.model_validate(data)
    monkeypatch.setattr("harness.execution_resources.shutil.which", lambda _: "/bin/sh")
    assert NativeExecutionConfig.model_validate(data).agent_cli_binary == Path("/bin/sh").resolve()


async def test_agent_wildcard_still_obeys_isolation_and_grant(legacy_config, tmp_path):
    service, request = _model_case(legacy_config, tmp_path / "workspace", "grok")
    policy = legacy_config.callers["caller"].model_copy(update={"agent_models": ["*"]})
    grant = service.store.resources["grant"]
    grant.agent_models = ["*"]
    assert (await service.admission.resolve("caller", policy, request))["backend"] == "legacy"
    with pytest.raises(ExecutionError, match="Isolation mode is outside caller ceiling"):
        await service.admission.resolve(
            "caller", policy.model_copy(update={"isolation_modes": ["sandbox"]}), request,
        )
    grant.agent_models = []
    with pytest.raises(ExecutionError, match="outside caller or grant scope"):
        await service.admission.resolve("caller", policy, request)


async def test_old_runtime_profile_wire_shape_matches_main(legacy_config, tmp_path):
    service, request = _case(legacy_config, tmp_path / "workspace")
    snapshot = await service.admission.resolve("caller", legacy_config.callers["caller"], request)
    stable = copy.deepcopy(snapshot)
    stable["workspace_path"] = "<workspace>"
    stable["workspace_device"] = 0
    stable["workspace_inode"] = 0
    stable["deadline"] = "<deadline>"
    stable["budget"]["deadline"] = "<deadline>"
    stable["grant"]["not_before"] = "<not_before>"
    stable["grant"]["expires_at"] = "<expires_at>"
    stable["sdk_version"] = "<sdk_version>"
    stable["runtime_config_digest"] = "<runtime_config_digest>"
    golden = ROOT / "tests" / "fixtures"
    assert canonical_json(request.model_dump(mode="json")).encode() == (
        golden / "legacy_runtime_profile_request.json"
    ).read_bytes()
    assert canonical_json(stable).encode() == (golden / "legacy_runtime_profile_snapshot.json").read_bytes()


def test_runtime_profile_fallback_maps_only_declared_aliases(legacy_config, capsys):
    data = legacy_config.model_dump(mode="json")
    data["runtime_profiles"].update({
        "claude-alias": {"alias": "claude-agent", "cli_binary": "/bin/sh"},
        "orphan": {"provider": "claude", "model": "claude-sonnet-4-5", "cli_binary": "/bin/sh",
                   "credential_mode": "runtime_managed"},
    })
    data["callers"]["caller"]["runtime_profiles"] = ["coding", "claude-alias", "orphan"]
    config = NativeExecutionConfig.model_validate(data)
    policy = config.callers["caller"]
    assert agent_model_allowed("grok", policy, config.runtime_profiles)
    assert agent_model_allowed("claude-agent", policy, config.runtime_profiles)
    assert not agent_model_allowed("orphan", policy, config.runtime_profiles)
    assert "native.runtime_profile.alias_missing" in capsys.readouterr().out


def test_profile_union_preserves_claude_and_validates_aliases(legacy_config, monkeypatch):
    data = legacy_config.model_dump(mode="json")
    data["runtime_profiles"]["claude"] = {
        "provider": "claude", "model": "claude-sonnet-4-5", "cli_binary": "/bin/sh", "credential_mode": "runtime_managed",
    }
    config = NativeExecutionConfig.model_validate_json(json.dumps(data))
    assert config.runtime_profiles["coding"].backend == "legacy"
    assert config.runtime_profiles["claude"].backend == "native"
    for alias in ("missing", "claude"):
        config_module.get_config().models["claude"] = ModelPreset()
        data["runtime_profiles"]["coding"]["legacy_model"] = alias
        parsed = NativeExecutionConfig.model_validate(data)
        with pytest.raises(ValueError):
            resolve_runtime_profile(parsed.runtime_profiles["coding"])
    data["runtime_profiles"]["coding"]["legacy_model"] = "grok"
    cfg = config_module.get_config()
    cfg.runtime_models["runtime"] = RuntimeModelDefinition(provider="cursor", model="grok-resolved")
    cfg.models["grok"] = ModelPreset(runtime_ref="runtime")
    assert NativeExecutionConfig.model_validate(data).runtime_profiles["coding"].legacy_model == "grok"
    monkeypatch.delitem(RUNTIME_PROVIDER_REGISTRY, "cursor")
    with pytest.raises(ValueError, match="adapter"):
        resolve_runtime_profile(NativeExecutionConfig.model_validate(data).runtime_profiles["coding"])


def test_alias_profile_resolves_provider_and_rejects_bad_references(legacy_config):
    cfg = config_module.get_config()
    cfg.models["review"] = ModelPreset(provider="claude", model="claude-sonnet-4-5")
    data = legacy_config.model_dump(mode="json")
    data["runtime_profiles"]["review"] = {
        "alias": "review", "cli_binary": "/bin/sh", "credential_mode": "environment",
        "credential_env": "PROFILE_TEST_TOKEN",
    }
    profiles = NativeExecutionConfig.model_validate(data).runtime_profiles
    assert profiles["review"].backend == "alias"
    assert resolve_runtime_profile(profiles["review"]).model == "claude-sonnet-4-5"
    data["runtime_profiles"]["review"].pop("credential_mode")
    data["runtime_profiles"]["review"].pop("credential_env")
    assert resolve_runtime_profile(NativeExecutionConfig.model_validate(data).runtime_profiles["review"]).credential_mode == "runtime_managed"
    data["runtime_profiles"]["coding"] = {"alias": "grok"}
    assert resolve_runtime_profile(NativeExecutionConfig.model_validate(data).runtime_profiles["coding"]).backend == "legacy"
    data["runtime_profiles"]["review"]["alias"] = "missing"
    with pytest.raises(ValueError, match="Unknown models alias"):
        resolve_runtime_profile(NativeExecutionConfig.model_validate(data).runtime_profiles["review"])
    data["runtime_profiles"]["review"]["alias"] = "review"
    cfg.models["review"].model = "sonnet"
    with pytest.raises(ValueError, match="explicit model identifier"):
        resolve_runtime_profile(NativeExecutionConfig.model_validate(data).runtime_profiles["review"])


async def test_alias_claude_admission_pins_model_after_alias_edit(legacy_config, tmp_path, monkeypatch):
    cfg = config_module.get_config()
    cfg.models["review"] = ModelPreset(provider="claude", model="claude-sonnet-4-5")
    monkeypatch.setenv("PROFILE_TEST_TOKEN", "test-only")
    data = legacy_config.model_dump(mode="json")
    data["runtime_profiles"]["other"] = data["runtime_profiles"]["coding"]
    data["runtime_profiles"]["coding"] = {
        "alias": "review", "cli_binary": "/bin/sh", "credential_mode": "environment",
        "credential_env": "PROFILE_TEST_TOKEN",
    }
    config = NativeExecutionConfig.model_validate(data)
    service, request = _case(config, tmp_path / "workspace")
    request.requirements.isolation = "sandbox"
    service.store.resources["grant"].isolation = "sandbox"
    snapshot = await service.admission.resolve("caller", config.callers["caller"], request)
    assert (snapshot["alias"], snapshot["backend"], snapshot["provider"], snapshot["model"]) == (
        "review", "native", "claude", "claude-sonnet-4-5",
    )
    cfg.models["review"].model = "claude-opus-4-1"
    changed = await service.admission.resolve("caller", config.callers["caller"], request)
    assert changed["model"] == "claude-opus-4-1" and changed["model"] != snapshot["model"]
    changed["generation"] = snapshot["generation"] + 1
    resume = ResumeRequest(schema_version="1", execution=request,
                           predecessor_snapshot_digest=content_digest(snapshot))
    previous = {"id": "attempt", "snapshot": snapshot, "request": {"caller_run_ref": "run"},
                "workspace_id": snapshot["workspace_id"], "generation": snapshot["generation"]}
    with pytest.raises(ExecutionError) as mismatch:
        build_resume_manifest("caller", previous, [], resume, changed,
                              ResumeSupport(("durable_state",), "test"))
    assert mismatch.value.reason_code == "runtime_mismatch"
    service.store.prepare_operation = AsyncMock(return_value="operation")
    service.store.resolve_operation = AsyncMock()
    service.agent_executor.runtime.execute = AsyncMock(return_value=NativeAgentResult(
        status="succeeded", reason="completed", content=b"", stop_confirmation="confirmed", usage=_usage(None),
    ))
    await service.agent_executor.execute({"id": "attempt", "principal": "caller", "snapshot": snapshot,
                                          "generation": snapshot["generation"]}, asyncio.Event())
    job = service.agent_executor.runtime.execute.await_args.args[0]
    assert job.model == "claude-sonnet-4-5"
    assert job.generation == snapshot["generation"]


async def test_router_alias_pins_endpoint_and_scopes_provider_environment(legacy_config, tmp_path, monkeypatch):
    cfg = config_module.get_config()
    cfg.runtime_models["router"] = RuntimeModelDefinition(
        provider="claude", model="cc/claude-sonnet-5", anthropic_base_url="https://router.example/v1",
        anthropic_auth_token_env="PROFILE_ROUTER_TOKEN",
    )
    cfg.models["review"] = ModelPreset(provider="claude", model="cc/claude-sonnet-5", runtime_ref="router")
    monkeypatch.setenv("PROFILE_ROUTER_TOKEN", "router-secret")
    data = legacy_config.model_dump(mode="json")
    data["runtime_profiles"]["other"] = data["runtime_profiles"]["coding"]
    data["runtime_profiles"]["coding"] = {"alias": "review", "cli_binary": "/bin/sh"}
    config = NativeExecutionConfig.model_validate(data)
    resolved = resolve_runtime_profile(config.runtime_profiles["coding"])
    assert (resolved.model, resolved.base_url, resolved.credential_mode, resolved.credential_env,
            resolved.credential_name) == (
                "cc/claude-sonnet-5", "https://router.example/v1", "environment", "PROFILE_ROUTER_TOKEN",
                "ANTHROPIC_AUTH_TOKEN",
            )
    data["runtime_profiles"]["coding"]["credential_mode"] = "runtime_managed"
    override = NativeExecutionConfig.model_validate(data)
    assert resolve_runtime_profile(override.runtime_profiles["coding"]).credential_mode == "environment"
    service, request = _case(config, tmp_path / "workspace")
    request.requirements.isolation = "sandbox"
    service.store.resources["grant"].isolation = "sandbox"
    snapshot = await service.admission.resolve("caller", config.callers["caller"], request)
    assert snapshot["base_url"] == "https://router.example/v1"
    assert snapshot["credential_env"] == "PROFILE_ROUTER_TOKEN"
    cfg.runtime_models["router"].anthropic_base_url = "https://other-router.example/v1"
    service.store.prepare_operation = AsyncMock(return_value="operation")
    service.store.resolve_operation = AsyncMock()
    service.store.append_event = AsyncMock()
    service.worker.execute = AsyncMock(return_value=SimpleNamespace(
        status="succeeded", stop_confirmation="confirmed", exit_code=0,
    ))

    async def run_provider(job, cancel, execute_tool, **kwargs):
        await execute_tool(("echo", "hello"), ".")
        return NativeAgentResult(
            status="succeeded", reason="completed", content=b"", stop_confirmation="confirmed", usage=_usage(None),
        )

    service.agent_executor.runtime.execute = AsyncMock(side_effect=run_provider)
    await service.agent_executor.execute({"id": "attempt", "principal": "caller", "snapshot": snapshot,
                                          "generation": 0}, asyncio.Event())
    job = service.agent_executor.runtime.execute.await_args.args[0]
    assert job.base_url == "https://router.example/v1"
    options = _build_options(job, Path("/usr/bin/env"), tmp_path, None)
    provider_env = provider_environment(options.env)
    assert provider_env["ANTHROPIC_BASE_URL"] == "https://router.example/v1"
    assert provider_env["ANTHROPIC_AUTH_TOKEN"] == "router-secret"
    assert "router-secret" not in str(service.worker.execute.await_args.args[0].env)
    assert service.worker.execute.await_args.args[0].env == {}
    changed = await service.admission.resolve("caller", config.callers["caller"], request)
    changed["generation"] = snapshot["generation"] + 1
    resume = ResumeRequest(schema_version="1", execution=request,
                           predecessor_snapshot_digest=content_digest(snapshot))
    previous = {"id": "attempt", "snapshot": snapshot, "request": {"caller_run_ref": "run"},
                "workspace_id": snapshot["workspace_id"], "generation": snapshot["generation"]}
    with pytest.raises(ExecutionError) as mismatch:
        build_resume_manifest("caller", previous, [], resume, changed,
                              ResumeSupport(("durable_state",), "test"))
    assert mismatch.value.reason_code == "runtime_mismatch"


async def test_alias_legacy_admission_pins_alias_and_model(legacy_config, tmp_path):
    data = legacy_config.model_dump(mode="json")
    data["runtime_profiles"]["coding"] = {"alias": "grok"}
    config = NativeExecutionConfig.model_validate(data)
    service, request = _case(config, tmp_path / "workspace")
    snapshot = await service.admission.resolve("caller", config.callers["caller"], request)
    assert (snapshot["alias"], snapshot["backend"], snapshot["provider"], snapshot["model"]) == (
        "grok", "legacy", "cursor", "grok-test",
    )
    config_module.get_config().models["grok"].model = "changed"
    with pytest.raises(ExecutionError, match="changed after admission"):
        await service.agent_executor.execute({"snapshot": snapshot}, asyncio.Event())


@pytest.mark.parametrize("case", ["allowed", "sandbox", "policy", "client", "mcp", "image", "resume", "compression", "credential", "worker", "grant", "scope", "command"])
async def test_legacy_admission_requires_explicit_host_and_rejects_unsupported(legacy_config, tmp_path, case):
    service, request = _case(legacy_config, tmp_path / "workspace")
    policy = legacy_config.callers["caller"]
    if case == "sandbox":
        request.requirements.isolation = "sandbox"
    elif case == "policy":
        policy.isolation_modes = ["sandbox"]
    elif case == "client":
        request.tool_refs = ["client-tool"]
    elif case == "mcp":
        request.mcp_refs = ["mcp-ref"]
    elif case == "image":
        request.inputs[0].kind = "image"
    elif case == "compression":
        request.requirements.capabilities = ["runtime_managed_compression"]
    elif case == "credential":
        request.requirements.capabilities = ["credential_isolation"]
    elif case == "worker":
        request.requirements.worker_requirements.native = "forbidden"
    elif case == "grant":
        service.store.resources["grant"].isolation = "sandbox"
    elif case == "scope":
        policy.runtime_profiles = []
    elif case == "command":
        request = CommandExecution(schema_version="1", kind="command", idempotency_key="one", caller_run_ref="run",
                                   workspace_ref="workspace-1", execution_grant_ref="grant", budgets_ref="budget",
                                   command_spec_ref="command", argv_ref="args", cwd_ref="cwd", timeout_policy_ref="timeout",
                                   requirements=ExecutionRequirements(isolation="native"))
    if case == "resume":
        resume = ResumeRequest(schema_version="1", execution=request, predecessor_snapshot_digest="a" * 64)
        with pytest.raises(ExecutionError, match="do not support resume"):
            await service.admission.resolve_resume("caller", policy, {"snapshot": {"backend": "legacy"}}, resume, ResumeSupport((), "unsupported"))
    elif case != "allowed":
        with pytest.raises(ExecutionError):
            await service.admission.resolve("caller", policy, request)
    else:
        snapshot = await service.admission.resolve("caller", policy, request)
        assert snapshot["backend"] == "legacy" and snapshot["provider"] == "cursor"
        assert snapshot["model"] == "grok-test" and snapshot["legacy_model"] == "grok"
        assert snapshot["runtime_ref"] is None and snapshot["sdk_version"]
        assert snapshot["tools_mode"] == "provider_native" and snapshot["isolation"] == "native"
        assert snapshot["credential_mode"] == "shared_host" and snapshot["network"] == "unrestricted"
        assert snapshot["worker_id"] == "local-legacy-agent"


async def test_legacy_capabilities_and_startup_need_no_claude_jail(legacy_config, monkeypatch):
    assert capability_manifest().capabilities["native"].status == "unsupported"
    store = MagicMock()
    store.initialize = AsyncMock()
    store.active = AsyncMock(return_value=[])
    lease = SimpleNamespace(fetchval=AsyncMock(return_value=True), execute=AsyncMock())
    store.pool.acquire = AsyncMock(return_value=lease)
    store.pool.release = AsyncMock()
    service = ExecutionService(legacy_config, store, _worker())
    service.hub.recover = AsyncMock()
    service.hub.start_background = MagicMock()
    for name in ("agent_work_time_v1", "provider_usage_limit_v1", "native_resume_required_v1"):
        assert service.manifest.capabilities[name].status == "supported"
    native = service.manifest.capabilities["native"]
    assert native.status == "supported" and "no credential isolation" in native.reason
    monkeypatch.setattr("harness.execution_service.version", lambda _: pytest.fail("Claude SDK pin checked"))
    monkeypatch.setattr("harness.execution_service.shutil.which", lambda _: pytest.fail("bwrap checked"))
    await service.start()
    await service.close()
    del config_module.get_config().models["grok"]
    await service.start()
    await service.close()


async def test_startup_skips_broken_alias_profile_and_admission_rejects_only_it(legacy_config, tmp_path, monkeypatch):
    data = legacy_config.model_dump(mode="json")
    data["runtime_profiles"]["broken"] = {"alias": "deleted-review", "cli_binary": "/bin/sh"}
    config = NativeExecutionConfig.model_validate(data)
    store = MagicMock()
    store.initialize = AsyncMock()
    store.active = AsyncMock(return_value=[])
    lease = SimpleNamespace(fetchval=AsyncMock(return_value=True), execute=AsyncMock())
    store.pool.acquire = AsyncMock(return_value=lease)
    store.pool.release = AsyncMock()
    error_log = MagicMock()
    monkeypatch.setattr("harness.execution_service.log.error", error_log)
    service = ExecutionService(config, store, _worker())
    service.hub.recover = AsyncMock()
    service.hub.start_background = MagicMock()
    await service.start()
    await service.close()
    assert error_log.call_args.kwargs["runtime_profile"] == "broken"
    assert "deleted-review" in error_log.call_args.kwargs["reason"]
    admission_service, request = _case(config, tmp_path / "workspace")
    request.runtime_profile = "broken"
    config.callers["caller"].runtime_profiles.append("broken")
    admission_service.store.resources["grant"].runtime_profiles.append("broken")
    with pytest.raises(ExecutionError, match="deleted-review") as failure:
        await admission_service.admission.resolve("caller", config.callers["caller"], request)
    assert failure.value.code == "unsupported_capability"
    request.runtime_profile = "coding"
    assert (await admission_service.admission.resolve("caller", config.callers["caller"], request))["backend"] == "legacy"
    data["runtime_profiles"]["broken"]["alias"] = 123
    with pytest.raises(ValidationError):
        NativeExecutionConfig.model_validate(data)


async def test_invalid_alias_cli_path_is_isolated_at_startup_and_admission(legacy_config, tmp_path, monkeypatch):
    config_module.get_config().models["review"] = ModelPreset(provider="claude", model="claude-sonnet-4-5")
    data = legacy_config.model_dump(mode="json")
    data["runtime_profiles"]["broken"] = {"alias": "review", "cli_binary": str(tmp_path / "missing-cli")}
    config = NativeExecutionConfig.model_validate(data)
    store = MagicMock()
    store.initialize = AsyncMock()
    store.active = AsyncMock(return_value=[])
    lease = SimpleNamespace(fetchval=AsyncMock(return_value=True), execute=AsyncMock())
    store.pool.acquire = AsyncMock(return_value=lease)
    store.pool.release = AsyncMock()
    error_log = MagicMock()
    monkeypatch.setattr("harness.execution_service.log.error", error_log)
    bwrap_lookup = MagicMock(return_value=None)
    monkeypatch.setattr("harness.execution_service.shutil.which", bwrap_lookup)
    service = ExecutionService(config, store, _worker())
    service.hub.recover = AsyncMock()
    service.hub.start_background = MagicMock()
    await service.start()
    await service.close()
    bwrap_lookup.assert_not_called()
    assert error_log.call_args.kwargs["runtime_profile"] == "broken"
    assert "invalid cli_binary" in error_log.call_args.kwargs["reason"]
    admission_service, request = _case(config, tmp_path / "workspace")
    request.runtime_profile = "broken"
    config.callers["caller"].runtime_profiles.append("broken")
    admission_service.store.resources["grant"].runtime_profiles.append("broken")
    with pytest.raises(ExecutionError, match="invalid cli_binary") as failure:
        await admission_service.admission.resolve("caller", config.callers["caller"], request)
    assert failure.value.code == "unsupported_capability"
    original_policy = config.callers["caller"].model_copy(deep=True)
    config.callers["caller"].agent_models = ["*"]
    monkeypatch.setattr("harness.execution_service.version", lambda _: NATIVE_CLAUDE_SDK_VERSION)
    with pytest.raises(RuntimeError, match="requires bubblewrap"):
        await service.start()
    bwrap_lookup.assert_called_once_with("bwrap")
    bwrap_lookup.reset_mock()
    config.callers["caller"] = original_policy.model_copy(update={"runtime_profiles": ["broken"]})
    with pytest.raises(RuntimeError, match="requires bubblewrap"):
        await service.start()
    bwrap_lookup.assert_called_once_with("bwrap")


@pytest.mark.parametrize("legacy,command,expected", [(False, False, "unsupported"), (True, False, "supported"), (False, True, "supported"), (True, True, "supported")])
def test_native_capability_preserves_existing_command_and_claude(legacy_config, tmp_path, legacy, command, expected):
    data = legacy_config.model_dump(mode="json")
    data["runtime_profiles"] = {
        "claude": {"provider": "claude", "model": "claude-sonnet-4-5", "cli_binary": "/bin/sh", "credential_mode": "runtime_managed"},
        **(data["runtime_profiles"] if legacy else {}),
    }
    data["native_worker"] = "systemd-bwrap-v1" if command else None
    cfg = NativeExecutionConfig.model_validate(data)
    service = ExecutionService(cfg, MagicMock(), _worker(), **({"native_worker": _worker()} if command else {}))
    assert service.manifest.capabilities["native"].status == expected
    if legacy:
        assert "host execution" in service.manifest.capabilities["native"].reason
    for name in ("sandbox", "credential_isolation", "safe_resume", "runtime_managed_compression"):
        assert service.manifest.capabilities[name].status == "supported"


@pytest.mark.parametrize("change", ["model", "missing", "options", "runtime_model", "runtime_options", "settings", "other_alias", "other_runtime"])
async def test_legacy_alias_change_fences_admitted_execution(legacy_config, tmp_path, change):
    cfg = config_module.get_config()
    if change.startswith("runtime_"):
        cfg.runtime_models["selected"] = RuntimeModelDefinition(provider="cursor", model="grok-test")
        cfg.models["grok"] = ModelPreset(runtime_ref="selected")
    service, request = _case(legacy_config, tmp_path / "workspace")
    snapshot = await service.admission.resolve("caller", legacy_config.callers["caller"], request)
    if change == "model":
        cfg.models["grok"].model = "changed"
    elif change == "missing":
        del cfg.models["grok"]
    elif change == "options":
        cfg.models["grok"].cursor["timeout"] = 123
    elif change == "runtime_model":
        cfg.runtime_models["selected"].model = "changed"
    elif change == "runtime_options":
        cfg.runtime_models["selected"].anthropic_base_url = "https://provider.invalid"
    elif change == "settings":
        cfg.settings.cursor_api_key = "rotated-test-secret"
    elif change == "other_alias":
        cfg.models["other"] = ModelPreset(provider="cursor", model="other-model")
    elif change == "other_runtime":
        cfg.runtime_models["other"] = RuntimeModelDefinition(provider="cursor", model="other-model")
    if change in {"settings", "other_alias", "other_runtime"}:
        assert legacy_runtime_snapshot("grok")["runtime_config_digest"] == snapshot["runtime_config_digest"]
        result = NativeAgentResult(status="succeeded", reason="completed", content=b"result",
                                   stop_confirmation="confirmed", usage=_usage(None))
        service.agent_executor.legacy_runtime.execute = AsyncMock(return_value=result)
        service.store.prepare_operation = AsyncMock(return_value="operation")
        service.store.resolve_operation = AsyncMock()
        assert await service.agent_executor.execute({"id": "attempt", "snapshot": snapshot}, asyncio.Event()) == result
        service.agent_executor.legacy_runtime.execute.assert_awaited_once()
        service.store.resolve_operation.assert_awaited_once_with("operation", "confirmed")
        return
    if change != "missing":
        assert legacy_runtime_snapshot("grok")["runtime_config_digest"] != snapshot["runtime_config_digest"]
    with pytest.raises(ExecutionError, match="changed after admission"):
        await service.agent_executor.execute({"snapshot": snapshot}, asyncio.Event())
    assert not (tmp_path / "workspace" / "candidate.txt").exists()


@pytest.mark.parametrize("case", ["success", "cancel", "deadline", "overflow", "error", "unknown_usage", "invalid_json", "fenced", "task_cancel", "memory", "pids", "pre_cancel", "expired", "finished_event_error"])
async def test_legacy_worker_real_process_group(legacy_config, tmp_path, case, monkeypatch):
    warning = MagicMock()
    monkeypatch.setattr(legacy_agent.log, "warning", warning)
    cfg = config_module.get_config()
    cfg.models["grok"].cursor["test_mode"] = "cancel" if case == "task_cancel" else case
    job = LegacyAgentJob(workspace=tmp_path, config=cfg.model_dump(mode="json"), legacy_model="grok",
                         instructions="instructions", prompt="task data", output_contract="json" if case == "invalid_json" else "text",
                         max_turns=3, timeout_seconds=3 if case == "deadline" else 15,
                         grace_seconds=0.1, output_limit_bytes=2048, memory_bytes=512 * 1024 * 1024, pids_limit=64, cpus=2)
    if case == "memory":
        job = replace(job, memory_bytes=1)
    if case == "pids":
        job = replace(job, pids_limit=0)
    if case == "expired":
        job = replace(job, timeout_seconds=0)
    cancel = asyncio.Event()
    if case == "pre_cancel":
        cancel.set()
    pid = None
    events = []

    async def started(value):
        nonlocal pid
        pid = value
        if case == "fenced":
            raise RuntimeError("fenced")

    async def event(kind, payload):
        events.append((kind, payload))
        if case == "finished_event_error" and kind == "provider_finished":
            raise RuntimeError("event store unavailable")

    task = asyncio.create_task(LegacyAgentWorker(RUNNER).execute(job, cancel, on_process_started=started, on_event=event))
    if case in {"cancel", "task_cancel"}:
        async with asyncio.timeout(10):
            while not (tmp_path / "child.pid").exists():
                await asyncio.sleep(0.02)
        if case == "task_cancel":
            task.cancel()
        else:
            cancel.set()
    result = await task
    assert result.stop_confirmation == "confirmed"
    if case in {"pre_cancel", "expired"}:
        assert pid is None and not (tmp_path / "candidate.txt").exists()
        assert result.status == ("timeout" if case == "expired" else "cancelled")
        return
    assert pid is not None
    with pytest.raises(ChildProcessError):
        os.waitpid(pid, os.WNOHANG)
    assert not Path(f"/proc/{pid}").exists()
    expected = {"cancel": "cancelled", "task_cancel": "cancelled", "deadline": "timeout", "overflow": "failed", "error": "failed",
                "invalid_json": "failed", "fenced": "failed", "memory": "failed", "pids": "failed"}.get(case, "succeeded")
    assert result.status == expected, result
    if case in {"memory", "pids"}:
        assert result.reason == case + "_limit_exceeded"
    if case in {"success", "unknown_usage", "finished_event_error"}:
        assert job.validate_start is None and job.work_remaining is None
        assert result.content == b"legacy output"
        assert (tmp_path / "candidate.txt").read_text() == "instructions\n\ntask data"
        assert (tmp_path / "max_turns").read_text() == "3"
        assert (tmp_path / "disconnected").exists()
        assert any(kind == "provider_progress" for kind, _ in events)
        assert result.usage == (_usage(None) if case == "unknown_usage" else {
            "source": "reported", "cost": 0.25, "input_tokens": 7, "output_tokens": 5,
        })
    if case == "finished_event_error":
        warning.assert_called_once_with("legacy_agent.finished_event_failed", error_type="RuntimeError", stop_confirmation="confirmed")
    if (tmp_path / "child.pid").exists():
        child = Path("/proc") / (tmp_path / "child.pid").read_text() / "stat"
        assert not child.exists() or child.read_text().rpartition(")")[2].split()[0] == "Z"
    assert events[-1][0] == "provider_finished"


@pytest.mark.parametrize("reap_before_recovery", [False, True])
async def test_recovered_group_kills_grandchild_after_leader_is_reaped(reap_before_recovery):
    """TERM で leader が先に回収されても、TERM 無視の孫を KILL して group 消滅を確認する。"""
    libc = ctypes.CDLL(None, use_errno=True)
    previous = ctypes.c_int()
    assert libc.prctl(37, ctypes.byref(previous), 0, 0, 0) == 0  # PR_GET_CHILD_SUBREAPER
    assert libc.prctl(36, 1, 0, 0, 0) == 0  # PR_SET_CHILD_SUBREAPER
    leader = None
    grandchild = None
    reaper = None
    leader_reaped = asyncio.Event()
    try:
        leader = await asyncio.create_subprocess_exec(
            sys.executable, "-c", """
import os, signal
if os.fork() == 0:
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    print(os.getpid(), flush=True)
    os.close(1)
while True:
    signal.pause()
""", start_new_session=True, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL,
        )
        grandchild = int(await asyncio.wait_for(leader.stdout.readline(), 5))
        identity = capture_process_identity(leader.pid)

        async def reap():
            await leader.wait()
            assert not Path(f"/proc/{leader.pid}").exists()
            leader_reaped.set()
            # orphan を test 自身が回収し、PID 1 の reaping 動作へ依存させない。
            while os.waitpid(grandchild, os.WNOHANG)[0] == 0:
                await asyncio.sleep(0.01)

        reaper = asyncio.create_task(reap())
        if reap_before_recovery:
            leader.terminate()
            await asyncio.wait_for(leader_reaped.wait(), 5)
            os.killpg(identity.pid, 0)
        assert await stop_recovered_group(identity, 0.2) == "confirmed"
        await asyncio.wait_for(reaper, 5)
        assert leader_reaped.is_set()
        with pytest.raises(ProcessLookupError):
            os.killpg(identity.pid, 0)
        assert not Path(f"/proc/{grandchild}").exists()
    finally:
        try:
            if leader is not None:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(leader.pid, signal.SIGKILL)
                await leader.wait()
            if reaper is not None:
                await asyncio.wait_for(reaper, 5)
            elif grandchild is not None:
                with contextlib.suppress(ChildProcessError):
                    os.waitpid(grandchild, 0)
        finally:
            assert libc.prctl(36, previous.value, 0, 0, 0) == 0


async def test_legacy_limits_tolerate_group_disappearing_during_throttle(tmp_path, monkeypatch):
    group = 123
    entry = tmp_path / str(group)
    entry.mkdir()
    fields = ["0"] * 22
    fields[2], fields[11] = str(group), "1000000000"
    (entry / "stat").write_text("123 (test) " + " ".join(fields))
    monkeypatch.setattr(legacy_agent, "Path", lambda _: SimpleNamespace(iterdir=lambda: [entry]))
    killpg = MagicMock(side_effect=ProcessLookupError)
    monkeypatch.setattr(legacy_agent.os, "killpg", killpg)
    job = SimpleNamespace(memory_bytes=1024, pids_limit=1, cpus=1)
    with pytest.raises(TimeoutError):
        await asyncio.wait_for(legacy_agent._watch_limits(group, job), 0.02)
    assert [call.args for call in killpg.call_args_list] == [(group, signal.SIGSTOP), (group, signal.SIGCONT)]


def test_legacy_usage_preserves_missing_values():
    assert _usage(None) == {"source": "unknown", "cost": None, "input_tokens": None, "output_tokens": None}
    assert _usage({"input_tokens": 0})["output_tokens"] is None
    assert _normalize_usage(SimpleNamespace(input_tokens=4))["output_tokens"] is None


@pytest.mark.parametrize("provider", ["cursor", "codex", "gemini", "antigravity"])
def test_admin_rejects_native_execution_for_non_claude(legacy_config, monkeypatch, provider):
    from harness.app import app
    monkeypatch.setattr("harness.auth.API_KEY", None)
    response = TestClient(app).post("/admin/models", json={
        "model_id": "invalid-native", "preset": {"provider": provider, "execution": "native"},
    })
    assert response.status_code == 422
    assert "only for claude" in response.text
    assert "invalid-native" not in config_module.get_config().models


@pytest_asyncio.fixture
async def legacy_store():
    url = os.environ.get("HARNESS_EXECUTION_AGENT_TEST_DATABASE_URL")
    if not url:
        pytest.skip("Dedicated legacy Attempt coverage requires the agent test PostgreSQL database")
    pool = await asyncpg.create_pool(url, min_size=1, max_size=6)
    assert (await pool.fetchval("SELECT current_database()" )).startswith("ahs_execution_test_agent")
    try:
        await pool.execute("DROP SCHEMA IF EXISTS harness CASCADE; CREATE SCHEMA harness")
        store = ExecutionStore(pool)
        await store.initialize()
        yield store
    finally:
        await pool.execute("DROP SCHEMA IF EXISTS harness CASCADE")
        await pool.close()


@pytest.mark.parametrize("mode", ["success", "cancel", "deadline"])
async def test_legacy_attempt_persists_output_usage_stop_and_workspace(legacy_config, legacy_store, tmp_path, mode, monkeypatch):
    monkeypatch.setattr(db, "DATABASE_URL", os.environ["HARNESS_EXECUTION_AGENT_TEST_DATABASE_URL"])
    await db.init_db()
    config_module.get_config().models["grok"].cursor["test_mode"] = mode
    workspace = tmp_path / "candidate"
    template, request = _case(legacy_config, workspace)
    store = legacy_store
    service = ExecutionService(legacy_config, store, _worker())
    service.agent_executor.legacy_runtime = LegacyAgentWorker(RUNNER)
    await service.start()
    try:
        policy = legacy_config.callers["caller"]
        workspace_ref = await service.register_workspace("caller", policy, WorkspaceRegistration(
            schema_version="1", path=str(workspace), caller_workspace_ref="candidate",
        ))
        refs = {}
        for name in ("timeout", "budget", "definition", "input", "grant"):
            resource = template.store.resources[name]
            if name == "budget" and mode == "deadline":
                resource.deadline = datetime.now(timezone.utc) + timedelta(seconds=3)
            if name == "definition":
                resource.timeout_policy_ref = refs["timeout"]
            if name == "grant":
                resource.workspace_ref = workspace_ref
                resource.resource_refs = [*refs.values(), "builtin:sandbox-exec@1"]
            refs[name] = await store.put_resource("caller", resource)
        request = request.model_copy(update={"workspace_ref": workspace_ref, "execution_grant_ref": refs["grant"],
                                             "budgets_ref": refs["budget"], "agent_definition_ref": refs["definition"],
                                             "inputs": [request.inputs[0].model_copy(update={"content_ref": refs["input"]})]})
        attempt_id = await service.dispatch("caller", policy, request)
        assert await service.dispatch("caller", policy, request) == attempt_id
        if mode == "cancel":
            async with asyncio.timeout(10):
                while not (workspace / "child.pid").exists():
                    await asyncio.sleep(0.02)
            other = tmp_path / "other"
            other.mkdir()
            other_ref = await service.register_workspace("caller", policy, WorkspaceRegistration(
                schema_version="1", path=str(other), caller_workspace_ref="other",
            ))
            other_grant = template.store.resources["grant"].model_copy(update={"workspace_ref": other_ref, "grant_id": "other"})
            other_grant_ref = await store.put_resource("caller", other_grant)
            with pytest.raises(ExecutionError, match="concurrency reservation"):
                await service.dispatch("caller", policy, request.model_copy(update={
                    "idempotency_key": "second", "workspace_ref": other_ref, "execution_grant_ref": other_grant_ref,
                }))
            await service.cancel("caller", attempt_id)
        async with asyncio.timeout(20):
            while (attempt := await store.attempt("caller", attempt_id))["finished_at"] is None:
                await asyncio.sleep(0.02)
        assert attempt["status"] == {"success": "succeeded", "cancel": "cancelled", "deadline": "timeout"}[mode], attempt
        assert attempt["stop_confirmation"] == "confirmed"
        public = resolved_attempt_snapshot(attempt).model_dump(mode="json")
        assert public["backend"] == "legacy" and public["network"] == "unrestricted"
        assert public["legacy_model"] == "grok" and public["tools_mode"] == "provider_native"
        assert public["credential_isolation"] is False and public["sandbox"] is False
        assert "workspace_path" not in public and "config" not in public
        output = next(item for item in attempt["artifacts"] if item["name"] == "output")
        artifact = await store.artifact("caller", output["ref"])
        if mode == "success":
            assert bytes(artifact["content"]) == b"legacy output"
            assert attempt["usage"]["cost"] == 0.25
            assert "Implement task." in (workspace / "candidate.txt").read_text()
            assert "task data" in (workspace / "candidate.txt").read_text()
        operations = await store.operations(attempt_id)
        process = next(item for item in operations if item["kind"] == "provider_process")
        assert process["state"] == "confirmed" and not Path(f"/proc/{process['result']['pid']}").exists()
        events = await store.events("caller", attempt_id, 0, 100)
        assert any(item["type"] == "provider_started" for item in events)
        assert any(item["type"] == "provider_finished" for item in events)
        await asyncio.gather(*list(agent_interactions._tasks))
        await asyncio.gather(*list(activity._event_writer_tasks))
        rows = await store.pool.fetch(
            "SELECT * FROM harness.interactions WHERE request_id=$1",
            f"native-agent:{attempt_id}:0",
        )
        assert len(rows) == 1
        row = rows[0]
        metadata = json.loads(row["metadata"])
        assert row["conversation_key"] == f"attempt:{attempt_id}"
        assert (row["source"], row["provider"], row["model"]) == ("native-agent", "cursor", "grok-test")
        assert row["status"] == ("completed" if mode == "success" else "failed")
        assert metadata["principal"] == "caller"
        if mode == "success":
            assert (row["tokens_in"], row["tokens_out"], metadata["cost_usd"]) == (7, 5, 0.25)
            listed = await list_interactions(source="native-agent", model="grok-test", status="completed")
            assert [item["id"] for item in listed["items"]] == [row["id"]]
            assert listed["items"][0]["source"] == "native-agent"
            kinds = await store.pool.fetch(
                "SELECT kind FROM harness.interaction_events WHERE interaction_id=$1 ORDER BY seq", row["id"],
            )
            assert {event["kind"] for event in kinds} >= {"tool_use", "text"}
        else:
            assert ("timeout" if mode == "deadline" else mode) in row["error_message"]
    finally:
        await service.close()
        await db._pool.close()
        db._pool = None
