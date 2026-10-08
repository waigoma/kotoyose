"""専用 PostgreSQL と偽 provider で Codex の admission と実 tool を確認する。"""

import asyncio
from datetime import datetime, timedelta, timezone
import os
from pathlib import Path
import shutil
from uuid import uuid4

import asyncpg
import pytest
import pytest_asyncio

from harness.config import HarnessConfig, ModelPreset
from harness.codex_rootfs import rootfs_digest
from harness.execution_contract import ResumeRequest
from harness.execution_resources import AgentDefinition, CallerPolicy, ExecutionError, ExecutionGrant, NativeExecutionConfig, NativeRuntimeProfile, content_digest
from harness.execution_service import ExecutionService
from harness.execution_store import ExecutionStore
from harness.local_worker import DockerLocalWorker
from harness.native_codex import NativeCodexWorker
from tests.test_execution_agent import _resources
from tests.test_native_codex import provider
from tests.codex_runtime_fixture import codex_rootfs  # noqa: F401
from tests.codex_fake_api import fake_api


DATABASE_URL = os.environ.get("HARNESS_NATIVE_CODEX_TEST_DATABASE_URL")
IMAGE_ID = os.environ.get("HARNESS_DOCKER_TEST_IMAGE")
pytestmark = pytest.mark.skipif(not DATABASE_URL or not IMAGE_ID, reason="Dedicated Codex test DB and image required")


@pytest_asyncio.fixture
async def codex_service(tmp_path, monkeypatch, provider):
    monkeypatch.setenv("FIXTURE_CALLER_TOKEN", "fake-caller")
    monkeypatch.setenv("FIXTURE_CODEX_TOKEN", "fake-provider-secret")
    monkeypatch.setattr("harness.config._config", HarnessConfig(models={
        "automatic": ModelPreset(provider="codex", model="gpt-6-luna", codex={"sandbox": "danger-full-access"}),
    }))
    config = NativeExecutionConfig(schema_version="1", image_id=IMAGE_ID, agent_cli_binary=None,
        callers={"caller-a": {"token_env": "FIXTURE_CALLER_TOKEN", "workspace_roots": [tmp_path],
            "agent_models": ["automatic"], "runtime_profiles": ["profile-agent"], "isolation_modes": ["sandbox"],
            "env_keys": [], "provenance": ["trusted", "project", "agent_generated", "external_untrusted", "mixed"],
            "max_seconds": 30, "max_memory_bytes": 128*1024*1024, "max_pids": 32, "max_cpus": 1, "max_concurrent": 2}},
        runtime_profiles={"profile-agent": NativeRuntimeProfile(provider="codex", model="gpt-6-luna",
            cli_binary=provider.launcher_path, credential_mode="environment", credential_env="FIXTURE_CODEX_TOKEN",
            credential_name="OPENAI_API_KEY", codex_rootfs=provider.fixture_rootfs[0],
            codex_rootfs_digest=provider.fixture_rootfs[1])}, agent_sandbox_profiles={"automatic": "profile-agent"})
    pool = await asyncpg.create_pool(DATABASE_URL, min_size=1, max_size=8, command_timeout=10)
    assert (await pool.fetchval("SELECT current_database()")).startswith("ahs_execution_test_codex_")
    await pool.execute("DROP SCHEMA IF EXISTS harness CASCADE; CREATE SCHEMA harness")
    service = ExecutionService(config, ExecutionStore(pool), DockerLocalWorker(IMAGE_ID))
    await service.start()
    policy = config.callers["caller-a"]
    request, workspace_ref, refs = await _resources(service, policy, tmp_path / "workspace", input_kind="task_request")
    definition = await service.store.put_resource("caller-a", AgentDefinition(
        schema_version="1", kind="agent_definition", instructions="tool", output_contract="text",
        max_turns=2, timeout_policy_ref=refs["timeout"],
    ))
    grant = await service.store.resource("caller-a", refs["grant"])
    grant = grant.model_copy(update={"version": 2, "agent_models": ["automatic"],
                                    "resource_refs": [*grant.resource_refs, definition]})
    grant_ref = await service.store.put_resource("caller-a", grant)
    request = request.model_copy(update={"model": "automatic", "runtime_profile": None,
                                        "agent_definition_ref": definition, "execution_grant_ref": grant_ref})
    try:
        yield service, policy, request, tmp_path / "workspace"
    finally:
        await service.close()
        rows = await pool.fetch("SELECT id,generation FROM harness.execution_attempts")
        operations = await pool.fetch("SELECT id FROM harness.execution_operations WHERE kind='sandbox_command'")
        for row in operations:
            for generation in {r["generation"] for r in rows}:
                process = await asyncio.create_subprocess_exec("docker", "rm", "-f", f"ahs-{row['id']}-{generation}",
                    stdout=asyncio.subprocess.DEVNULL, stderr=asyncio.subprocess.DEVNULL)
                await process.wait()
        await pool.execute("DROP SCHEMA harness CASCADE")
        await pool.close()


