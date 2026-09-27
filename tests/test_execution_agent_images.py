"""ArtifactRef image input の admission と execute 時再照合を検証する。"""

from __future__ import annotations

import asyncio
from datetime import datetime, timedelta, timezone
import hashlib
import os
from pathlib import Path
from urllib.parse import unquote, urlparse

import asyncpg
import pytest
import pytest_asyncio

from harness.capabilities import CapabilitySupport, capability_manifest
from harness.execution_admission import ExecutionAdmission
from harness.execution_agent import AgentExecutor
from harness.execution_contract import AgentExecution, ExecutionInput
from harness.execution_resources import (
    AgentDefinition, CallerPolicy, ExecutionBudget, ExecutionError, ExecutionGrant,
    NativeExecutionConfig, NativeRuntimeProfile, TimeoutPolicy, WorkspaceRegistration,
)
from harness.execution_store import ExecutionStore
from harness.execution_artifacts import CapturedArtifact
from harness.native_claude import NativeAgentResult
from harness.runtime.base import RuntimeEvent


DATABASE_URL = os.environ.get("HARNESS_EXECUTION_AGENT_IMAGE_TEST_DATABASE_URL")
pytestmark = pytest.mark.skipif(
    not DATABASE_URL, reason="requires an explicitly isolated image-agent PostgreSQL database"
)


def _database_name(url: str) -> str:
    return unquote(urlparse(url).path.lstrip("/")).split("?", 1)[0]


@pytest_asyncio.fixture
async def store() -> ExecutionStore:
    assert DATABASE_URL is not None
    assert _database_name(DATABASE_URL).startswith("ahs_execution_test_agent_images")
    pool = await asyncpg.create_pool(DATABASE_URL, min_size=1, max_size=4, command_timeout=15)
    try:
        await pool.execute("DROP SCHEMA IF EXISTS harness CASCADE; CREATE SCHEMA harness")
        result = ExecutionStore(pool)
        await result.initialize()
        yield result
    finally:
        await pool.execute("DROP SCHEMA IF EXISTS harness CASCADE")
        await pool.close()


def _config(root: Path) -> NativeExecutionConfig:
    profile = NativeRuntimeProfile(
        provider="claude", model="claude-sonnet-4-5", cli_binary=Path("/usr/bin/sh"),
        credential_mode="environment", credential_env="AHS_IMAGE_PROVIDER_TOKEN",
        credential_name="ANTHROPIC_API_KEY",
    )
    policy = CallerPolicy(
        token_env="AHS_IMAGE_CALLER_TOKEN", workspace_roots=[root], runtime_profiles=["profile"],
        isolation_modes=["sandbox"], env_keys=[], provenance=["project", "agent_generated", "mixed"],
        max_seconds=30, max_memory_bytes=128 * 1024 * 1024, max_pids=16, max_cpus=1,
        max_concurrent=2,
    )
    return NativeExecutionConfig(
        schema_version="1", image_id="sha256:" + "a" * 64,
        callers={"caller-a": policy}, runtime_profiles={"profile": profile},
    )


def _manifest():
    manifest = capability_manifest()
    for name in ("native_execution", "sandbox"):
        manifest.capabilities[name] = CapabilitySupport(status="supported", reason="test")
    return manifest


async def _case(store: ExecutionStore, root: Path):
    now = datetime.now(timezone.utc)
    source = root / "source"
    target = root / "target"
    source.mkdir()
    target.mkdir()
    source_registration = await store.register_workspace("caller-a", "source", source)
    source_ref = f"workspace:{source_registration['id']}:0"
    source_grant = ExecutionGrant(
        schema_version="1", kind="grant", grant_id="source-grant", version=1,
        caller_run_ref="source-run", workspace_ref=source_ref, isolation="sandbox", network="none",
        policy_ref="policy", not_before=now - timedelta(minutes=1), expires_at=now + timedelta(minutes=5),
        max_seconds=20, delegation="none",
    )
    source_grant_ref = await store.put_resource("caller-a", source_grant)
    source_attempt, _ = await store.admit(
        "caller-a",
        {"idempotency_key": "source", "caller_run_ref": "source-run", "workspace_ref": source_ref,
         "execution_grant_ref": source_grant_ref},
        {"workspace_id": source_registration["id"], "generation": 0, "workspace_path": str(source)},
        2,
    )
    image_content = b"\x89PNG\r\n\x1a\nimage"
    await store.finish(
        source_attempt["id"], "completed", "ok", "confirmed", 0,
        {"image": CapturedArtifact(image_content, "image/png")},
    )
    image_ref = (await store.attempt("caller-a", source_attempt["id"]))["artifacts"][0]["ref"]

    registration = await store.register_workspace("caller-a", "target", target)
    timeout_ref = await store.put_resource(
        "caller-a", TimeoutPolicy(schema_version="1", kind="timeout_policy", soft_seconds=1, hard_seconds=10, grace_seconds=1)
    )
    budget_ref = await store.put_resource(
        "caller-a", ExecutionBudget(
            schema_version="1", kind="budget", reservation_ref="image", mode="observed",
            deadline=now + timedelta(minutes=5), memory_bytes=64 * 1024 * 1024,
            pids_limit=16, cpus=1, output_limit_bytes=4096,
        )
    )
    definition_ref = await store.put_resource(
        "caller-a", AgentDefinition(
            schema_version="1", kind="agent_definition", instructions="Describe the image.",
            output_contract="text", max_turns=1, timeout_policy_ref=timeout_ref,
        )
    )
    grant = ExecutionGrant(
        schema_version="1", kind="grant", grant_id="image-grant", version=1,
        caller_run_ref="image-run", workspace_ref=f"workspace:{registration['id']}:0",
        isolation="sandbox", network="none", runtime_profiles=["profile"],
        resource_refs=[definition_ref, timeout_ref, budget_ref, image_ref], policy_ref="policy",
        not_before=now - timedelta(minutes=1), expires_at=now + timedelta(minutes=5),
        max_seconds=20, delegation="none",
    )
    grant_ref = await store.put_resource("caller-a", grant)
    request = AgentExecution(
        schema_version="1", kind="agent", idempotency_key="image-run", caller_run_ref="image-run",
        workspace_ref=f"workspace:{registration['id']}:0", execution_grant_ref=grant_ref,
        budgets_ref=budget_ref, agent_definition_ref=definition_ref, runtime_profile="profile",
        inputs=[ExecutionInput(kind="image", provenance="project", content_ref=image_ref)],
    )
    return registration, image_ref, request, grant_ref, target


