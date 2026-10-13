"""Read-only, allowlisted observations for the opt-in synthetic host diagnostic.

Nothing here authorizes or upgrades a stop. Raw logs, argv, environment, request
bodies and credentials are never retained. This is not production instrumentation.
"""
import asyncio
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import time

from harness import native_codex
from harness.codex_provider_scope import CodexProviderScope
from harness.codex_process_stop import _children, _private_init
from harness.native_worker import NativeLocalWorker, _safe_cgroup_path
from harness.process_identity import capture_process_identity

COUNTERS = ('memory.current', 'memory.peak', 'memory.max', 'memory.events', 'memory.swap.max',
            'pids.current', 'pids.max', 'pids.events', 'cpu.max', 'cpu.stat', 'cgroup.events')
FLAGS = {'resource_eagain': 'resource temporarily unavailable', 'write_failed': 'failed to write file',
         'permission_denied': 'permission denied', 'read_only': 'read-only file system',
         'create_process': 'createprocess', 'missing_file': 'no such file', 'oom': 'out of memory'}


def failure_flags(value):
    # Inspection is ephemeral; only this fixed set of booleans crosses the boundary.
    text = str(value).lower()[:65536]
    return {key: phrase in text for key, phrase in FLAGS.items()}


def probe_projection(value):
    for match in re.finditer(r'\{[^{}\n]{1,512}\}', str(value)[:65536]):
        try:
            candidate = json.loads(match.group())
        except ValueError:
            continue
        if 'uid' not in candidate or 'gid' not in candidate:
            continue
        result = {key: candidate[key] for key in ('uid', 'gid', 'euid', 'egid', 'errno')
                  if type(candidate.get(key)) is int and 0 <= candidate[key] < 2**32}
        if candidate.get('write') == 'ok':
            result['write'] = 'ok'
        return result
    return None


def metadata(path):
    try:
        value = Path(path).stat()
        return {'device': value.st_dev, 'inode': value.st_ino, 'uid': value.st_uid,
                'gid': value.st_gid, 'mode': stat.S_IMODE(value.st_mode)}
    except OSError as exc:
        return {'errno': exc.errno}


def numbers(path):
    try:
        with Path(path).open() as stream:
            value = stream.read(2049)
        if len(value) > 2048 or not all(re.fullmatch(r'(?:[a-z_]+ )?(?:[0-9]+|max)(?: [0-9]+)?', line)
                                      for line in value.splitlines()):
            return {'format_rejected': True}
        return value.strip()
    except OSError as exc:
        return {'errno': exc.errno}


