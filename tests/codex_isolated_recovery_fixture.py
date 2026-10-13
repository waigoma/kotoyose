"""Opt-in subprocess fixture: synthetic controller launch and persisted-proof recovery.

Never invoke this helper outside the separately approved real-host gate. Recovery
receives JSON only, without the launching controller's live objects or handles.
"""

import asyncio
from dataclasses import asdict
import json
import os
from pathlib import Path
import sys
import signal
import time
import tempfile
from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest

from harness.codex_coding_policy import (
    EXTERNAL_SANDBOX_POLICY, EXTERNAL_TOOL_POLICY_DIGEST, HOST_MODE, HOST_TOOL_REF,
)
from harness.codex_provider_scope import CodexProviderExecutor, PROVIDER_WORKER_ID, stop_recovered_provider_scope
from harness.execution_service import ExecutionService
from harness.native_codex import NativeCodexWorker
from harness.process_identity import capture_process_identity
from tests import codex_fake_api
from tests.test_codex_host_conformance import ENABLED, builtin_response


CRASH_EXIT = 86


def write_json(path: Path, value: dict) -> None:
    """Replace a fixture-owned journal only after its complete bytes reach disk."""
    temporary = path.with_suffix('.writing')
    with temporary.open('w', encoding='utf-8') as stream:
        json.dump(value, stream, sort_keys=True)
        stream.flush()
        os.fsync(stream.fileno())
    temporary.chmod(0o600)
    temporary.replace(path)
    directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


def pinned_snapshot() -> dict:
    return {
        'kind': 'agent', 'backend': 'native', 'provider': 'codex',
        'codex_execution_mode': HOST_MODE, 'codex_sandbox': 'workspace-write',
        'execution_environment': 'isolated', 'codex_sandbox_policy': EXTERNAL_SANDBOX_POLICY,
        'codex_tool_policy_digest': EXTERNAL_TOOL_POLICY_DIGEST,
        'worker_id': PROVIDER_WORKER_ID, 'worker_capabilities': CodexProviderExecutor.public_snapshot(),
        'tool_refs': [HOST_TOOL_REF], 'image_id': None,
    }


async def launch(root: Path, attempt_id: str) -> None:
    from tests.test_codex_isolated_stop_gates import DETACHED_SCRIPT, builtin_calls, isolated_job

    # Abrupt exit deliberately skips TemporaryDirectory cleanup. Keep everything
    # under this test's own directory so its owner can remove it after stop proof.
    controller_temp = root / 'controller-tmp'
    controller_temp.mkdir(mode=0o700)
    tempfile.tempdir = str(controller_temp)
    job = isolated_job(root, attempt_id=attempt_id, timeout_seconds=20, grace_seconds=1,
                       memory_bytes=1024 * 1024 * 1024, pids_limit=256, cpus=1)
    attempt = {'id': job.attempt_id, 'generation': job.generation, 'snapshot': pinned_snapshot()}

    async def started(pid, *, scope_identity):
        operation = {
            'id': f'{job.attempt_id}-operation', 'kind': 'provider_process', 'state': 'sent',
            'result': {**asdict(capture_process_identity(pid)), 'codex_provider_scope': dict(scope_identity)},
        }
        write_json(root / 'ownership.json', {'version': 1, 'attempt': attempt, 'operation': operation})

    calls = builtin_calls(DETACHED_SCRIPT)
    # Keep the first builtin in flight while the outer test captures ownership.
    calls[0][1]['yield_time_ms'] = 10000
    cancel = asyncio.Event()
    docker = AsyncMock(side_effect=AssertionError('isolated recovery cannot dispatch Docker'))
    with pytest.MonkeyPatch.context() as monkeypatch:
        monkeypatch.setattr(codex_fake_api, 'response', lambda index, tool, **kwargs: builtin_response(index, calls))
        async with codex_fake_api.fake_api(monkeypatch, tool=True):
            task = asyncio.create_task(NativeCodexWorker().execute(job, cancel, docker, on_process_started=started))
            try:
                async with asyncio.timeout(22):
                    while not task.done():
                        if (root / 'crash-controller').exists():
                            os._exit(CRASH_EXIT)
                        await asyncio.sleep(.01)
                result = await task
                write_json(root / 'controller-result.json', {
                    'status': result.status, 'stop_confirmation': result.stop_confirmation,
                })
            finally:
                if not task.done():
                    cancel.set()
                    await asyncio.wait_for(task, 10)
                docker.assert_not_awaited()


