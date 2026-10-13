"""Real-host recovery gates; synthetic upstream and no production persistence.

The live positive proves saved-evidence recovery in a new process. The actual
controller-crash gate proves parent-death containment and fail-closed recovery
after proof disappears. Neither claims database startup/lease integration.
"""

import asyncio
from contextlib import asynccontextmanager
import json
import os
from pathlib import Path
import select
import signal
import sys
import uuid

from harness.codex_process_stop import _children
from harness.codex_provider_scope import stop_recovered_provider_scope
from harness.native_worker import NativeLocalWorker, _safe_cgroup_path
from harness.process_identity import ProcessIdentity, capture_process_identity, stop_identified_process
from tests.codex_isolated_recovery_fixture import CRASH_EXIT
from tests.test_codex_host_conformance import pytestmark


async def subprocess_fixture(mode, root, attempt_id):
    # Output never contains provider input, credential values, or environment.
    repository = Path(__file__).resolve().parents[1]
    keys = (
        'PATH', 'LANG', 'HOME', 'XDG_RUNTIME_DIR', 'DBUS_SESSION_BUS_ADDRESS',
        'HARNESS_CODEX_HOST_CODING_TESTS', 'HARNESS_CODEX_CONFORMANCE_BINARY',
        'HARNESS_CODEX_HOST_ROOTFS', 'HARNESS_CODEX_HOST_ROOTFS_DIGEST',
    )
    environment = {key: os.environ[key] for key in keys if key in os.environ}
    environment['PYTHONPATH'] = os.pathsep.join((str(repository / 'src'), str(repository)))
    return await asyncio.create_subprocess_exec(
        sys.executable, '-m', 'tests.codex_isolated_recovery_fixture', mode, str(root), attempt_id,
        cwd=repository, env=environment,
        stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.DEVNULL, stderr=asyncio.subprocess.DEVNULL,
    )


async def run_recovery(mode, root, attempt_id):
    process = await subprocess_fixture(mode, root, attempt_id)
    try:
        assert await asyncio.wait_for(process.wait(), 10) == 0, 'recovery subprocess failed'
    finally:
        if process.returncode is None:
            process.kill()
            await asyncio.wait_for(process.wait(), 2)
    name = 'wrong-scope-result.json' if mode == 'wrong-scope' else 'recovery-result.json'
    return json.loads((root / name).read_text())


async def wait_ready(controller, root):
    async with asyncio.timeout(8):
        while True:
            assert controller.returncode is None, 'controller exited before detached children were ready'
            try:
                for name in ('ownership.json', 'workspace/detached.json', 'workspace/started.json'):
                    json.loads((root / name).read_text())
                return
            except (FileNotFoundError, json.JSONDecodeError):
                pass
            await asyncio.sleep(.01)


async def wait_pidfds(pidfds, timeout=6):
    async with asyncio.timeout(timeout):
        while not all(select.select([fd], [], [], 0)[0] for fd in pidfds):
            await asyncio.sleep(.01)


@asynccontextmanager
async def running_controller(root):
    attempt_id = 'recovery-' + uuid.uuid4().hex
    controller = await subprocess_fixture('launch', root, attempt_id)
    record = None
    events_fd = watch = None
    pidfds, identities = [], []
    worker = NativeLocalWorker()
    try:
        await wait_ready(controller, root)
        record = json.loads((root / 'ownership.json').read_text())
        result = dict(record['operation']['result'])
        scope = result.pop('codex_provider_scope')
        identity = ProcessIdentity(**result)
        identities = [identity]
        assert capture_process_identity(identity.pid) == identity
        identities.extend(_children(identity))
        assert len(identities) >= 3
        # Capture real host PIDs, including the detached child's namespace PID;
        # do not mistake a /workspace marker's namespace PID for a host PID.
        detached = json.loads((root / 'workspace/detached.json').read_text())
        started = json.loads((root / 'workspace/started.json').read_text())
        assert detached['pid'] == detached['sid'] == detached['pgid'] == started['child']
        namespace_children = {detached['pid'], started['pid']}
        observed_namespace_children = set()
        for item in identities:
            status = Path(f'/proc/{item.pid}/status').read_text()
            nspid = next(line.split()[1:] for line in status.splitlines() if line.startswith('NSpid:'))
            if len(nspid) > 1:
                observed_namespace_children.add(int(nspid[-1]))
                if int(nspid[-1]) in namespace_children:
                    assert f"0::{scope['control_group']}" in Path(f'/proc/{item.pid}/cgroup').read_text().splitlines()
            assert capture_process_identity(item.pid) == item
            pidfds.append(os.pidfd_open(item.pid, 0))
            assert capture_process_identity(item.pid) == item
        assert namespace_children <= observed_namespace_children
        group = _safe_cgroup_path(scope['control_group'])
        assert group is not None
        events_fd = worker._open_cgroup_events(scope['control_group'])
        assert events_fd is not None
        observed = os.fstat(events_fd)
        assert (observed.st_dev, observed.st_ino) == (scope['device'], scope['inode'])
        assert b'populated 1' in os.pread(events_fd, 4096, 0)
        watch = await worker._create_cgroup_watch(events_fd, 30)
        assert watch is not None
        yield controller, record, identities, pidfds, worker, events_fd, watch
    finally:
        # Recovery must stand on its own. These retained observation handles are
        # never inherited by either subprocess and are used only by the parent.
        try:
            if controller.returncode is None:
                controller.kill()
                await asyncio.wait_for(controller.wait(), 2)
            if record is None and (root / 'ownership.json').exists():
                record = json.loads((root / 'ownership.json').read_text())
            if record is not None and not identities:
                saved_identity = dict(record['operation']['result'])
                saved_identity.pop('codex_provider_scope')
                identities = [ProcessIdentity(**saved_identity)]
            cleanup = [stop_identified_process(item, 0) for item in identities]
            if record is not None:
                attempt = record['attempt']
                evidence = record['operation']['result']['codex_provider_scope']
                cleanup.append(asyncio.wait_for(
                    stop_recovered_provider_scope(attempt['id'], attempt['generation'], evidence), 10))
            # Individually stop only previously captured identities from our tree.
            # A reused PID is never signalled; no process-name or group-wide fallback.
            # Attempt both paths even if one errors; the independent exit checks
            # below still fail if cleanup leaves an observed process running.
            await asyncio.gather(*cleanup, return_exceptions=True)
            if pidfds:
                await wait_pidfds(pidfds)
            if events_fd is not None and record is not None:
                await assert_scope_empty(worker, events_fd, watch, record['operation']['result']['codex_provider_scope'])
        finally:
            if watch is not None:
                watch.cancel()
                await asyncio.gather(watch, return_exceptions=True)
            for fd in pidfds:
                os.close(fd)
            if events_fd is not None:
                os.close(events_fd)


