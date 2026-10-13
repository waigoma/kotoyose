"""Model-free checks for the opt-in test fixtures; never launch their scripts."""

import ast
import asyncio
import errno
import os
from pathlib import Path
from unittest.mock import Mock

import pytest

from harness.codex_coding_policy import EXTERNAL_SANDBOX_POLICY, EXTERNAL_TOOL_POLICY_DIGEST
from harness.process_identity import ProcessIdentity
from tests import test_codex_host_conformance as host
from tests import test_codex_isolated_stop_gates as gates


def test_isolated_fixture_pins_same_proven_boundary_and_bounded_resources(tmp_path, monkeypatch):
    monkeypatch.setattr(host, 'BINARY', '/usr/bin/false')
    monkeypatch.setattr(host, 'ROOTFS', str(tmp_path / 'not-launched'))
    monkeypatch.setattr(host, 'DIGEST', '0' * 64)
    job = gates.isolated_job(tmp_path)
    assert job.execution_environment == 'isolated'
    assert job.codex_sandbox_policy == EXTERNAL_SANDBOX_POLICY
    assert job.codex_tool_policy_digest == EXTERNAL_TOOL_POLICY_DIGEST
    assert (job.memory_bytes, job.pids_limit, job.cpus, job.timeout_seconds, job.grace_seconds) == (
        1024 * 1024 * 1024, 256, 1, 20, 1)
    assert [entry['name'] for entry in job.codex_protected_workspace] == ['.codex', '.agents']
    assert job.credential_value == '' and job.codex_auth_file.is_relative_to(tmp_path)


@pytest.mark.parametrize('script', [gates.DETACHED_SCRIPT, gates.EXHAUST_SCRIPT])
def test_synthetic_scripts_compile_without_execution(script):
    compile(script, '<synthetic-only>', 'exec')
    calls = gates.builtin_calls(script)
    assert len(calls) == 1 and calls[0][0] == 'exec_command'
    args = calls[0][1]
    assert args['yield_time_ms'] == 10000 and args['max_output_tokens'] == 1024
    assert args['workdir'] == '/workspace' and args['login'] is False
    # The loop is linear, finite and bounded independently of kernel enforcement.
    if script == gates.EXHAUST_SCRIPT:
        loop = next(node for node in ast.walk(ast.parse(script)) if isinstance(node, ast.For))
        assert ast.unparse(loop.iter) == 'range(256)'
        assert 'time.sleep(40)' in script and 'os._exit(0)' in script


def test_kernel_counter_parser_keeps_actual_numeric_evidence(tmp_path):
    path = tmp_path / 'synthetic-pids.events'
    path.write_text('max 7\n')
    fd = os.open(path, os.O_RDONLY)
    try:
        assert gates.counter(fd, 'max') == 7
    finally:
        os.close(fd)


def test_stopped_check_uses_retained_pidfd_without_pid_number_assumptions(monkeypatch):
    identity = ProcessIdentity(11, 22, 'synthetic-boot', 1000)
    monkeypatch.setattr(gates, 'capture_process_identity', Mock(side_effect=AssertionError('must use retained fd')))
    monkeypatch.setattr(gates.select, 'select', lambda *args: ([33], [], []))
    gates.assert_identity_stopped(identity, 33)
    monkeypatch.setattr(gates.select, 'select', lambda *args: ([], [], []))
    with pytest.raises(AssertionError, match='has not exited'):
        gates.assert_identity_stopped(identity, 33)


@pytest.mark.parametrize('pidfd_available', [True, False], ids=['symbol-present', 'symbol-absent'])
def test_pidfd_collection_closes_partial_list_on_identity_race(monkeypatch, pidfd_available):
    if pidfd_available:
        monkeypatch.setattr(gates.os, 'pidfd_open', Mock(side_effect=AssertionError('must inject fake')), raising=False)
    else:
        monkeypatch.delattr(gates.os, 'pidfd_open', raising=False)
    assert hasattr(gates.os, 'pidfd_open') is pidfd_available
    identity = ProcessIdentity(11, 22, 'synthetic-boot', 1000)
    opened = iter([33, 34])
    monkeypatch.setattr(gates.os, 'pidfd_open', lambda *args: next(opened), raising=False)
    monkeypatch.setattr(gates, 'capture_process_identity', Mock(side_effect=[identity, RuntimeError('synthetic race')]))
    close = Mock()
    monkeypatch.setattr(gates.os, 'close', close)
    with pytest.raises(RuntimeError, match='synthetic race'):
        gates.retain_identities([identity, identity])
    assert [item.args[0] for item in close.call_args_list] == [33, 34]


async def test_incomplete_marker_is_not_success_and_stopped_task_is_reported(tmp_path):
    (tmp_path / 'marker.json').write_text('{')
    task = asyncio.create_task(asyncio.sleep(0))
    await task
    with pytest.raises(pytest.fail.Exception, match='incomplete fixture marker'):
        await gates.wait_marker(task, tmp_path, 'marker.json', timeout=.1)
    assert errno.EAGAIN != 0 and Path(tmp_path / 'marker.json').read_text() == '{'


