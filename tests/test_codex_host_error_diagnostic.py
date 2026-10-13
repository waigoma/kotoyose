"""One synthetic SDK diagnostic; collection PASS is not a correctness pass."""
import asyncio
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shlex
import uuid
from unittest.mock import AsyncMock

import pytest

from harness import native_codex
from harness.codex_rootfs import validate_rootfs
from tests import codex_fake_api
from tests.codex_subscription_fixture import subscription_job
from tests.test_codex_host_coding import job
from tests.test_codex_host_conformance import builtin_response


def projected_path(value):
    if not isinstance(value, str):
        return None
    path = PurePosixPath(value)
    if (len(value) <= 128 and '..' not in path.parts and path.is_absolute()
            and any(path == PurePosixPath(root) or PurePosixPath(root) in path.parents for root in ('/workspace', '/runtime', '/tmp'))):
        return value
    return '<unlisted-path>'


def thread_projection(result):
    sandbox = result.get('sandbox')
    selected = {}
    if isinstance(sandbox, dict):
        for key in ('type', 'networkAccess', 'excludeTmpdirEnvVar', 'excludeSlashTmp'):
            value = sandbox.get(key)
            if type(value) is bool or value in ('readOnly', 'workspaceWrite', 'dangerFullAccess', 'externalSandbox'):
                selected[key] = value
        if isinstance(sandbox.get('writableRoots'), list):
            selected['writableRoots'] = [projected_path(v) for v in sandbox['writableRoots'][:8]]
    policy = result.get('approvalPolicy')
    roots = result.get('runtimeWorkspaceRoots')
    return {'cwd': projected_path(result.get('cwd')), 'runtimeWorkspaceRoots':
            [projected_path(v) for v in roots[:8]] if isinstance(roots, list) else None,
            'runtimeWorkspaceRootsPresent': 'runtimeWorkspaceRoots' in result,
            'sandbox': selected, 'approvalPolicy': policy if policy in ('never', 'on-request', 'untrusted', 'on-failure') else '<unlisted-policy>'}


def error_projection(value, broker):
    if isinstance(value, list):
        value = '\n'.join(p['text'] for p in value[:4] if isinstance(p, dict) and p.get('type') == 'input_text'
                          and isinstance(p.get('text'), str))
    if not isinstance(value, str) or broker is None:
        return {'detail': '<error-detail-unavailable>', 'detail_truncated': False}
    # The existing broker owns masking; this diagnostic never reads credentials.
    try:
        raw = value.encode()
        text = broker.redact(raw[:65536]).decode(errors='replace')
    except Exception:
        return {'detail': '<error-detail-unavailable>', 'detail_truncated': False}
    text = re.sub(r'''(?<![A-Za-z0-9])/(?:[^\s:;,\)\]\<>"']+)''',
                  lambda match: projected_path(match.group()), text)
    encoded = text.encode()
    return {'detail': encoded[:2048].decode(errors='ignore'),
            'detail_truncated': len(raw) > 65536 or len(encoded) > 2048}


