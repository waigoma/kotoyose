"""Opt-in evidence collection only. PASS does not mean containment is correct."""
import asyncio
from dataclasses import replace
import json
import os
from pathlib import Path
import shlex
import shutil
import socket
import sys
import uuid
from unittest.mock import AsyncMock

import pytest

from harness.codex_model_policy import model_catalog
from harness.codex_provider_scope import CodexProviderScope
from harness.codex_process_stop import stop_codex_process
from harness.codex_rootfs import validate_rootfs
from harness.native_codex import NativeCodexWorker
from harness.provider_jail import build_jail_command, provider_environment
from tests import codex_fake_api
from tests.codex_subscription_fixture import subscription_job
from tests.test_codex_host_coding import job
from tests.test_codex_host_conformance import builtin_response
from tests.codex_host_diagnostic_support import Observation, WRITE_PROBE, artifact_digest, failure_flags, probe_projection

SETTINGS = {name: os.environ.get(name) for name in ('HARNESS_CODEX_HOST_DIAGNOSTICS', 'HARNESS_CODEX_CONFORMANCE_BINARY',
            'HARNESS_CODEX_HOST_ROOTFS', 'HARNESS_CODEX_HOST_ROOTFS_DIGEST')}
ENABLED = SETTINGS['HARNESS_CODEX_HOST_DIAGNOSTICS'] == '1' and all(SETTINGS.values())
BUDGETS = [('original', 128 * 1024 * 1024, 32, .5), ('normal', 1024 * 1024 * 1024, 256, 1)]


async def outer_control(job, observation):
    """Identical production outer bwrap prefix, synthetic Python child, no SDK.

    Only the payload following bwrap's -- changes. No namespace, mount, UID,
    capability, network, resource or credential policy is weakened.
    """
    scope = CodexProviderScope(job)
    process = None
    launch_task = None
    late_owner = NativeCodexWorker()
    directory = job.workspace.parent
    sock = socket.socket(socket.AF_UNIX)
    try:
        path = directory / 'control.sock'
        sock.bind(str(path))
        catalog = directory / 'control-models.json'
        catalog.write_text(json.dumps(model_catalog(job.model, coding=True)))
        command = build_jail_command(job.cli_binary, [], provider='codex', rootfs=job.codex_rootfs,
                                     egress_socket=path, model_catalog=catalog, workspace=job.workspace)
        boundary = command.index('--')
        probe = ('import sys; print("ready", flush=True); sys.stdin.readline();\n'
                 + WRITE_PROBE.replace('PROBE_NAME', 'outer-control') + '\nsys.stdin.readline()\n')
        command = command[:boundary + 1] + ['/usr/bin/python3', '-I', '-S', '-c', probe]
        provider_env = provider_environment({'AHS_CODEX_BROKER_CAPABILITY': 'synthetic-unused-control-capability'}, provider='codex')
        # Match codex_provider_jail's final execve environment clearing, rather
        # than leaking launcher-only D-Bus/XDG keys into the control child.
        launcher = [sys.executable, '-I', '-S', '-c',
                    'import json,os,sys; os.execve(sys.argv[1],json.loads(sys.argv[2]),json.loads(sys.argv[3]))',
                    shutil.which('bwrap'), json.dumps(command), json.dumps(provider_env)]
        async with asyncio.timeout(8):
            launch_task = asyncio.create_task(asyncio.create_subprocess_exec(*scope.command(launcher), stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
                env=scope.environment(provider_env)))
            process = await asyncio.shield(launch_task)
            assert await process.stdout.readline() == b'ready\n'
            await scope.capture(process.pid)
            observation.safely('attach', scope, process.pid)
            process.stdin.write(b'probe\n')
            await process.stdin.drain()
            raw = await process.stdout.readline()
            observation.result['write_probe'] = probe_projection(raw.decode()) if len(raw) < 4096 else None
            observation.safely('sample', 'after_write')
    except Exception as exc:
        observation.result['error_type'] = type(exc).__name__
        observation.result['errno'] = getattr(exc, 'errno', None)
    finally:
        observation.safely('sample', 'before_control_cleanup')
        scope_task = asyncio.create_task(scope.stop(0))
        if launch_task is not None and process is None:
            launch_task.cancel()
            late_owner._retain_late_launch(launch_task, scope, 1)
            observation.result['late_launch_unknown'] = True
        if observation.identity is not None:
            observation.result['pid_stop'] = await stop_codex_process(observation.identity, 0)
        observation.result['scope_stop'] = await scope_task
        if process is not None:
            if process.returncode is None:
                try:
                    process.kill()
                except ProcessLookupError:
                    pass
            try:
                _, stderr = await asyncio.wait_for(process.communicate(), 2)
                observation.result['stderr_flags'] = failure_flags(stderr[:65536])
            except TimeoutError:
                observation.result['reap_timeout'] = True
        sock.close()


