from datetime import datetime, timezone

from harness.agent_work_clock import AgentWorkClock


class FakeTime:
    def __init__(self):
        self.value = 0.0

    def __call__(self):
        return self.value

    def advance(self, seconds):
        self.value += seconds


def test_queue_and_startup_are_not_agent_time():
    now = FakeTime()
    clock = AgentWorkClock(monotonic=now)
    now.advance(5)
    assert clock.sample().active_ms == 0
    clock.start()
    now.advance(2)
    assert clock.stop().active_ms == 2000


def test_normal_tool_elapsed_counts_once():
    now = FakeTime()
    clock = AgentWorkClock(monotonic=now)
    clock.start()
    now.advance(2)
    now.advance(1)
    assert clock.stop().active_ms == 3000
    assert clock.sample().active_ms == 3000


def test_approval_bridge_wait_is_excluded():
    now = FakeTime()
    clock = AgentWorkClock(monotonic=now)
    now.advance(5)
    clock.start()
    now.advance(2)
    clock.approval_wait_started()
    now.advance(3600)
    clock.approval_wait_finished()
    now.advance(1)
    assert clock.stop().active_ms == 3000
    assert clock.sample().active_ms == 3000


def test_running_sample_is_monotonic():
    now = FakeTime()
    clock = AgentWorkClock(monotonic=now)
    clock.start()
    now.advance(0.0019)
    assert clock.sample().active_ms == 1
    now.advance(0.001)
    assert clock.sample().active_ms == 2
    assert clock.sample().state == 'running'


def test_cleanup_is_not_work_time():
    now = FakeTime()
    clock = AgentWorkClock(monotonic=now)
    clock.start()
    now.advance(2)
    clock.stop()
    now.advance(60)
    assert clock.sample().active_ms == 2000


