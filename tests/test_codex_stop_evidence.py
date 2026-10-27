"""モデルなしで、消失前の停止観測と restart 後の厳密な照合を検証する。"""

import asyncio
from copy import deepcopy
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock

import pytest

from harness import codex_process_stop, codex_stop_recovery, native_codex
from harness.agent_deadlines import coding_deadlines
from harness.codex_provider_scope import CodexProviderScope
from harness.codex_stop_evidence import (
    STAGES, StopComponents, make_stop_evidence, stop_evidence_context, validate_stop_evidence,
)
from harness.execution_resources import ExecutionError
from harness.execution_service import ExecutionService
from harness.native_codex import NativeCodexWorker
from harness.process_identity import ProcessIdentity
from tests.test_codex_host_coding import FakeProcess, job, lifecycle as lifecycle


@pytest.fixture
def saved():
    attempt = {"id": "attempt-1", "generation": 7, "snapshot": {
        "kind": "agent", "backend": "native", "provider": "codex",
        "codex_execution_mode": "host_native_coding_v1", "workspace_device": 9, "workspace_inode": 10}}
    ownership = {"pid": 11, "start_ticks": 12, "boot_id": "fixture", "uid": 1000,
                 "codex_provider_scope": {"unit": "ahs-native-attempt-1-provider-7.scope",
                    "control_group": "/owned/scope", "device": 31, "inode": 32,
                    "namespace_init": {"pid": 21, "start_ticks": 22, "boot_id": "fixture", "uid": 1000}}}
    components = StopComponents(**dict.fromkeys(STAGES, "confirmed"))
    proof = make_stop_evidence(stop_evidence_context(attempt), ownership, components, 0)
    return attempt, ownership, proof


def test_identity_bound_complete_receipt_and_safe_diagnostic(saved):
    attempt, ownership, proof = saved
    assert validate_stop_evidence(proof.model_dump(), stop_evidence_context(attempt), ownership) == proof
    assert proof.confirmed()
    assert proof.diagnostic() == {"schema_version": "1", "stage": "complete", "reason": "confirmed", "pending_tasks": 0}


@pytest.mark.parametrize("field,value", [
    ("schema_version", "2"), ("digest", "0" * 64), ("attempt_id", "another"),
    ("generation", 8), ("generation", True), ("workspace_device", 33), ("workspace_inode", 44),
    ("pending_tasks", 1), ("ownership_digest", "0" * 64),
])
def test_corrupt_or_transplanted_receipt_rejected(saved, field, value):
    attempt, ownership, proof = saved
    raw = {**proof.model_dump(), field: value}
    with pytest.raises(ValueError):
        validate_stop_evidence(raw, stop_evidence_context(attempt), ownership)


@pytest.mark.parametrize("change", ["missing", "unknown", "extra", "incomplete", "version"])
def test_partial_receipt_is_not_positive(saved, change):
    attempt, ownership, proof = saved
    raw = proof.model_dump()
    if change == "missing": raw["components"].pop("scope")
    if change == "unknown": raw["components"]["scope"] = "secret-canary"
    if change == "extra": raw["provider_text"] = "secret-canary"
    if change == "incomplete": raw.pop("digest")
    if change == "version": raw.pop("schema_version")
    with pytest.raises(ValueError):
        validate_stop_evidence(raw, stop_evidence_context(attempt), ownership)


@pytest.mark.parametrize("stage", STAGES)
async def test_any_unknown_component_prevents_gone_scope_recovery(saved, monkeypatch, stage):
    attempt, ownership, _ = saved
    states = dict.fromkeys(STAGES, "confirmed")
    states[stage] = "unconfirmed"
    proof = make_stop_evidence(stop_evidence_context(attempt), ownership, StopComponents(**states), 0)
    assert not proof.confirmed()
    assert proof.diagnostic()["stage"] == stage
    monkeypatch.setattr(codex_stop_recovery, "stop_recovered_provider_scope", AsyncMock(return_value="unconfirmed"))
    monkeypatch.setattr(codex_stop_recovery, "stop_codex_process", AsyncMock(return_value="confirmed"))
    assert await codex_stop_recovery.recover_codex_stop(attempt, {**ownership, "codex_stop_evidence": proof.model_dump()}) == "unconfirmed"