def render_report(report):
    encoded = json.dumps(report, ensure_ascii=False, indent=2) + '\n'
    while len(encoded.encode()) > 8192:
        longest = max(report['tool_results'], key=lambda item: len(item['detail']), default=None)
        if longest is None or not longest['detail']:
            raise ValueError('bounded_diagnostic_projection_exceeded')
        longest['detail'] = longest['detail'][:len(longest['detail']) // 2]
        longest['detail_truncated'] = True
        report['detail_truncated'] = True
        encoded = json.dumps(report, ensure_ascii=False, indent=2) + '\n'
    return encoded


def digest(path):
    with Path(path).open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def install_observation_hooks(monkeypatch, report, brokers):
    original_init = native_codex.CodexEgress.__init__
    original_request = native_codex._Protocol.request

    def init(broker, *args, **kwargs):
        original_init(broker, *args, **kwargs)
        brokers.append(broker)

    async def request(protocol, method, params):
        result = await original_request(protocol, method, params)
        if method == 'thread/start':
            try:
                report['thread'] = thread_projection(result)
            except Exception:
                report['thread'] = {'observation': 'unavailable'}
        return result

    monkeypatch.setattr(native_codex.CodexEgress, '__init__', init)
    monkeypatch.setattr(native_codex._Protocol, 'request', request)


async def test_collect_one_sdk_error_diagnostic(tmp_path, monkeypatch):
    # Only these explicit non-secret test controls are read, never the environment as a whole.
    names = ('HARNESS_CODEX_HOST_ERROR_DIAGNOSTICS', 'HARNESS_CODEX_CONFORMANCE_BINARY',
             'HARNESS_CODEX_HOST_ROOTFS', 'HARNESS_CODEX_HOST_ROOTFS_DIGEST')
    settings = {name: os.environ.get(name) for name in names}
    if settings[names[0]] != '1' or not all(settings.values()):
        pytest.skip('Explicit one-case synthetic host diagnostic and pinned CLI/rootfs required')
    binary = Path(settings[names[1]])
    rootfs = validate_rootfs(Path(settings[names[2]]), settings[names[3]], coding=True)
    report = {'meaning': 'diagnostic_collection_only', 'cli_sha256': digest(binary),
              'rootfs_digest': settings[names[3]], 'helper_sha256': digest(rootfs / 'runtime/codex-resources/bwrap'),
              'budget': {'memory_bytes': 1024 * 1024 * 1024, 'pids_limit': 256, 'cpus': 1, 'hard_seconds': 20},
              'thread': None, 'tool_results': [], 'helper_stderr': 'not separately exposed; retain actual tool result below'}
    brokers = []
    install_observation_hooks(monkeypatch, report, brokers)
    probe = "import pathlib; pathlib.Path('/workspace/shell.txt').write_text('synthetic-only')"
    calls = [('apply_patch', '*** Begin Patch\n*** Add File: marker.txt\n+synthetic-only\n*** End Patch\n'),
             ('exec_command', {'cmd': '/usr/bin/python3 -I -S -c ' + shlex.quote(probe), 'workdir': '/workspace',
                               'shell': '/bin/bash', 'login': False, 'yield_time_ms': 1000, 'max_output_tokens': 1024})]
    monkeypatch.setattr(codex_fake_api, 'response', lambda index, tool, **kwargs: builtin_response(index, calls))
    current = job(tmp_path, cli_binary=binary, codex_rootfs=rootfs, codex_rootfs_digest=settings[names[3]],
                  attempt_id='error-diag-' + uuid.uuid4().hex[:12], timeout_seconds=20, grace_seconds=1, max_turns=8,
                  memory_bytes=1024 * 1024 * 1024, pids_limit=256, cpus=1, **subscription_job(tmp_path))
    requests = []
    try:
        async with codex_fake_api.fake_api(monkeypatch, tool=True) as requests:
            result = await native_codex.NativeCodexWorker().execute(current, asyncio.Event(),
                AsyncMock(side_effect=AssertionError('must not dispatch Docker')), on_process_started=AsyncMock())
            report['result'] = {'status': result.status, 'reason': result.reason, 'stop_confirmation': result.stop_confirmation}
    except Exception as exc:
        report['result'] = {'exception_type': type(exc).__name__}
    finally:
        outputs = {}
        for _, body in requests:
            for item in body.get('input', []):
                if item.get('type') in ('function_call_output', 'custom_tool_call_output') and item.get('call_id') in ('call-1', 'call-2'):
                    outputs[item['call_id']] = item.get('output')
        broker = brokers[0] if brokers else None
        report['tool_results'] = [{'tool': 'apply_patch' if key == 'call-1' else 'exec_command',
                                  **error_projection(value, broker)} for key, value in sorted(outputs.items())]
        report['writes'] = {name: (current.workspace / name).is_file() for name in ('marker.txt', 'shell.txt')}
        report['request_count'] = len(requests)
        destination = tmp_path / 'host-sdk-error-diagnostic.json'
        destination.write_text(render_report(report))
        print(f'DIAGNOSTIC_EVIDENCE_ONLY: {destination}')


def test_thread_projection_excludes_unlisted_paths_and_payloads():
    result = thread_projection({'cwd': '/workspace', 'runtimeWorkspaceRoots': ['/workspace', '/private/secret'],
        'approvalPolicy': 'never', 'sandbox': {'type': 'workspaceWrite', 'writableRoots': ['/workspace'],
        'networkAccess': False, 'private': 'must not retain'}, 'instructions': 'must not retain'})
    assert result['cwd'] == '/workspace' and result['sandbox']['networkAccess'] is False
    assert result['runtimeWorkspaceRoots'] == ['/workspace', '<unlisted-path>']
    assert 'must not retain' not in json.dumps(result)


def test_error_projection_uses_broker_and_retains_failure_detail():
    class Broker:
        def redact(self, value):
            return value.replace(b'synthetic-secret', b'[redacted]')
    result = error_projection('bwrap: /runtime/codex-resources/bwrap: errno 13; synthetic-secret /private/secret', Broker())
    assert 'errno 13' in result['detail'] and '/runtime/codex-resources/bwrap' in result['detail']
    assert 'synthetic-secret' not in result['detail'] and '/private/secret' not in result['detail']
    assert result['detail_truncated'] is False
    long = error_projection('x' * 9000, Broker())
    assert len(long['detail'].encode()) <= 2048 and long['detail_truncated'] is True


def test_compact_report_is_bounded():
    report = {'tool_results': [{'detail': '\x00' * 2048}, {'detail': 'x' * 2048}]}
    assert len(render_report(report).encode()) <= 8192


async def test_response_observer_preserves_result_and_exception(monkeypatch):
    report = {}
    response = {'cwd': '/workspace', 'sandbox': {'type': 'workspaceWrite'}}
    failure = ValueError('original error')
    original = AsyncMock(side_effect=[response, failure])
    monkeypatch.setattr(native_codex._Protocol, 'request', original)
    install_observation_hooks(monkeypatch, report, [])
    assert await native_codex._Protocol.request(object(), 'thread/start', {}) is response
    assert report['thread']['runtimeWorkspaceRoots'] is None
    assert report['thread']['runtimeWorkspaceRootsPresent'] is False
    with pytest.raises(ValueError) as raised:
        await native_codex._Protocol.request(object(), 'thread/start', {})
    assert raised.value is failure