async def test_restart_marks_unmeasured_tail(tmp_path):
    import os
    from tests.fixtures.loop_limits import isolated_limits
    from tests.test_execution_store import _admit_ready
    from harness.agent_work_clock import WorkClockTracker
    from harness.execution_limits import project_limits

    async with isolated_limits(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL')) as (store, _, _):
        _, _, request, snapshot = await _admit_ready(store, tmp_path)
        request['limits_mode'] = 'agent_work_v1'
        snapshot['kind'] = 'agent'
        attempt, _ = await store.admit('caller-a', request, snapshot, 1)
        await store.mark_running(attempt['id'])
        tracker = WorkClockTracker(store.limits, 'caller-a', attempt['id'])
        now = FakeTime()
        tracker.clock = AgentWorkClock(monotonic=now)
        await tracker.start()
        now.advance(3)
        await tracker.checkpoint()
        tracker._task.cancel()
        import asyncio
        try:
            await tracker._task
        except asyncio.CancelledError:
            pass
        await store.cancel('caller-a', attempt['id'], 'coordinator_restarted')
        await store.limits.mark_unknown(attempt['id'])
        await store.finish(attempt['id'], 'worker_lost', 'coordinator_restarted', 'confirmed', None, {})
        now.advance(100)
        await tracker.checkpoint()
        observed = project_limits(await store.attempt('caller-a', attempt['id'])).execution_time
        assert observed.state == 'unknown' and observed.active_ms == 3000
        assert observed.finished_at is None


async def test_command_has_no_agent_time(tmp_path):
    import os
    from tests.fixtures.loop_limits import isolated_limits
    from tests.test_execution_store import _admit_ready

    async with isolated_limits(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL')) as (store, service, _):
        _, _, request, snapshot = await _admit_ready(store, tmp_path)
        request['limits_mode'] = 'agent_work_v1'
        snapshot['kind'] = 'command'
        attempt, _ = await store.admit('caller-a', request, snapshot, 1)
        await store.mark_running(attempt['id'])
        observed = (await service.describe_limits('caller-a', attempt['id']))['execution_time']
        assert observed['state'] == 'not_started' and observed['active_ms'] == 0


async def test_blocking_approval_keeps_existing_wait_semantics(tmp_path, monkeypatch):
    import asyncio
    import os
    from uuid import uuid4
    from tests.fixtures.loop_limits import isolated_limits
    from tests.test_execution_agent import _resources, _service_for_admission

    async with isolated_limits(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL')) as (store, _, _):
        service, _ = await _service_for_admission(store, tmp_path)
        policy = service.config.callers['caller-a']
        request, _, _ = await _resources(service, policy, tmp_path / 'workspace', tool_refs=['builtin:request-approval@1'])
        approval_id = str(uuid4())
        request = type(request).model_validate({**request.model_dump(mode='json'), 'limits_mode': 'agent_work_v1',
            'client_key': 'client:fixture', 'approval_bindings': [{'approval_id': approval_id,
                'subject_digest': 'a' * 64, 'wait_seconds': 1}]})
        snapshot = await service.admission.resolve('caller-a', policy, request)
        assert snapshot['limits_mode'] == 'agent_work_v1'
        attempt, _ = await store.admit('caller-a', request.model_dump(mode='json'), snapshot, 2)
        await store.mark_running(attempt['id'])
        clock = AgentWorkClock()
        clock.start()
        loop = asyncio.get_running_loop()
        start = loop.time()
        outcome = await store.client_tools.call('caller-a', attempt['id'], 'builtin:request-approval@1',
            {'approval_id': approval_id, 'subject_digest': 'a' * 64},
            datetime.fromisoformat(snapshot['deadline']), approval_clock=clock)
        elapsed = loop.time() - start
        assert 0.8 <= elapsed < 3
        assert outcome.result['outcome'] == 'approval_required'
        assert outcome.required_action['approval_id'] == approval_id
        assert clock.stop().active_ms < 500


def test_provider_wait_has_no_live_clock():
    now = FakeTime()
    clock = AgentWorkClock(monotonic=now)
    now.advance(3600)
    assert clock.sample().state == 'not_started'
    assert clock.sample().active_ms == 0


async def test_runtime_persists_work_and_excludes_approval_and_cleanup(tmp_path, monkeypatch):
    import asyncio
    import os
    from uuid import uuid4
    from harness import agent_work_clock
    from harness.execution_jobs import WorkerResult
    from harness.native_claude import NativeAgentResult
    from tests.fixtures.loop_limits import isolated_limits
    from tests.test_execution_agent import _resources, _service_for_admission

    now = FakeTime()
    monkeypatch.setattr(agent_work_clock, 'AgentWorkClock', lambda: AgentWorkClock(monotonic=now))
    async with isolated_limits(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL')) as (store, _, _):
        service, worker = await _service_for_admission(store, tmp_path)
        monkeypatch.setenv('AHS_AGENT_PROVIDER_TOKEN', 'test-token')
        policy = service.config.callers['caller-a']
        request, _, _ = await _resources(service, policy, tmp_path / 'workspace',
            tool_refs=['builtin:sandbox-exec@1', 'builtin:request-approval@1'])
        approval_id = str(uuid4())
        request = type(request).model_validate({**request.model_dump(mode='json'), 'limits_mode': 'agent_work_v1',
            'client_key': 'client:fixture', 'approval_bindings': [{'approval_id': approval_id,
                'subject_digest': 'a' * 64, 'wait_seconds': 1}]})
        snapshot = await service.admission.resolve('caller-a', policy, request)
        attempt, _ = await store.admit('caller-a', request.model_dump(mode='json'), snapshot, 2)
        await store.mark_running(attempt['id'])
        original_wait = store.client_tools.wait

        async def wait(*args, **kwargs):
            now.advance(3600)
            return await original_wait(*args, **kwargs)
        monkeypatch.setattr(store.client_tools, 'wait', wait)

        async def command(*args):
            now.advance(1)
            return WorkerResult('succeeded', 0, b'', b'', 'confirmed', 'completed')
        worker.execute.side_effect = command

        class Runtime:
            async def execute(self, job, cancel, execute_tool, *, on_process_started):
                assert job.limits_mode == 'agent_work_v1'
                now.advance(5)
                await on_process_started(os.getpid())
                now.advance(2)
                await execute_tool(('true',), '.')
                outcome = await job.client_tool_call('builtin:request-approval@1',
                    {'approval_id': approval_id, 'subject_digest': 'a' * 64})
                assert outcome.result['outcome'] == 'approval_required'
                job.on_runtime_stopped()
                now.advance(60)
                return NativeAgentResult('approval_required', 'approval_required', b'', 'confirmed',
                                         {'source': 'unknown', 'cost': None, 'input_tokens': None, 'output_tokens': None})
        service.agent_executor.runtime = Runtime()
        result = await service.agent_executor.execute(attempt, asyncio.Event(), worker=worker)
        assert result.status == 'approval_required'
        first = await service.describe_limits('caller-a', attempt['id'])
        second = await service.describe_limits('caller-a', attempt['id'])
        assert first['execution_time']['active_ms'] == 3000
        assert second['execution_time'] == first['execution_time']
        assert first['execution_time']['state'] == 'ended'


async def test_running_checkpoint_is_persisted_every_second(tmp_path):
    import asyncio
    import os
    from harness.agent_work_clock import WorkClockTracker
    from tests.fixtures.loop_limits import isolated_limits
    from tests.test_execution_store import _admit_ready

    async with isolated_limits(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL')) as (store, _, _):
        _, _, request, snapshot = await _admit_ready(store, tmp_path)
        request['limits_mode'] = 'agent_work_v1'
        snapshot['kind'] = 'agent'
        attempt, _ = await store.admit('caller-a', request, snapshot, 1)
        await store.mark_running(attempt['id'])
        now = FakeTime()
        tracker = WorkClockTracker(store.limits, 'caller-a', attempt['id'])
        tracker.clock = AgentWorkClock(monotonic=now)
        await tracker.start()
        before = await store.attempt('caller-a', attempt['id'])
        now.advance(2)
        await asyncio.sleep(1.15)
        after = await store.attempt('caller-a', attempt['id'])
        assert after['limits_state'] == 'running'
        assert after['limits_active_ms'] == 2000
        assert after['limits_sequence'] > before['limits_sequence']
        await tracker.finish(confirmed=True)


async def test_prestart_failure_records_zero(tmp_path):
    import os
    from tests.fixtures.loop_limits import isolated_limits
    from tests.test_execution_store import _admit_ready

    async with isolated_limits(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL')) as (store, service, _):
        _, _, request, snapshot = await _admit_ready(store, tmp_path)
        request['limits_mode'] = 'agent_work_v1'
        snapshot['kind'] = 'agent'
        attempt, _ = await store.admit('caller-a', request, snapshot, 1)
        await store.mark_running(attempt['id'])
        await store.finish(attempt['id'], 'failed', 'worker_failure', 'confirmed', None, {})
        measured = (await service.describe_limits('caller-a', attempt['id']))['execution_time']
        assert measured['state'] == 'ended'
        assert measured['started_at'] is None and measured['active_ms'] == 0