async def test_new_service_reconcile_uses_saved_positive_without_live_process_or_scope(saved, monkeypatch):
    attempt, ownership, proof = saved
    forbidden = AsyncMock(side_effect=AssertionError("historical proof must not reopen a vanished scope"))
    monkeypatch.setattr(codex_stop_recovery, "stop_recovered_provider_scope", forbidden)
    monkeypatch.setattr(codex_stop_recovery, "stop_codex_process", forbidden)
    attempt.update(finished_at="finished", status="timeout", reason="soft_timeout",
                   stop_confirmation="unconfirmed", side_effect_resolution="unresolved")
    operation = {"id": "op", "kind": "provider_process", "state": "unknown",
                 "result": {**ownership, "codex_stop_evidence": proof.model_dump()}}
    service = ExecutionService.__new__(ExecutionService)
    service._tasks = {}
    service._worker_for = lambda snapshot: None
    service.store = SimpleNamespace(attempt=AsyncMock(return_value=attempt),
        operations=AsyncMock(return_value=[operation]), resolve_operation=AsyncMock(), confirm_stop=AsyncMock())
    service.describe = AsyncMock(return_value={"status": "timeout", "reason": "soft_timeout"})
    assert await service.reconcile("caller", attempt["id"]) == {"status": "timeout", "reason": "soft_timeout"}
    service.store.resolve_operation.assert_awaited_once_with("op", "confirmed")
    service.store.confirm_stop.assert_awaited_once_with(attempt["id"])
    forbidden.assert_not_awaited()


@pytest.mark.parametrize("receipt", ["missing", "corrupt"])
async def test_old_or_corrupt_receipt_does_not_infer_stop_from_absence(saved, monkeypatch, receipt):
    attempt, ownership, proof = saved
    monkeypatch.setattr(codex_stop_recovery, "stop_recovered_provider_scope", AsyncMock(return_value="unconfirmed"))
    monkeypatch.setattr(codex_stop_recovery, "stop_codex_process", AsyncMock(return_value="confirmed"))
    result = deepcopy(ownership)
    if receipt == "corrupt": result["codex_stop_evidence"] = {**proof.model_dump(), "digest": "0" * 64}
    assert await codex_stop_recovery.recover_codex_stop(attempt, result) == "unconfirmed"


async def test_pinned_init_survives_concurrent_tree_disappearance(saved, monkeypatch):
    _, ownership, _ = saved
    scope = ownership.pop("codex_provider_scope")
    root, init = ProcessIdentity(**ownership), ProcessIdentity(**scope["namespace_init"])
    monkeypatch.setattr(codex_process_stop, "_children", Mock(side_effect=RuntimeError("tree gone")))
    stop = AsyncMock(return_value="confirmed")
    monkeypatch.setattr(codex_process_stop, "stop_identified_process", stop)
    assert await codex_process_stop.stop_codex_process(root, 0, namespace_init=init) == "confirmed"
    assert stop.await_args_list[0].args == (init, 0)
    assert stop.await_args_list[1].args == (root, 0)
    # この component だけでは scope の停止を確定しない。
    assert await codex_process_stop.stop_codex_process(root, 0) == "unconfirmed"


async def test_scope_requires_retained_kernel_positive_and_defers_close(tmp_path, monkeypatch):
    scope = CodexProviderScope(job(tmp_path))
    scope.cgroup, scope.events_fd = "/owned/scope", 77
    scope.events_watch = asyncio.create_task(asyncio.sleep(60))
    scope.worker._finish_cgroup_watch = AsyncMock(return_value="unconfirmed")
    scope.worker._stop_unit_with_events = AsyncMock(return_value="unconfirmed")
    close = Mock()
    monkeypatch.setattr("harness.codex_provider_scope.os.close", close)
    assert await scope.stop_retaining_evidence(0) == "unconfirmed"
    close.assert_not_called()
    scope.worker._finish_cgroup_watch.return_value = "confirmed"
    assert await scope.stop_retaining_evidence(0) == "confirmed"
    close.assert_not_called()
    await scope.aclose()
    await scope.aclose()
    close.assert_called_once_with(77)
    assert scope.events_watch is None and scope.events_fd is None


async def test_scope_keeps_the_positive_stop_observation_before_cgroup_disappears(tmp_path):
    scope = CodexProviderScope(job(tmp_path))
    scope.cgroup, scope.events_fd = "/owned/scope", 77
    scope.worker._finish_cgroup_watch = AsyncMock(return_value="unconfirmed")
    scope.worker._stop_unit_with_events = AsyncMock(return_value="confirmed")
    assert await scope.stop_retaining_evidence(0) == "confirmed"
    scope.worker._finish_cgroup_watch.assert_awaited_once()