async def terminal(service, attempt_id):
    async with asyncio.timeout(15):
        while True:
            attempt = await service.store.attempt("caller-a", attempt_id)
            if attempt["status"] not in {"accepted", "dispatched", "running", "cancelling"}:
                return attempt
            await asyncio.sleep(0.02)


async def test_concurrent_submission_admits_once_and_executes_real_sandbox_tool(codex_service):
    service, policy, request, workspace = codex_service
    ids = await asyncio.gather(*(service.dispatch("caller-a", policy, request) for _ in range(6)))
    assert len(set(ids)) == 1
    attempt = await terminal(service, ids[0])
    assert (attempt["status"], attempt["stop_confirmation"]) == ("succeeded", "confirmed"), attempt
    assert (workspace / "marker").read_text() == "ok"
    operations = await service.store.operations(ids[0])
    assert sum(item["kind"] == "provider_process" for item in operations) == 1
    assert sum(item["kind"] == "sandbox_command" for item in operations) == 1
    assert all(item["state"] == "confirmed" for item in operations)
    assert attempt["snapshot"]["provider"] == "codex" and attempt["snapshot"]["isolation"] == "sandbox"
    assert "fake-provider-secret" not in str(attempt)


@pytest.mark.skipif(not os.environ.get("HARNESS_CODEX_CONFORMANCE_BINARY"), reason="Explicit pinned CLI fixture required")
async def test_actual_cli_fake_api_executes_journaled_real_docker_tool(codex_service, monkeypatch):
    service, policy, request, workspace = codex_service
    monkeypatch.setattr(service.config.runtime_profiles["profile-agent"], "cli_binary",
                        Path(os.environ["HARNESS_CODEX_CONFORMANCE_BINARY"]))
    async with fake_api(monkeypatch, tool=True) as calls:
        attempt_id = await service.dispatch("caller-a", policy, request)
        attempt = await terminal(service, attempt_id)
    assert (attempt["status"], attempt["stop_confirmation"]) == ("succeeded", "confirmed"), attempt
    assert (workspace / "marker").read_text() == "ok"
    assert len(calls) == 2
    assert all([tool["name"] for tool in body["tools"]] == ["sandbox_exec"] for _, body in calls)
    operations = await service.store.operations(attempt_id)
    assert sum(item["kind"] == "sandbox_command" for item in operations) == 1
    assert all(item["state"] == "confirmed" for item in operations)
    assert "fake-provider-secret" not in str(attempt) and "fake-provider-secret" not in str(operations)


async def test_profile_drift_and_host_requirement_fail_without_fallback(codex_service, monkeypatch):
    service, policy, request, workspace = codex_service
    bad = request.model_copy(update={"requirements": request.requirements.model_copy(update={"isolation": "native"})})
    with pytest.raises(ExecutionError):
        await service.dispatch("caller-a", policy, bad)
    monkeypatch.setattr(service.config, "agent_sandbox_profiles", {})
    with pytest.raises(ExecutionError):
        await service.dispatch("caller-a", policy, request)
    assert not (workspace / "marker").exists()