class Observation:
    def __init__(self, workspace):
        self.workspace = workspace
        self.scope = None
        self.identity = None
        self.held_fd = None
        self.events = []
        self.result = {}
        self.started = time.monotonic()

    def add(self, stage, **fields):
        if len(self.events) < 100:
            self.events.append({'stage': stage, 'elapsed_ms': round((time.monotonic() - self.started) * 1000), **fields})

    def safely(self, method, *args):
        try:
            return getattr(self, method)(*args)
        except Exception:
            self.add('observation_unavailable', observation=method)
            return None

    def sample(self, stage):
        fields = {}
        if self.held_fd is not None:
            try:
                info = os.fstat(self.held_fd)
                fields['held_events'] = {'device': info.st_dev, 'inode': info.st_ino,
                    'populated_zero': b'populated 0' in os.pread(self.held_fd, 2048, 0).splitlines()}
            except OSError as exc:
                fields['held_events'] = {'errno': exc.errno}
        if self.scope is not None and self.scope.cgroup:
            path = _safe_cgroup_path(self.scope.cgroup)
            if path is not None:
                current = metadata(path / 'cgroup.events')
                fields['current_events'] = current
                fields['counters'] = {name: numbers(path / name) for name in COUNTERS}
                fields['counter_identity_matches'] = (self.held_fd is not None and 'device' in current
                    and (current['device'], current['inode']) == (os.fstat(self.held_fd).st_dev, os.fstat(self.held_fd).st_ino))
        self.add(stage, **fields)

    def attach(self, scope, pid):
        self.scope = scope
        self.identity = capture_process_identity(pid)
        self.held_fd = os.dup(scope.events_fd)
        self.add('owned_scope', scope=scope.identity(), provider={'pid': self.identity.pid,
                 'start_ticks': self.identity.start_ticks, 'uid': self.identity.uid}, workspace=metadata(self.workspace))
        self.tree('startup_tree')
        self.sample('after_capture')

    def tree(self, stage):
        try:
            children = _children(self.identity)
            init = _private_init(children)
            rows = []
            for identity in [self.identity, *children][:64]:
                proc = Path(f'/proc/{identity.pid}')
                row = {'pid': identity.pid, 'start_ticks': identity.start_ticks, 'uid': identity.uid}
                try:
                    status = (proc / 'status').read_text()
                    row['status'] = {key: [int(v) for v in line.split(':', 1)[1].split()]
                                     for line in status.splitlines() for key in ('Uid', 'Gid', 'Threads', 'NSpid')
                                     if line.startswith(key + ':')}
                    row['namespaces'] = {name: (proc / 'ns' / name).stat().st_ino for name in ('pid', 'mnt', 'user', 'net')}
                    row['in_owned_cgroup'] = f'0::{self.scope.cgroup}' in (proc / 'cgroup').read_text().splitlines()
                except OSError as exc:
                    row['errno'] = exc.errno
                rows.append(row)
            fields = {'processes': rows, 'truncated': len(children) >= 64}
            if init is not None:
                fields['jail_workspace'] = metadata(f'/proc/{init.pid}/root/workspace')
                mounts = []
                for line in Path(f'/proc/{init.pid}/mountinfo').read_text().splitlines():
                    parts = line.split()
                    if len(parts) > 7 and parts[4] in ('/', '/workspace', '/tmp', '/home'):
                        mounts.append({'target': parts[4], 'options': parts[5].split(','), 'fs': parts[parts.index('-') + 1]})
                fields['jail_mounts'] = mounts
            self.add(stage, **fields)
        except (OSError, RuntimeError, ValueError, StopIteration) as exc:
            self.add(stage, error_type=type(exc).__name__)

    def install(self, monkeypatch):
        original_capture, original_stop = CodexProviderScope.capture, CodexProviderScope.stop
        original_control = NativeLocalWorker._control
        original_finish = NativeLocalWorker._finish_cgroup_watch
        original_pid_stop, original_read = native_codex.stop_codex_process, native_codex._Protocol.read
        original_close = native_codex.CodexEgress.close
        observation = self

        async def capture(scope, pid):
            await original_capture(scope, pid)
            observation.safely('attach', scope, pid)

        async def stop(scope, grace):
            observation.safely('sample', 'before_scope_stop')
            try:
                result = await original_stop(scope, grace)
                observation.add('scope_stop_result', result=result)
                return result
            finally:
                observation.safely('sample', 'after_scope_stop')

        async def control(worker, *arguments):
            result = await original_control(worker, *arguments)
            if observation.scope is not None and worker is observation.scope.worker:
                observation.add('systemd_control', action=arguments[0],
                    signal=next((v.split('=', 1)[1] for v in arguments if v.startswith('--signal=')), None),
                    returncode=None if result is None else result[0],
                    terminal_words=[] if result is None else [word for word in ('inactive', 'dead', 'not-found', 'failed')
                                                              if word.encode() in result[1]])
            return result

        async def finish(worker, *args, **kwargs):
            result = await original_finish(worker, *args, **kwargs)
            if observation.scope is not None and worker is observation.scope.worker:
                observation.add('retained_watch_result', result=result)
            return result

        async def pid_stop(*args, **kwargs):
            observation.safely('sample', 'before_pid_stop')
            result = await original_pid_stop(*args, **kwargs)
            observation.add('pid_stop_result', result=result)
            return result

        async def read(protocol):
            value = await original_read(protocol)
            item = value.get('params', {}).get('item', {})
            if value.get('method') in ('item/started', 'item/completed') and item.get('type') in ('commandExecution', 'fileChange'):
                observation.add('builtin_event', method=value['method'], type=item['type'],
                                status=item.get('status'), exit_code=item.get('exitCode'), flags=failure_flags(item))
                observation.safely('sample', 'builtin_boundary')
            return value

        async def close(egress, grace):
            result = await original_close(egress, grace)
            observation.add('broker_close_result', result=result)
            return result

        monkeypatch.setattr(CodexProviderScope, 'capture', capture)
        monkeypatch.setattr(CodexProviderScope, 'stop', stop)
        monkeypatch.setattr(NativeLocalWorker, '_control', control)
        monkeypatch.setattr(NativeLocalWorker, '_finish_cgroup_watch', finish)
        monkeypatch.setattr(native_codex, 'stop_codex_process', pid_stop)
        monkeypatch.setattr(native_codex._Protocol, 'read', read)
        monkeypatch.setattr(native_codex.CodexEgress, 'close', close)

    def finish(self):
        self.safely('sample', 'final_held_events')
        if self.held_fd is not None:
            try:
                os.close(self.held_fd)
            except OSError:
                self.add('observation_unavailable', observation='close_held_fd')
            self.held_fd = None
        return {'result': self.result, 'events': self.events}


# The same synthetic probe is used by the outer-jail control and SDK shell.
# No environment or credentials are read, and every write is below /workspace.
WRITE_PROBE = '''import json, os, pathlib
r = {"uid": os.getuid(), "gid": os.getgid(), "euid": os.geteuid(), "egid": os.getegid()}
try:
    p = pathlib.Path("/workspace/PROBE_NAME.txt")
    fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    os.write(fd, b"synthetic-only\\n"); os.close(fd)
    r["write"] = "ok"
except OSError as e:
    r["errno"] = e.errno
print(json.dumps(r), flush=True)
'''


def artifact_digest(path):
    with Path(path).open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()