async def test_recovered_scope_keeps_its_positive_stop_before_cgroup_disappears(tmp_path, monkeypatch):
    import os
    from harness import codex_provider_scope, native_worker
    events = tmp_path / "cgroup.events"
    events.write_text("populated 0\n")
    info = events.stat()
    finish = AsyncMock(return_value="unconfirmed")
    worker = SimpleNamespace(
        _unit=lambda *_: "ahs-native-attempt-provider-0.scope",
        _capture_cgroup=AsyncMock(return_value="/owned/scope"),
        _open_cgroup_events=lambda _: os.open(events, os.O_RDONLY),
        _create_cgroup_watch=AsyncMock(return_value=None),
        _stop_unit_with_events=AsyncMock(return_value="confirmed"), _finish_cgroup_watch=finish)
    monkeypatch.setattr(codex_provider_scope, "NativeLocalWorker", lambda: worker)
    monkeypatch.setattr(native_worker, "_safe_cgroup_path", lambda _: tmp_path)
    assert await codex_provider_scope.stop_recovered_provider_scope("attempt", 0, {
        "unit": "ahs-native-attempt-provider-0.scope", "control_group": "/owned/scope",
        "device": info.st_dev, "inode": info.st_ino}) == "confirmed"
    finish.assert_not_awaited()


@pytest.mark.parametrize("stage,expected", [("before_launch", "confirmed"), ("after_launch", "unconfirmed")])
async def test_startup_failure_distinguishes_unlaunched_and_unobserved_processes(tmp_path, monkeypatch, lifecycle, stage, expected):
    launch = AsyncMock(return_value=FakeProcess())
    monkeypatch.setattr(native_codex.asyncio, "create_subprocess_exec", launch)
    def unavailable(*args):
        raise ValueError("provider_scope_unavailable")
    if stage == "before_launch":
        monkeypatch.setattr(native_codex.CodexProviderScope, "command", unavailable)
    else:
        monkeypatch.setattr(native_codex.CodexProviderScope, "capture", AsyncMock(side_effect=ValueError("provider_scope_unavailable")))
    record = AsyncMock()
    result = await NativeCodexWorker().execute(job(tmp_path, record_codex_stop=record), asyncio.Event(),
                                              AsyncMock(), on_process_started=AsyncMock())
    assert (result.status, result.reason, result.stop_confirmation) == ("failed", "provider_scope_unavailable", expected)
    assert launch.await_count == int(stage == "after_launch")
    record.assert_not_awaited()


@pytest.mark.parametrize("outcome", ["complete", "hard", "soft", "cancel"])
async def test_worker_persists_before_disposal_and_preserves_verdict(tmp_path, monkeypatch, lifecycle, outcome):
    process = FakeProcess()
    monkeypatch.setattr(native_codex.asyncio, "create_subprocess_exec", AsyncMock(return_value=process))
    worker = NativeCodexWorker()
    async def run(*args):
        if outcome == "hard": await asyncio.Future()
        if outcome == "soft": raise ValueError("soft_timeout")
        if outcome == "cancel": raise asyncio.CancelledError
        return b"done"
    monkeypatch.setattr(worker, "_run", run)
    receipts = []
    async def save(raw):
        assert ("scope_stop", 0) in lifecycle.events
        assert ("scope_close", 0) not in lifecycle.events
        assert process.killed
        receipts.append(raw)
    invocation = job(tmp_path, timeout_seconds=.03, record_codex_stop=save)
    result = await worker.execute(invocation, asyncio.Event(), AsyncMock(), on_process_started=AsyncMock())
    expected = {"complete": ("succeeded", "completed"), "hard": ("timeout", "timeout"),
                "soft": ("timeout", "soft_timeout"), "cancel": ("cancelled", "cancelled")}
    assert (result.status, result.reason) == expected[outcome]
    assert result.stop_confirmation == "confirmed" and len(receipts) == 1
    assert all(value == "confirmed" for value in receipts[0]["components"].values())
    assert lifecycle.events[-1] == ("scope_close", 0)


@pytest.mark.parametrize("failure", ["exception", "timeout", "absent"])
async def test_persistence_failure_is_bounded_unconfirmed_and_redacted(tmp_path, monkeypatch, lifecycle, failure):
    monkeypatch.setattr(native_codex.asyncio, "create_subprocess_exec", AsyncMock(return_value=FakeProcess()))
    worker = NativeCodexWorker()
    monkeypatch.setattr(worker, "_run", AsyncMock(return_value=b"done"))
    async def save(raw):
        if failure == "timeout": await asyncio.Future()
        raise RuntimeError("secret-canary /private/path credential=value")
    events = []
    result = await asyncio.wait_for(worker.execute(job(tmp_path, record_codex_stop=None if failure == "absent" else save,
        progress_event=events.append), asyncio.Event(), AsyncMock(), on_process_started=AsyncMock()), .5)
    assert (result.status, result.stop_confirmation) == ("worker_lost", "unconfirmed")
    assert lifecycle.events[-1] == ("scope_close", 0)
    assert "secret-canary" not in repr(events) and "/private/path" not in repr(events)
    if failure != "absent":
        assert events[-1].payload == {"schema_version": "1", "stage": "persistence", "reason": failure, "pending_tasks": 0}


