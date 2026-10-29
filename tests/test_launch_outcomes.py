"""Launch evidence survives runtime cleanup, service and the limits endpoint."""
import asyncio
import os
import tempfile
from pathlib import Path
from unittest.mock import AsyncMock

import httpx
import pytest

from harness.native_codex import NativeCodexWorker
from tests.codex_runtime_fixture import codex_rootfs  # noqa: F401
from tests.fixtures.loop_limits import isolated_limits
from tests.test_execution_agent import _resources, _service_for_admission
from tests.test_native_codex import job


@pytest.mark.parametrize('case', ['cancel_during_broker_start', 'ambiguous_launch'])
async def test_launch_outcome_reaches_limits_and_stop_evidence(tmp_path, monkeypatch, codex_rootfs, case):
    entered, release, cancel = asyncio.Event(), asyncio.Event(), asyncio.Event()
    class Egress:
        def __init__(self, *args, **kwargs):
            self.directory = tempfile.TemporaryDirectory(dir=tmp_path)
            self.failure_reason = None
            self.failure_limit = None
        async def start(self):
            entered.set()
            await release.wait()
            return Path(self.directory.name) / 'fixture.sock'
        async def close(self, grace):
            self.directory.cleanup()
            return 'unconfirmed' if case == 'cancel_during_broker_start' else 'confirmed'
        def redact(self, content):
            return content
    monkeypatch.setattr('harness.native_codex.CodexEgress', Egress)
    if case == 'ambiguous_launch':
        async def unknown_spawn(*args, **kwargs):
            raise TimeoutError
        monkeypatch.setattr('harness.native_codex.asyncio.create_subprocess_exec', unknown_spawn)

    async with isolated_limits(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL')) as (store, _, app):
        service, _ = await _service_for_admission(store, tmp_path)
        policy = service.config.callers['caller-a']
        request, _, _ = await _resources(service, policy, tmp_path / 'workspace', tool_refs=[])
        request = request.model_copy(update={'limits_mode': 'agent_work_v1'})
        snapshot = await service.admission.resolve('caller-a', policy, request)
        attempt, _ = await store.admit('caller-a', request.model_dump(mode='json'), snapshot, 2)
        results = []
        async def run_runtime(attempt, cancellation, *, worker, interaction, tracker):
            operation = await store.prepare_operation(attempt['id'], 'provider_process')
            async def started(_pid):
                await tracker.start()
            result = await NativeCodexWorker().execute(job(tmp_path, limits_mode='agent_work_v1',
                codex_rootfs=codex_rootfs[0], codex_rootfs_digest=codex_rootfs[1],
                deadline_monotonic=asyncio.get_running_loop().time() + 60,
                work_remaining=lambda: 10, validate_start=AsyncMock()), cancellation, AsyncMock(),
                on_process_started=started)
            results.append(result)
            await store.resolve_operation(operation, result.stop_confirmation)
            return result
        monkeypatch.setattr(service.agent_executor, '_execute', run_runtime)
        task = asyncio.create_task(service._execute(attempt, cancel))
        await asyncio.wait_for(entered.wait(), 5)
        if case == 'cancel_during_broker_start':
            cancel.set()
        release.set()
        await asyncio.wait_for(task, 5)
        row = await store.attempt('caller-a', attempt['id'])
        assert results[0].stop_confirmation == row['stop_confirmation'] == 'unconfirmed'
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url='http://test') as client:
            response = await client.get(f"/v1/attempts/{attempt['id']}/limits", headers={'Authorization': 'Bearer caller-a'})
        assert response.status_code == 200
        observed = response.json()['execution_time']
        if case == 'ambiguous_launch':
            assert results[0].launch_outcome == 'unknown'
            assert (observed['state'], observed['active_ms'], observed['started_at'], observed['finished_at']) == ('unknown', 0, None, None)
        else:
            assert results[0].launch_outcome == 'not_started'
            assert observed['state'] == 'ended' and observed['active_ms'] == 0
            assert observed['started_at'] is None and observed['finished_at'] is not None
            assert response.json()['resource_usage'] == {'output_bytes': 0, 'turns': 0}


def test_docker_suite_missing_database_fails_instead_of_skipping():
    import subprocess
    import sys

    env = dict(os.environ)
    env.pop('HARNESS_EXECUTION_SERVICE_TEST_DATABASE_URL', None)
    env.pop('HARNESS_EXECUTION_AGENT_TEST_DATABASE_URL', None)
    env['HARNESS_DOCKER_TEST_IMAGE'] = 'fixture'
    result = subprocess.run([sys.executable, '-m', 'pytest', '-q', '-p', 'no:randomly', '--tb=short',
        'tests/test_execution_service.py::test_cancel_by_key_fences_late_dispatch_without_starting_a_worker[sandbox]',
        'tests/test_execution_agent.py::test_caller_cannot_issue_trusted_definition_or_input_without_provenance_authority'],
        cwd=Path(__file__).resolve().parents[1], env=env, capture_output=True, text=True)
    assert result.returncode != 0
    assert '2 errors' in result.stdout
    assert result.stdout.count('Dedicated test database connection is required') >= 2
    assert 'skipped' not in result.stdout


@pytest.mark.parametrize(('state', 'known_ms'), [('not_started', 0), ('unknown', 7)])
async def test_store_preserves_unknown_launch_lower_bound(tmp_path, state, known_ms):
    from tests.test_execution_store import _admit_ready

    async with isolated_limits(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL')) as (store, service, _):
        _, _, request, snapshot = await _admit_ready(store, tmp_path)
        request['limits_mode'] = 'agent_work_v1'
        snapshot.update(kind='agent', limits_mode='agent_work_v1')
        attempt, _ = await store.admit('caller-a', request, snapshot, 1)
        await store.mark_running(attempt['id'])
        await store.pool.execute('UPDATE harness.execution_attempts SET limits_state=$2, limits_active_ms=$3 WHERE id=$1',
                                 attempt['id'], state, known_ms)
        await store.finish(attempt['id'], 'failed', 'launch_unknown', 'unconfirmed', None, {}, launch_outcome='unknown')
        observed = (await service.describe_limits('caller-a', attempt['id']))['execution_time']
        assert (observed['state'], observed['active_ms'], observed['started_at'], observed['finished_at']) == (
            'unknown', known_ms, None, None)


async def test_legacy_failed_launch_is_unconfirmed_and_unknown(tmp_path, monkeypatch):
    from harness.legacy_agent import LegacyAgentJob, LegacyAgentWorker

    async def uncertain_spawn(*args, **kwargs):
        raise OSError('fixture launch failure')
    monkeypatch.setattr('harness.legacy_agent.asyncio.create_subprocess_exec', uncertain_spawn)
    job = LegacyAgentJob(workspace=tmp_path, config={}, legacy_model='fixture', instructions='', prompt='',
        output_contract='text', max_turns=1, timeout_seconds=1, grace_seconds=0.1, output_limit_bytes=1024,
        memory_bytes=1024 * 1024, pids_limit=8, cpus=1)
    result = await LegacyAgentWorker().execute(job, asyncio.Event(), on_process_started=AsyncMock(), on_event=AsyncMock())
    assert (result.launch_outcome, result.stop_confirmation) == ('unknown', 'unconfirmed')