class _CapturingRuntime:
    def __init__(self):
        self.job = None
        self.calls = 0

    async def execute(self, job, cancel, execute_tool, *, on_process_started):
        self.calls += 1
        self.job = job
        process = await asyncio.create_subprocess_exec("sleep", "30")
        try:
            await on_process_started(process.pid)
            if job.activity_event is not None:
                job.activity_event(RuntimeEvent(kind="text", summary="ok"))
            return NativeAgentResult(
                status="succeeded", reason="completed", content=b"ok", stop_confirmation="confirmed",
                usage={"source": "unknown", "cost": None, "input_tokens": None, "output_tokens": None},
            )
        finally:
            process.terminate()
            await process.wait()


@pytest.mark.asyncio
async def test_image_artifact_flows_to_native_agent_job_without_snapshot_bytes(store, tmp_path, monkeypatch):
    monkeypatch.setenv("AHS_IMAGE_PROVIDER_TOKEN", "provider-secret")
    config = _config(tmp_path)
    registration, image_ref, request, grant_ref, target = await _case(store, tmp_path)
    admission = ExecutionAdmission(store, _manifest(), config.image_id, config.runtime_profiles)
    snapshot = await admission.resolve("caller-a", config.callers["caller-a"], request)
    image = snapshot["inputs"][0]
    assert image == {
        "kind": "image", "provenance": "project", "artifact_ref": image_ref,
        "digest": image["digest"], "media_type": "image/png", "size": len(b"\x89PNG\r\n\x1a\nimage"),
    }
    assert "content" not in image and "base64" not in str(snapshot)
    attempt, _ = await store.admit("caller-a", request.model_dump(mode="json"), snapshot, 2)
    await store.mark_running(attempt["id"])
    runtime = _CapturingRuntime()
    executor = AgentExecutor(config, store, object())
    executor.runtime = runtime
    result = await executor.execute(attempt, asyncio.Event())
    assert result.status == "succeeded"
    assert runtime.calls == 1
    assert runtime.job.image_inputs[0].content.startswith(b"\x89PNG")
    assert runtime.job.image_inputs[0].artifact_ref == image_ref


@pytest.mark.asyncio
async def test_native_executor_forwards_fake_worker_activity(store, tmp_path, monkeypatch):
    monkeypatch.setenv("AHS_IMAGE_PROVIDER_TOKEN", "provider-secret")
    config = _config(tmp_path)
    _, _, request, _, _ = await _case(store, tmp_path)
    admission = ExecutionAdmission(store, _manifest(), config.image_id, config.runtime_profiles)
    snapshot = await admission.resolve("caller-a", config.callers["caller-a"], request)
    attempt, _ = await store.admit("caller-a", request.model_dump(mode="json"), snapshot, 2)
    await store.mark_running(attempt["id"])
    runtime = _CapturingRuntime()
    executor = AgentExecutor(config, store, object())
    executor.runtime = runtime
    events = []
    interaction = type("Interaction", (), {"emit": lambda self, event: events.append(event)})()
    result = await executor.execute(attempt, asyncio.Event(), interaction=interaction)
    assert result.status == "succeeded"
    assert [(event.kind, event.summary) for event in events] == [("text", "ok")]


@pytest.mark.asyncio
async def test_image_digest_drift_is_rejected_before_provider_query(store, tmp_path, monkeypatch):
    monkeypatch.setenv("AHS_IMAGE_PROVIDER_TOKEN", "provider-secret")
    config = _config(tmp_path)
    registration, image_ref, request, grant_ref, target = await _case(store, tmp_path)
    admission = ExecutionAdmission(store, _manifest(), config.image_id, config.runtime_profiles)
    snapshot = await admission.resolve("caller-a", config.callers["caller-a"], request)
    attempt, _ = await store.admit("caller-a", request.model_dump(mode="json"), snapshot, 2)
    await store.mark_running(attempt["id"])
    digest = hashlib.sha256(b"\x89PNG\r\n\x1a\nchanged").hexdigest()
    await store.pool.execute(
        "UPDATE harness.execution_artifacts SET content=$2,digest=$3 WHERE ref=$1",
        image_ref, b"\x89PNG\r\n\x1a\nchanged", digest,
    )
    runtime = _CapturingRuntime()
    executor = AgentExecutor(config, store, object())
    executor.runtime = runtime
    with pytest.raises(ExecutionError, match="digest"):
        await executor.execute(attempt, asyncio.Event())
    assert runtime.calls == 0