class RecoveryProjection:
    """Bounded observations around existing calls; no scheduling/order/stop changes."""
    def __init__(self, scope):
        self.scope = scope
        self.started = time.monotonic()
        self.data = {'version': 1, 'events': [], 'truncated': False,
                     'observation_errors': 0, 'results': {}}

    def note(self, stage, **fields):
        try:
            if len(self.data['events']) >= 48:
                self.data['truncated'] = True
                return
            self.data['events'].append({'stage': stage,
                'ms': min(60000, max(0, int((time.monotonic() - self.started) * 1000))), **fields})
        except Exception:
            self.data['observation_errors'] += 1

    @staticmethod
    def outcome(result):
        return result if result in ('confirmed', 'unconfirmed') else 'other'

    @staticmethod
    def failure(exc):
        if isinstance(exc, asyncio.CancelledError): return 'cancelled'
        if isinstance(exc, TimeoutError): return 'timeout'
        if isinstance(exc, OSError): return 'os_error'
        if isinstance(exc, ValueError): return 'value_error'
        if isinstance(exc, RuntimeError): return 'runtime_error'
        return 'other'

    def inspect(self, fn, *args):
        try:
            fn(*args)
        except Exception:
            self.data['observation_errors'] += 1

    def group(self, value):
        return 'missing' if value is None else 'matching' if value == self.scope['control_group'] else 'other'

    def fd(self, value):
        if value is None:
            return {'opened': False}
        info = os.fstat(value)
        fields = {'opened': True, 'identity_matches':
                  (info.st_dev, info.st_ino) == (self.scope['device'], self.scope['inode'])}
        try:
            content = os.pread(value, 4096, 0)
            fields['populated'] = 1 if b'populated 1' in content else 0 if b'populated 0' in content else None
        except OSError as exc:
            fields['read_errno'] = exc.errno
        return fields

    def done(self, stage, args, result):
        if stage in ('pid', 'scope'):
            self.data['results'][stage] = self.outcome(result)
        if stage == 'capture':
            fields = {'group': self.group(result)}
        elif stage == 'open':
            fields = self.fd(result)
        elif stage == 'watch':
            fields = {'ready': result is not None}
            if result is not None:
                def completed(task):
                    if task.cancelled(): self.note('watch.completed', result='cancelled')
                    else:
                        try: self.note('watch.completed', result=bool(task.result()))
                        except BaseException as exc: self.note('watch.completed', result=self.failure(exc))
                result.add_done_callback(completed)
        elif stage == 'control':
            operation = args[1] if len(args) > 1 else ''
            fields = {'operation': operation if operation in ('show', 'kill') else 'other',
                      'signal': 'TERM' if '--signal=TERM' in args else 'KILL' if '--signal=KILL' in args else None,
                      'exit': result[0] if result is not None else None}
            if operation == 'show' and result is not None:
                values = dict(line.split('=', 1) for line in result[1].decode('ascii', errors='ignore').splitlines()
                              if '=' in line)
                if 'ControlGroup' in values: fields['group'] = self.group(values['ControlGroup'])
                if 'ActiveState' in values:
                    active = values['ActiveState']
                    fields['active'] = active if active in ('active', 'inactive', 'failed', 'deactivating', 'activating') else 'other'
        elif stage == 'children':
            fields = {'count': len(result)}
        elif stage == 'private_init':
            fields = {'present': result is not None}
        else:
            fields = {'result': self.outcome(result)}
        self.note(stage + '.end', **fields)

    def bind(self, patch):
        from harness import codex_process_stop, codex_provider_scope
        from harness.native_worker import NativeLocalWorker
        from harness.process_identity import _pidfd_backend
        def backend_metadata():
            opened, signalled = _pidfd_backend()
            self.data['python'] = list(sys.version_info[:3])
            self.data['pidfd_backend'] = {
                'os_open': callable(getattr(os, 'pidfd_open', None)),
                'signal_send': callable(getattr(signal, 'pidfd_send_signal', None)),
                'effective_open': callable(opened), 'effective_send': callable(signalled),
            }
        self.inspect(backend_metadata)

        def asynchronous(owner, name, stage):
            original = getattr(owner, name)
            async def wrapped(*args, **kwargs):
                self.note(stage + '.start')
                try:
                    result = await original(*args, **kwargs)
                except BaseException as exc:
                    self.note(stage + '.error', kind=self.failure(exc))
                    raise
                self.inspect(self.done, stage, args, result)
                return result
            patch.setattr(owner, name, wrapped)

        def synchronous(owner, name, stage):
            original = getattr(owner, name)
            def wrapped(*args, **kwargs):
                self.note(stage + '.start')
                try:
                    result = original(*args, **kwargs)
                except BaseException as exc:
                    self.note(stage + '.error', kind=self.failure(exc))
                    raise
                self.inspect(self.done, stage, args, result)
                return result
            patch.setattr(owner, name, wrapped)

        asynchronous(codex_process_stop, 'stop_codex_process', 'pid')
        asynchronous(codex_provider_scope, 'stop_recovered_provider_scope', 'scope')
        synchronous(codex_process_stop, '_children', 'children')
        synchronous(codex_process_stop, '_private_init', 'private_init')
        asynchronous(NativeLocalWorker, '_capture_cgroup', 'capture')
        synchronous(NativeLocalWorker, '_open_cgroup_events', 'open')
        asynchronous(NativeLocalWorker, '_create_cgroup_watch', 'watch')
        asynchronous(NativeLocalWorker, '_control', 'control')
        asynchronous(NativeLocalWorker, '_stop_unit_with_events', 'stop_with_events')
        asynchronous(NativeLocalWorker, '_finish_cgroup_watch', 'finish_watch')
        asynchronous(NativeLocalWorker, '_confirm_scope_inactive', 'inactive')

    def save(self, path):
        # Diagnostic failure cannot replace the underlying return or exception.
        try:
            while len(json.dumps(self.data).encode()) > 8192 and self.data['events']:
                self.data['truncated'] = True
                self.data['events'].pop()
            write_json(path, self.data)
        except Exception:
            pass