async def test_direct_profile_credential_drift_is_rejected_before_provider(codex_service, monkeypatch):
    service, policy, request, workspace = codex_service
    # 旧 API の直接 profile 選択も同じ固定値を保存する。alias-only Caller は拡張しない。
    policy = CallerPolicy.model_validate(policy.model_dump(exclude={"agent_models"}))
    grant = await service.store.resource("caller-a", request.execution_grant_ref)
    direct_grant = ExecutionGrant.model_validate(grant.model_dump(exclude={"agent_models"}))
    ref = await service.store.put_resource("caller-a", direct_grant.model_copy(update={"version": grant.version + 1}))
    direct = request.model_copy(update={"model": None, "runtime_profile": "profile-agent", "execution_grant_ref": ref})
    snapshot = await service.admission.resolve("caller-a", policy, direct)
    assert snapshot["credential_env"] == "FIXTURE_CODEX_TOKEN"
    monkeypatch.setattr(service.config.runtime_profiles["profile-agent"], "credential_env", "CHANGED_FAKE_TOKEN")
    with pytest.raises(ExecutionError, match="profile changed"):
        await service.agent_executor.execute({"snapshot": snapshot}, asyncio.Event())
    assert not (workspace / "marker").exists()


async def test_removed_codex_alias_mapping_fences_an_already_resolved_snapshot(codex_service, monkeypatch):
    service, policy, request, workspace = codex_service
    snapshot = await service.admission.resolve("caller-a", policy, request)
    monkeypatch.setattr(service.config, "agent_sandbox_profiles", {})
    with pytest.raises(ExecutionError, match="alias changed"):
        await service.agent_executor.execute({"snapshot": snapshot}, asyncio.Event())
    assert not (workspace / "marker").exists()


async def test_codex_binary_content_change_fences_a_resolved_snapshot(codex_service):
    service, policy, request, workspace = codex_service
    snapshot = await service.admission.resolve("caller-a", policy, request)
    binary = service.config.runtime_profiles["profile-agent"].cli_binary
    binary.write_text(binary.read_text() + "\n# changed fixture CLI after admission\n")
    with pytest.raises(ExecutionError, match="binary changed"):
        await service.agent_executor.execute({"snapshot": snapshot}, asyncio.Event())
    assert not (workspace / "marker").exists()


async def test_codex_rootfs_pin_change_fences_a_resolved_snapshot(codex_service, monkeypatch):
    service, policy, request, workspace = codex_service
    snapshot = await service.admission.resolve("caller-a", policy, request)
    monkeypatch.setattr(service.config.runtime_profiles["profile-agent"], "codex_rootfs_digest", "0" * 64)
    with pytest.raises(ExecutionError, match="rootfs changed"):
        await service.agent_executor.execute({"snapshot": snapshot}, asyncio.Event())
    assert not (workspace / "marker").exists()


async def test_durable_resume_requires_new_generation_grant_and_rejects_replay(codex_service):
    service, policy, request, workspace = codex_service
    old_id = await service.dispatch("caller-a", policy, request)
    old = await terminal(service, old_id)
    description = await service.describe("caller-a", old_id)
    grant = await service.store.resource("caller-a", request.execution_grant_ref)
    fresh = grant.model_copy(update={"version": grant.version + 1, "workspace_ref": description["workspace_ref"]})
    fresh_ref = await service.store.put_resource("caller-a", fresh)
    continuation = request.model_copy(update={"idempotency_key": str(uuid4()),
        "workspace_ref": description["workspace_ref"], "execution_grant_ref": fresh_ref})
    resume = ResumeRequest(schema_version="1", predecessor_snapshot_digest=content_digest(old["snapshot"]),
                           execution=continuation)
    ids = await asyncio.gather(*(service.resume("caller-a", policy, old_id, resume) for _ in range(4)))
    assert len(set(ids)) == 1
    current = await terminal(service, ids[0])
    assert current["status"] == "succeeded", current
    assert current["generation"] == old["generation"] + 1
    assert current["snapshot"]["resume_mode"] == "durable_state"
    assert current["provider_session_ref"] is None
    stale = resume.model_copy(update={"execution": continuation.model_copy(update={"idempotency_key": str(uuid4())})})
    with pytest.raises(ExecutionError):
        await service.resume("caller-a", policy, old_id, stale)