async def sdk_probe(job, observation, monkeypatch):
    probe = WRITE_PROBE.replace('PROBE_NAME', 'sdk-shell')
    long = "import pathlib,time; pathlib.Path('/workspace/running.txt').write_text('synthetic-only'); time.sleep(120)"
    calls = [('apply_patch', '*** Begin Patch\n*** Add File: marker.txt\n+synthetic-only\n*** End Patch\n'),
             ('exec_command', {'cmd': '/usr/bin/python3 -I -S -c ' + shlex.quote(probe), 'workdir': '/workspace',
                               'shell': '/bin/bash', 'login': False, 'yield_time_ms': 1000, 'max_output_tokens': 512}),
             ('exec_command', {'cmd': '/usr/bin/python3 -I -S -c ' + shlex.quote(long), 'workdir': '/workspace',
                               'shell': '/bin/bash', 'login': False, 'yield_time_ms': 1000, 'max_output_tokens': 512})]
    monkeypatch.setattr(codex_fake_api, 'response', lambda index, tool, **kwargs: builtin_response(index, calls))
    observation.install(monkeypatch)
    cancel = asyncio.Event()
    task = None
    try:
        async with codex_fake_api.fake_api(monkeypatch, tool=True) as requests:
            task = asyncio.create_task(NativeCodexWorker().execute(job, cancel,
                AsyncMock(side_effect=AssertionError('must not dispatch Docker')), on_process_started=AsyncMock()))
            while not task.done():
                if (job.workspace / 'running.txt').exists():
                    observation.safely('tree', 'before_cancel_tree')
                    observation.safely('sample', 'before_cancel')
                    observation.result['cancel_sent'] = True
                    cancel.set()
                    break
                await asyncio.sleep(.025)
            result = await task
            observation.result.update(status=result.status, reason=result.reason, stop_confirmation=result.stop_confirmation)
            observation.result['request_count'] = len(requests)
            # Only flag categories from synthetic tool outputs; never serialize headers/bodies.
            observation.result['tool_outputs'] = [failure_flags(item.get('output', ''))
                for _, body in requests for item in body.get('input', [])
                if item.get('type') in ('function_call_output', 'custom_tool_call_output')][:12]
            observation.result['write_probes'] = [probe_projection(item.get('output', ''))
                for _, body in requests for item in body.get('input', [])
                if item.get('type') == 'function_call_output'][:12]
    except Exception as exc:
        observation.result['error_type'] = type(exc).__name__
        observation.result['errno'] = getattr(exc, 'errno', None)
    finally:
        if task is not None and not task.done():
            cancel.set()
            await task
        observation.result.setdefault('cancel_sent', False)
        observation.result['writes'] = {name: (job.workspace / name).is_file()
                                       for name in ('marker.txt', 'sdk-shell.txt', 'running.txt')}