async def assert_scope_empty(worker, events_fd, watch, scope):
    assert await worker._finish_cgroup_watch(watch, events_fd, scope['control_group'], wait_seconds=6) == 'confirmed'


async def test_real_saved_live_scope_recovered_by_fresh_process(tmp_path):
    """Positive recovery coverage; explicitly not a controller-restart claim."""
    async with running_controller(tmp_path) as values:
        controller, record, identities, pidfds, worker, events_fd, watch = values
        attempt, operation = record['attempt'], record['operation']
        scope = operation['result']['codex_provider_scope']

        # Stop only our controller's execution, preserving the production jail.
        # Its Python finally blocks/watchers cannot assist the recovery process.
        controller.send_signal(signal.SIGSTOP)
        async with asyncio.timeout(2):
            while Path(f'/proc/{controller.pid}/stat').read_text().rpartition(')')[2].split()[0] != 'T':
                await asyncio.sleep(.01)
        wrong = await run_recovery('wrong-scope', tmp_path, attempt['id'])
        assert wrong == {'stop_confirmation': 'unconfirmed'}
        assert not any(select.select([fd], [], [], 0)[0] for fd in pidfds)
        assert all(capture_process_identity(item.pid) == item for item in identities)
        assert b'populated 1' in os.pread(events_fd, 4096, 0)
        # Pausing the controller must not pause the detached payload itself.
        ticks = set()
        async with asyncio.timeout(2):
            while len(ticks) < 2:
                try:
                    ticks.add(int((tmp_path / 'workspace/heartbeat.txt').read_text()))
                except ValueError:
                    pass
                await asyncio.sleep(.02)

        recovered = await run_recovery('recover', tmp_path, attempt['id'])
        assert recovered == {
            'stop_confirmation': 'confirmed',
            'resolutions': [{'id': operation['id'], 'state': 'confirmed'}],
        }
        await wait_pidfds(pidfds)
        await assert_scope_empty(worker, events_fd, watch, scope)


async def test_real_controller_exit_recovery_is_fail_closed(tmp_path):
    """Actual abrupt controller death loses live proof; absence is not success."""
    async with running_controller(tmp_path) as values:
        controller, record, identities, pidfds, worker, events_fd, watch = values
        attempt, operation = record['attempt'], record['operation']
        scope = operation['result']['codex_provider_scope']
        (tmp_path / 'crash-controller').write_text('exit without finally\n')
        assert await asyncio.wait_for(controller.wait(), 3) == CRASH_EXIT
        assert not (tmp_path / 'controller-result.json').exists()
        # Observe parent-death containment before launching recovery. Keeping
        # this independent proof cannot retroactively give it to the service.
        await wait_pidfds(pidfds)
        await assert_scope_empty(worker, events_fd, watch, scope)
        recovered = await run_recovery('recover', tmp_path, attempt['id'])
        assert recovered == {
            'stop_confirmation': 'unconfirmed',
            'resolutions': [{'id': operation['id'], 'state': 'unknown'}],
        }