@pytest.mark.parametrize("remaining,hard,soft", [(1810, 1800, 1440), (110, 100, 80), (10000, 3600, 2880)])
def test_actual_start_reserves_grace_and_original_ratio(remaining, hard, soft):
    timeout = {"hard_seconds": 3600, "soft_seconds": 2880, "grace_seconds": 10}
    assert coding_deadlines(100, remaining, timeout, 3600) == (100 + hard, 100 + soft)


@pytest.mark.parametrize("remaining", [0, 9, 10, float("inf"), float("nan")])
def test_expired_actual_start_refused_before_provider_intent(remaining):
    with pytest.raises(ExecutionError, match="no stop grace"):
        coding_deadlines(100, remaining, {"hard_seconds": 3600, "soft_seconds": 2880, "grace_seconds": 10}, 3600)


@pytest.mark.parametrize("failure_stage", ["provider", "scope", "egress", "pipes"])
async def test_first_cleanup_failure_is_saved_without_exception_text(tmp_path, monkeypatch, lifecycle, failure_stage):
    process = FakeProcess()
    monkeypatch.setattr(native_codex.asyncio, "create_subprocess_exec", AsyncMock(return_value=process))
    worker = NativeCodexWorker()
    monkeypatch.setattr(worker, "_run", AsyncMock(return_value=b"done"))
    error = RuntimeError("secret-canary /private/path credential=value")
    if failure_stage == "provider":
        monkeypatch.setattr(native_codex, "stop_codex_process", AsyncMock(side_effect=error))
    if failure_stage == "scope":
        original = native_codex.CodexProviderScope.stop_retaining_evidence
        async def stop(scope, grace):
            await original(scope, grace)
            raise error
        monkeypatch.setattr(native_codex.CodexProviderScope, "stop_retaining_evidence", stop)
    if failure_stage == "egress": monkeypatch.setattr(lifecycle.broker, "close", AsyncMock(side_effect=error))
    if failure_stage == "pipes": monkeypatch.setattr(process, "wait", AsyncMock(side_effect=TimeoutError()))
    save = AsyncMock()
    result = await worker.execute(job(tmp_path, record_codex_stop=save), asyncio.Event(), AsyncMock(), on_process_started=AsyncMock())
    assert result.stop_confirmation == "unconfirmed"
    raw = save.await_args.args[0]
    assert raw["components"][failure_stage] == ("timeout" if failure_stage == "pipes" else "exception")
    assert "secret-canary" not in repr(raw) and "/private/path" not in repr(raw)
    assert lifecycle.events[-1] == ("scope_close", 0)


@pytest.mark.parametrize("change", ["init_missing", "init_uid", "init_boot", "init_older", "unit"])
def test_matching_digest_does_not_replace_required_initial_namespace_observation(saved, change):
    attempt, ownership, _ = saved
    scope = ownership["codex_provider_scope"]
    if change == "init_missing": scope.pop("namespace_init")
    if change == "init_uid": scope["namespace_init"]["uid"] += 1
    if change == "init_boot": scope["namespace_init"]["boot_id"] = "another"
    if change == "init_older": scope["namespace_init"]["start_ticks"] = 1
    if change == "unit": scope["unit"] = "another.scope"
    proof = make_stop_evidence(stop_evidence_context(attempt), ownership, StopComponents(**dict.fromkeys(STAGES, "confirmed")), 0)
    with pytest.raises(ValueError): validate_stop_evidence(proof.model_dump(), stop_evidence_context(attempt), ownership)


async def test_pending_cooperative_task_is_saved_and_never_positive(tmp_path, monkeypatch, lifecycle):
    monkeypatch.setattr(native_codex.asyncio, "create_subprocess_exec", AsyncMock(return_value=FakeProcess()))
    worker = NativeCodexWorker()
    release = asyncio.Event()
    owned = []
    async def run(*args):
        owned.append(asyncio.current_task())
        try: await asyncio.Future()
        except asyncio.CancelledError: await release.wait()
        return b""
    monkeypatch.setattr(worker, "_run", run)
    save = AsyncMock()
    try:
        result = await worker.execute(job(tmp_path, timeout_seconds=.05, grace_seconds=.01, record_codex_stop=save),
                                      asyncio.Event(), AsyncMock(), on_process_started=AsyncMock())
        assert (result.status, result.stop_confirmation) == ("timeout", "unconfirmed")
        raw = save.await_args.args[0]
        assert raw["pending_tasks"] == 1 and raw["components"]["tasks"] == "pending"
    finally:
        release.set()
        await asyncio.gather(*owned, return_exceptions=True)
