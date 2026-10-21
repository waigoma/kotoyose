"""短命な実 cgroup の削除を、保持 FD の kernel 通知だけで観測する。"""

import asyncio
import errno
import os
import select
import threading
import uuid

import pytest

from harness import native_worker
from harness.native_worker import NativeLocalWorker


@pytest.mark.skipif(os.environ.get('HARNESS_NATIVE_WORKER_TESTS') != '1', reason='owned user-systemd fixture requires opt-in')
async def test_retained_live_fd_proves_removal_after_zero_read_window(monkeypatch):
    worker = NativeLocalWorker()
    unit = 'ahs-native-deactivation-' + uuid.uuid4().hex + '.scope'
    process = await asyncio.create_subprocess_exec(
        'systemd-run', '--user', '--scope', '--quiet', '--unit=' + unit, '--',
        '/usr/bin/python3', '-I', '-c', 'import signal,sys;signal.alarm(5);sys.stdin.buffer.read()',
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
    )
    fd = watch = None
    initial_read = threading.Event()
    removed = threading.Event()
    original_pread = os.pread
    reads = []

    def delayed_read(number, size, offset):
        # 実 FD の読取を遅延するだけで、bytes/errno/kernel 通知は合成しない。
        if reads:
            assert removed.wait(3), 'fixture removal did not settle'
        data = original_pread(number, size, offset)
        reads.append(data)
        initial_read.set()
        return data

    try:
        group = await worker._capture_cgroup_until_active(unit)
        assert group is not None
        fd = worker._open_cgroup_events(group)
        assert fd is not None
        identity = (os.fstat(fd).st_dev, os.fstat(fd).st_ino)
        monkeypatch.setattr(native_worker.os, 'pread', delayed_read)
        watch = await worker._create_cgroup_watch(fd, 5)
        assert watch is not None
        assert await asyncio.to_thread(initial_read.wait, 1)
        assert b'populated 1' in reads[0]
        process.stdin.close()
        await asyncio.wait_for(process.wait(), 3)
        async with asyncio.timeout(2):
            while True:
                try:
                    original_pread(fd, 4096, 0)
                except OSError as exc:
                    assert exc.errno == errno.ENODEV
                    break
                await asyncio.sleep(.01)
        assert (os.fstat(fd).st_dev, os.fstat(fd).st_ino) == identity
        poller = select.poll()
        poller.register(fd, select.POLLPRI | select.POLLERR | select.POLLHUP)
        assert any(number == fd and mask & (select.POLLPRI | select.POLLERR)
                   == (select.POLLPRI | select.POLLERR) and not mask & select.POLLNVAL
                   for number, mask in poller.poll(0))
        removed.set()
        assert await asyncio.wait_for(asyncio.shield(watch), 2) is True
    finally:
        removed.set()
        if process.stdin is not None:
            process.stdin.close()
        if process.returncode is None:
            await worker._control('kill', '--kill-whom=all', '--signal=KILL', unit)
            await asyncio.wait_for(process.wait(), 5)
        if watch is not None:
            if not watch.done():
                watch.cancel()
            await asyncio.gather(watch, return_exceptions=True)
        if fd is not None:
            os.close(fd)