@pytest.mark.parametrize("change", ["path", "digest", "path_and_digest"])
async def test_durable_resume_rejects_other_valid_reviewed_rootfs(codex_service, tmp_path, monkeypatch, change):
    service, policy, request, workspace = codex_service
    old_id = await service.dispatch("caller-a", policy, request)
    old = await terminal(service, old_id)
    assert old["status"] == "succeeded", old
    description = await service.describe("caller-a", old_id)
    grant = await service.store.resource("caller-a", request.execution_grant_ref)
    fresh_ref = await service.store.put_resource("caller-a", grant.model_copy(update={
        "version": grant.version + 1, "workspace_ref": description["workspace_ref"],
    }))
    continuation = request.model_copy(update={"idempotency_key": str(uuid4()),
        "workspace_ref": description["workspace_ref"], "execution_grant_ref": fresh_ref})
    resume = ResumeRequest(schema_version="1", predecessor_snapshot_digest=content_digest(old["snapshot"]),
                           execution=continuation)
    profile = service.config.runtime_profiles["profile-agent"]
    root = profile.codex_rootfs
    if change in {"path", "path_and_digest"}:
        root = tmp_path / "other-reviewed-runtime"
        shutil.copytree(profile.codex_rootfs, root)
    changed_file = root / "usr/lib/reviewed-fixture.txt"
    if change in {"digest", "path_and_digest"}:
        changed_file.write_text("another reviewed fixture artifact")
        changed_file.chmod(0o644)
    monkeypatch.setattr(profile, "codex_rootfs", root)
    operations_before = await service.store.operations(old_id)
    try:
        monkeypatch.setattr(profile, "codex_rootfs_digest", rootfs_digest(root))
        with pytest.raises(ExecutionError) as caught:
            await service.resume("caller-a", policy, old_id, resume)
        assert (caught.value.code, caught.value.reason_code) == ("resume_unsafe", "runtime_mismatch")
        assert await service.store.pool.fetchval("SELECT count(*) FROM harness.execution_attempts") == 1
        assert await service.store.operations(old_id) == operations_before
        assert (await service.store.attempt("caller-a", old_id))["resumed_by"] is None
        assert (workspace / "marker").read_text() == "ok"
    finally:
        # The session-scoped artifact is shared with the next test.
        if change == "digest":
            changed_file.unlink()


async def test_cancelled_codex_process_resumes_only_after_confirmed_stop(codex_service):
    service, policy, request, workspace = codex_service
    source = await service.store.resource("caller-a", request.agent_definition_ref)
    hanging = await service.store.put_resource("caller-a", source.model_copy(update={"instructions": "hang"}))
    grant = await service.store.resource("caller-a", request.execution_grant_ref)
    source_grant = grant.model_copy(update={"version": grant.version + 1, "resource_refs": [*grant.resource_refs, hanging]})
    source_ref = await service.store.put_resource("caller-a", source_grant)
    source_request = request.model_copy(update={"agent_definition_ref": hanging, "execution_grant_ref": source_ref})
    old_id = await service.dispatch("caller-a", policy, source_request)
    async with asyncio.timeout(5):
        while not any(item["kind"] == "provider_process" and item["result"]
                      for item in await service.store.operations(old_id)):
            await asyncio.sleep(0.02)
    await service.cancel("caller-a", old_id)
    old = await terminal(service, old_id)
    assert (old["status"], old["stop_confirmation"]) == ("cancelled", "confirmed"), {
        "status": old["status"], "reason": old["reason"], "stop": old["stop_confirmation"],
        "operations": await service.store.operations(old_id),
    }
    assert not (workspace / "marker").exists()
    description = await service.describe("caller-a", old_id)
    fresh_ref = await service.store.put_resource("caller-a", source_grant.model_copy(update={
        "version": source_grant.version + 1, "workspace_ref": description["workspace_ref"],
    }))
    continuation = request.model_copy(update={"idempotency_key": str(uuid4()),
        "workspace_ref": description["workspace_ref"], "execution_grant_ref": fresh_ref})
    resume = ResumeRequest(schema_version="1", predecessor_snapshot_digest=content_digest(old["snapshot"]), execution=continuation)
    current_id = await service.resume("caller-a", policy, old_id, resume)
    current = await terminal(service, current_id)
    assert current["status"] == "succeeded", current
    assert current["snapshot"]["resume_mode"] == "durable_state"
    assert current["generation"] == old["generation"] + 1
