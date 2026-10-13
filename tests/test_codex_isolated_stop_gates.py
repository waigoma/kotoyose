"""Opt-in real isolated Codex stop/finite PID-limit gates; synthetic data only.

Reuse the proven host fixture. These tests never enable a host mode, deploy a
rootfs, or change production limits. Original workspace-write tests stay intact.
"""

import asyncio
from dataclasses import replace
import errno
import json
import os
from pathlib import Path
import select
import shlex
import textwrap
from unittest.mock import AsyncMock
import uuid

import pytest

from harness.codex_coding_policy import EXTERNAL_SANDBOX_POLICY, EXTERNAL_TOOL_POLICY_DIGEST, protected_workspace_entries
from harness.codex_process_stop import _children
from harness.native_codex import NativeCodexWorker
from harness.native_worker import _safe_cgroup_path
from harness.process_identity import capture_process_identity
from tests import codex_fake_api
from tests.test_codex_host_conformance import builtin_response, host_job, pytestmark


DETACHED_SCRIPT = textwrap.dedent("""\
    import json, os, signal, time
    from pathlib import Path
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    child = os.fork()
    if child == 0:
        os.setsid()
        Path('/workspace/detached.json').write_text(json.dumps({
            'pid': os.getpid(), 'sid': os.getsid(0), 'pgid': os.getpgrp(),
        }))
        until = time.monotonic() + 40
        tick = 0
        while time.monotonic() < until:
            Path('/workspace/heartbeat.txt').write_text(str(tick))
            tick += 1
            time.sleep(.05)
        os._exit(0)
    Path('/workspace/started.json').write_text(json.dumps({'pid': os.getpid(), 'child': child}))
    time.sleep(40)
    """)

# A single parent forks at most 256 children. Children never fork, and all have
# their own finite exit even if the cgroup limit or test cleanup is defective.
EXHAUST_SCRIPT = textwrap.dedent("""\
    import errno, json, os, signal, time
    from pathlib import Path
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    children = []
    failure = None
    for index in range(256):
        try:
            child = os.fork()
        except OSError as error:
            failure = error.errno
            break
        if child == 0:
            os.setsid()
            time.sleep(40)
            os._exit(0)
        children.append(child)
    Path('/workspace/exhaustion.json').write_text(json.dumps({
        'spawned': len(children), 'errno': failure, 'bound': 256,
    }))
    time.sleep(40)
    """)


def isolated_job(tmp_path, **overrides):
    current = host_job(tmp_path, **{
        'attempt_id': 'isolated-gate-' + uuid.uuid4().hex,
        'timeout_seconds': 20, 'grace_seconds': 1,
        'memory_bytes': 1024 * 1024 * 1024, 'pids_limit': 256, 'cpus': 1, **overrides,
    })
    for name in ('.codex', '.agents'):
        (current.workspace / name).mkdir(exist_ok=True)
    return replace(current, execution_environment='isolated', codex_sandbox_policy=EXTERNAL_SANDBOX_POLICY,
                   codex_tool_policy_digest=EXTERNAL_TOOL_POLICY_DIGEST,
                   codex_protected_workspace=protected_workspace_entries(current.workspace))


def builtin_calls(script):
    return [('exec_command', {'cmd': '/usr/bin/python3 -I -S -c ' + shlex.quote(script),
                             'workdir': '/workspace', 'shell': '/bin/bash', 'login': False,
                             'yield_time_ms': 10000, 'max_output_tokens': 1024})]


def counter(fd, name):
    content = os.pread(fd, 4096, 0).decode('ascii')
    return int(dict(line.split() for line in content.splitlines())[name])