async def test_early_completed_worker_still_cleans_saved_owner_without_descendant_list(monkeypatch):
    from types import SimpleNamespace
    from unittest.mock import AsyncMock
    from harness import codex_process_stop, codex_provider_scope
    identity = ProcessIdentity(11, 22, 'synthetic-boot', 1000)
    scope = {'unit': 'fixture-owned'}
    pid_stop, scope_stop = AsyncMock(return_value='unconfirmed'), AsyncMock(return_value='unconfirmed')
    monkeypatch.setattr(codex_process_stop, 'stop_codex_process', pid_stop)
    monkeypatch.setattr(codex_provider_scope, 'stop_recovered_provider_scope', scope_stop)
    await gates.cleanup_owned({'identity': identity, 'scope': scope},
                              SimpleNamespace(attempt_id='fixture', generation=7), [])
    pid_stop.assert_awaited_once_with(identity, 0)
    scope_stop.assert_awaited_once_with('fixture', 7, scope)


def test_recovery_fixture_journal_round_trip_and_disabled_entrypoint(tmp_path, monkeypatch):
    import json
    from tests import codex_isolated_recovery_fixture as fixture
    record = {'version': 1, 'snapshot': fixture.pinned_snapshot()}
    path = tmp_path / 'ownership.json'
    fixture.write_json(path, record)
    assert json.loads(path.read_text()) == record
    assert path.stat().st_mode & 0o777 == 0o600
    assert not path.with_suffix('.writing').exists()
    monkeypatch.setattr(fixture, 'ENABLED', False)
    with pytest.raises(SystemExit, match='Separately approved'):
        fixture.main()


async def test_recovery_projection_preserves_results_and_exact_exceptions(monkeypatch):
    from harness import codex_process_stop, codex_provider_scope
    from tests.codex_isolated_recovery_fixture import RecoveryProjection
    calls = []
    token = object()
    failure = RuntimeError('synthetic secret must not be copied')
    async def pid(*args, **kwargs):
        calls.append((args, kwargs))
        return token
    async def scope(*args, **kwargs):
        raise failure
    monkeypatch.setattr(codex_process_stop, 'stop_codex_process', pid)
    monkeypatch.setattr(codex_provider_scope, 'stop_recovered_provider_scope', scope)
    projection = RecoveryProjection({'control_group': '/fixture', 'device': 1, 'inode': 2})
    with pytest.MonkeyPatch.context() as patch:
        projection.bind(patch)
        assert await codex_process_stop.stop_codex_process('identity', 0) is token
        with pytest.raises(RuntimeError) as caught:
            await codex_provider_scope.stop_recovered_provider_scope('attempt', 7, {})
        assert caught.value is failure
    assert calls == [(('identity', 0), {})]
    assert 'synthetic secret' not in str(projection.data)
    assert {'stage': 'scope.error', 'kind': 'runtime_error'} == {
        key: value for key, value in projection.data['events'][-1].items() if key != 'ms'}


async def test_recovery_projection_observation_errors_do_not_replace_open_result(monkeypatch):
    from harness.native_worker import NativeLocalWorker
    from tests.codex_isolated_recovery_fixture import RecoveryProjection
    monkeypatch.setattr(NativeLocalWorker, '_open_cgroup_events', lambda self, group: 9876)
    projection = RecoveryProjection({'control_group': '/fixture', 'device': 1, 'inode': 2})
    with pytest.MonkeyPatch.context() as patch:
        projection.bind(patch)
        monkeypatch.setattr(os, 'fstat', Mock(side_effect=OSError(errno.EBADF, 'synthetic observer error')))
        assert NativeLocalWorker()._open_cgroup_events('/fixture') == 9876
    assert projection.data['observation_errors'] == 1


def test_recovery_projection_is_bounded_and_never_copies_control_output(tmp_path):
    import json
    from tests.codex_isolated_recovery_fixture import RecoveryProjection
    projection = RecoveryProjection({'control_group': '/fixture', 'device': 1, 'inode': 2})
    projection.done('control', (object(), 'show'), (1, b'ControlGroup=/private/dynamic\nActiveState=secret\n', b'credential-secret'))
    projection.done('capture', (), '/private/dynamic')
    for _ in range(100):
        projection.note('fixed.stage', result='unconfirmed')
    projection.data['results'] = {'pid': 'confirmed', 'scope': 'unconfirmed'}
    path = tmp_path / 'diagnostic.json'
    projection.save(path)
    raw = path.read_bytes()
    report = json.loads(raw)
    assert len(raw) <= 8192 and report['truncated'] is True and len(report['events']) == 48
    assert report['results'] == {'pid': 'confirmed', 'scope': 'unconfirmed'}
    assert not any(secret in raw for secret in (b'/private', b'credential', b'secret'))
    assert report['events'][0]['active'] == 'other' and report['events'][0]['group'] == 'other'


def test_recovery_projection_save_failure_is_observational(tmp_path, monkeypatch):
    from tests import codex_isolated_recovery_fixture as fixture
    projection = fixture.RecoveryProjection({'control_group': '/fixture', 'device': 1, 'inode': 2})
    monkeypatch.setattr(fixture, 'write_json', Mock(side_effect=OSError('synthetic unavailable')))
    assert projection.save(tmp_path / 'diagnostic.json') is None