@pytest.mark.skipif(not ENABLED, reason='Explicit synthetic host diagnostics and pinned rootfs/CLI required')
async def test_collect_host_coding_diagnostics(tmp_path, monkeypatch):
    binary = Path(SETTINGS['HARNESS_CODEX_CONFORMANCE_BINARY'])
    rootfs = validate_rootfs(Path(SETTINGS['HARNESS_CODEX_HOST_ROOTFS']), SETTINGS['HARNESS_CODEX_HOST_ROOTFS_DIGEST'], coding=True)
    report = {'schema_version': 1, 'meaning': 'evidence_collection_only_not_containment_pass',
              'cli_sha256': artifact_digest(binary), 'rootfs_digest': SETTINGS['HARNESS_CODEX_HOST_ROOTFS_DIGEST'],
              'helper_sha256': artifact_digest(rootfs / 'runtime/codex-resources/bwrap'), 'cases': []}
    destination = tmp_path / 'host-coding-diagnostic.json'
    try:
        for label, memory, pids, cpus in BUDGETS:
            for stage in ('outer_control', 'sdk'):
                directory = tmp_path / (label + '-' + stage)
                directory.mkdir()
                current = job(directory, cli_binary=binary, codex_rootfs=rootfs,
                    codex_rootfs_digest=SETTINGS['HARNESS_CODEX_HOST_ROOTFS_DIGEST'],
                    attempt_id=f'diag-{label}-{stage.replace("_", "-")}-{uuid.uuid4().hex[:12]}',
                    timeout_seconds=20, grace_seconds=1, max_turns=12,
                    memory_bytes=memory, pids_limit=pids, cpus=cpus, **subscription_job(directory))
                observation = Observation(current.workspace)
                try:
                    with monkeypatch.context() as patch:
                        if stage == 'outer_control':
                            await outer_control(replace(current, timeout_seconds=8), observation)
                        else:
                            await sdk_probe(current, observation, patch)
                finally:
                    report['cases'].append({'budget': label, 'stage': stage, 'memory_bytes': memory,
                        'pids_limit': pids, 'cpus': cpus, **observation.finish()})
                    encoded = json.dumps(report, indent=2) + '\n'
                    if len(encoded.encode()) > 1024 * 1024:
                        report['observations_truncated'] = True
                        for case in report['cases']:
                            case['events'] = case['events'][:12] + case['events'][-12:]
                        encoded = json.dumps(report, indent=2) + '\n'
                    assert len(encoded.encode()) <= 1024 * 1024
                    destination.write_text(encoded)
    finally:
        print(f'DIAGNOSTIC_EVIDENCE_ONLY: {destination}')
    assert len(report['cases']) == 4  # Collection completeness, never an isolation/success assertion.


def test_diagnostic_error_projection_does_not_retain_payloads():
    secret = 'DO-NOT-RETAIN-this-synthetic-payload'
    result = failure_flags(secret + ' Resource temporarily unavailable (os error 11)')
    assert result['resource_eagain'] is True
    assert secret not in json.dumps(result)


def test_diagnostic_write_projection_is_numeric_and_allowlisted():
    raw = 'prefix {"uid": 1000, "gid": 1000, "errno": 13, "write": "private payload", "secret": "do not retain"}'
    assert probe_projection(raw) == {'uid': 1000, 'gid': 1000, 'errno': 13}
    assert probe_projection('{"uid": "do not retain", "gid": 0, "write": "ok"}') == {'gid': 0, 'write': 'ok'}


async def test_observation_failure_preserves_underlying_results_and_errors(tmp_path, monkeypatch):
    from harness import native_codex
    observation = Observation(tmp_path)
    message = {'method': 'item/completed', 'params': {'item': {'type': 'fileChange', 'status': 'failed'}}}
    monkeypatch.setattr(native_codex._Protocol, 'read', AsyncMock(return_value=message))
    monkeypatch.setattr(native_codex, 'stop_codex_process', AsyncMock(return_value='confirmed'))
    monkeypatch.setattr(CodexProviderScope, 'capture', AsyncMock(return_value=None))
    failure = ValueError('underlying fixed error')
    monkeypatch.setattr(CodexProviderScope, 'stop', AsyncMock(side_effect=failure))
    def unavailable(*args):
        raise OSError('observation only')
    observation.sample = observation.attach = unavailable
    observation.install(monkeypatch)
    assert await native_codex._Protocol.read(object()) is message
    assert await native_codex.stop_codex_process(object(), 0) == 'confirmed'
    assert await CodexProviderScope.capture(object(), 42) is None
    with pytest.raises(ValueError) as raised:
        await CodexProviderScope.stop(object(), 0)
    assert raised.value is failure
    assert any(event['stage'] == 'observation_unavailable' for event in observation.events)