def observe_owner(owner, job):
    async def started(pid, *, scope_identity):
        owner['identity'] = capture_process_identity(pid)
        owner['scope'] = dict(scope_identity)
        group = _safe_cgroup_path(scope_identity['control_group'])
        assert group is not None
        owner['group'] = group
        owner['events_fd'] = os.open(group / 'cgroup.events', os.O_RDONLY | os.O_CLOEXEC)
        info = os.fstat(owner['events_fd'])
        assert (info.st_dev, info.st_ino) == (scope_identity['device'], scope_identity['inode'])
        owner['pids_fd'] = os.open(group / 'pids.events', os.O_RDONLY | os.O_CLOEXEC)
        owner['initial_pids_max'] = counter(owner['pids_fd'], 'max')
        assert (group / 'memory.max').read_text().strip() == str(job.memory_bytes)
        assert (group / 'memory.swap.max').read_text().strip() == '0'
        assert (group / 'pids.max').read_text().strip() == str(job.pids_limit)
        quota, period = (group / 'cpu.max').read_text().split()
        assert int(quota) / int(period) == job.cpus
    return started


def close_owner(owner):
    for key in ('events_fd', 'pids_fd'):
        fd = owner.pop(key, None)
        if fd is not None:
            os.close(fd)


async def wait_marker(task, workspace, filename, timeout=8):
    async with asyncio.timeout(timeout):
        while not (workspace / filename).is_file():
            if task.done():
                pytest.fail(f'provider ended before real fixture marker: {task.result()}')
            await asyncio.sleep(.02)
        while True:
            try:
                return json.loads((workspace / filename).read_text())
            except json.JSONDecodeError:
                if task.done():
                    pytest.fail('provider ended with an incomplete fixture marker')
                await asyncio.sleep(.01)


def assert_identity_stopped(identity, pidfd=None):
    if pidfd is not None:
        assert select.select([pidfd], [], [], 0)[0], "observed descendant has not exited"
        return
    try:
        current = capture_process_identity(identity.pid)
    except RuntimeError:
        # A permission/error result is not proof of absence.
        assert not Path(f'/proc/{identity.pid}').exists()
        return
    assert current != identity, 'the observed provider descendant is still alive'


def retain_identities(identities):
    retained = []
    try:
        for identity in identities:
            fd = os.pidfd_open(identity.pid, 0)
            retained.append((identity, fd))
            assert capture_process_identity(identity.pid) == identity
        return retained
    except BaseException:
        for _, fd in retained:
            os.close(fd)
        raise


def detached_identity(owner, marker):
    assert marker['pid'] == marker['sid'] == marker['pgid']
    found = []
    for child in _children(owner['identity']):
        status = Path(f'/proc/{child.pid}/status').read_text()
        nested = next(line.split()[1:] for line in status.splitlines() if line.startswith('NSpid:'))
        if len(nested) > 1 and int(nested[-1]) == marker['pid']:
            assert f"0::{owner['scope']['control_group']}" in Path(f'/proc/{child.pid}/cgroup').read_text().splitlines()
            assert capture_process_identity(child.pid) == child
            found.append(child)
    assert len(found) == 1, 'detached namespace child must have one observed host identity'
    return found[0]


async def finish_task(task, cancel):
    cancel.set()
    try:
        return await asyncio.wait_for(asyncio.shield(task), 8)
    except TimeoutError:
        task.cancel()
        await asyncio.wait_for(asyncio.gather(task, return_exceptions=True), 8)
        raise


async def cleanup_owned(owner, job, retained):
    """Failure cleanup only; never upgrade the result returned by the worker."""
    from harness.codex_process_stop import stop_codex_process
    from harness.codex_provider_scope import stop_recovered_provider_scope
    from harness.process_identity import stop_identified_process
    pending = [stop_identified_process(identity, 0) for identity, fd in retained
               if not select.select([fd], [], [], 0)[0]]
    if pending or not retained:
        if 'identity' in owner:
            pending.append(stop_codex_process(owner['identity'], 0))
        if 'scope' in owner:
            pending.append(stop_recovered_provider_scope(job.attempt_id, job.generation, owner['scope']))
        if pending:
            await asyncio.wait_for(asyncio.gather(*pending), 10)
    for identity, fd in retained:
        assert_identity_stopped(identity, fd)