async def recover(root: Path, *, wrong_scope: bool = False) -> None:
    record = json.loads((root / 'ownership.json').read_text())
    assert record['version'] == 1
    attempt, operation = record['attempt'], record['operation']
    if wrong_scope:
        evidence = dict(operation['result']['codex_provider_scope'])
        evidence['inode'] += 1
        # Calling _stop_attempt with bad scope evidence would correctly still
        # stop its valid PID branch. This negative targets only scope identity.
        stop = await stop_recovered_provider_scope(attempt['id'], attempt['generation'], evidence)
        write_json(root / 'wrong-scope-result.json', {'stop_confirmation': stop})
        return

    resolutions = []

    async def operations(attempt_id):
        assert attempt_id == attempt['id']
        return [operation]

    async def resolve_operation(operation_id, stop):
        assert operation_id == operation['id']
        resolutions.append({'id': operation_id, 'state': 'confirmed' if stop == 'confirmed' else 'unknown'})

    service = ExecutionService.__new__(ExecutionService)
    service.store = SimpleNamespace(operations=operations, resolve_operation=resolve_operation)
    projection = RecoveryProjection(operation['result']['codex_provider_scope'])
    with pytest.MonkeyPatch.context() as patch:
        projection.bind(patch)
        try:
            stop = await service._stop_attempt(attempt)
        finally:
            projection.save(root / 'recovery-diagnostic.json')
    write_json(root / 'recovery-result.json', {'stop_confirmation': stop, 'resolutions': resolutions})


def main() -> None:
    if not ENABLED:
        raise SystemExit('Separately approved real-host conformance configuration is required')
    mode, raw_root, attempt_id = sys.argv[1:]
    root = Path(raw_root).resolve(strict=True)
    if mode == 'launch':
        asyncio.run(launch(root, attempt_id))
    elif mode in {'recover', 'wrong-scope'}:
        asyncio.run(recover(root, wrong_scope=mode == 'wrong-scope'))
    else:
        raise SystemExit('Unknown fixture mode')


if __name__ == '__main__':
    main()