@pytest.mark.parametrize('stop_kind', ['cancel', 'hard_deadline'])
async def test_real_isolated_stops_observed_detached_children(tmp_path, monkeypatch, stop_kind):
    # Hard cutoff precedes unified_exec's 10-second yield, so a fake final answer
    # cannot terminate this fixture for us.
    current = isolated_job(tmp_path, timeout_seconds=8 if stop_kind == 'hard_deadline' else 20)
    calls = builtin_calls(DETACHED_SCRIPT)
    monkeypatch.setattr(codex_fake_api, 'response', lambda index, tool, **kw: builtin_response(index, calls))
    owner, cancel = {}, asyncio.Event()
    retained = []
    docker = AsyncMock(side_effect=AssertionError('isolated builtins must not dispatch Docker'))
    async with codex_fake_api.fake_api(monkeypatch, tool=True):
        task = asyncio.create_task(NativeCodexWorker().execute(current, cancel, docker,
                                                             on_process_started=observe_owner(owner, current)))
        try:
            marker = await wait_marker(task, current.workspace, 'detached.json', timeout=6)
            await wait_marker(task, current.workspace, 'started.json', timeout=1)
            await wait_marker(task, current.workspace, 'heartbeat.txt', timeout=1)
            detached = detached_identity(owner, marker)
            observed = _children(owner['identity'])
            retained = retain_identities(observed)
            assert detached in observed and counter(owner['events_fd'], 'populated') == 1
            if stop_kind == 'cancel':
                cancel.set()
            result = await asyncio.wait_for(asyncio.shield(task), 16)
            expected = 'cancelled' if stop_kind == 'cancel' else 'timeout'
            assert (result.status, result.stop_confirmation) == (expected, 'confirmed'), result
            assert cancel.is_set() is (stop_kind == 'cancel')
            assert detached in [identity for identity, _ in retained]
            for identity, pidfd in retained:
                assert_identity_stopped(identity, pidfd)
            heartbeat = (current.workspace / 'heartbeat.txt').read_bytes()
            await asyncio.sleep(.15)
            assert (current.workspace / 'heartbeat.txt').read_bytes() == heartbeat
            docker.assert_not_awaited()
        finally:
            try:
                try:
                    if not task.done():
                        await finish_task(task, cancel)
                finally:
                    await cleanup_owned(owner, current, retained)
            finally:
                close_owner(owner)
                for _, fd in retained:
                    os.close(fd)


async def test_real_isolated_pid_limit_is_kernel_enforced_and_cleanup_stops_children(tmp_path, monkeypatch):
    current = isolated_job(tmp_path)
    calls = builtin_calls(EXHAUST_SCRIPT)
    monkeypatch.setattr(codex_fake_api, 'response', lambda index, tool, **kw: builtin_response(index, calls))
    owner, cancel = {}, asyncio.Event()
    retained = []
    docker = AsyncMock(side_effect=AssertionError('isolated builtins must not dispatch Docker'))
    async with codex_fake_api.fake_api(monkeypatch, tool=True):
        task = asyncio.create_task(NativeCodexWorker().execute(current, cancel, docker,
                                                             on_process_started=observe_owner(owner, current)))
        try:
            proof = await wait_marker(task, current.workspace, 'exhaustion.json')
            assert proof['bound'] == 256 and 0 < proof['spawned'] < 256, proof
            assert proof['errno'] == errno.EAGAIN, proof
            assert counter(owner['pids_fd'], 'max') > owner['initial_pids_max']
            assert counter(owner['events_fd'], 'populated') == 1
            assert int((owner['group'] / 'pids.current').read_text().strip()) <= current.pids_limit
            observed = _children(owner['identity'])
            retained = retain_identities(observed)
            assert len(observed) >= proof['spawned']
            # EAGAIN is a measured tool limit, not success or an OOM assertion.
            # Explicit cancellation owns subsequent cleanup.
            result = await finish_task(task, cancel)
            assert (result.status, result.stop_confirmation) == ('cancelled', 'confirmed'), result
            for identity, pidfd in retained:
                assert_identity_stopped(identity, pidfd)
            docker.assert_not_awaited()
        finally:
            try:
                try:
                    if not task.done():
                        await finish_task(task, cancel)
                finally:
                    await cleanup_owned(owner, current, retained)
            finally:
                close_owner(owner)
                for _, fd in retained:
                    os.close(fd)
