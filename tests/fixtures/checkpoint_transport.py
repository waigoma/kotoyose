"""TaskHub の checkpoint adapter と実 AHS / Postgres / filesystem をつなぐ fixture。"""

import hashlib
from pathlib import Path
from uuid import uuid4

from tests.fixtures.client_tool_transport import app
from tests.test_execution_agent import _resources


@app.post('/checkpoint-fixture')
async def checkpoint_fixture():
    """provider を起動せず、保存可能な通常ファイルを持つ停止済み Attempt を用意する。"""
    service = app.state.execution_service
    root = app.state.fixture_root / str(uuid4())
    request, _, _ = await _resources(service, service.config.callers['caller-a'], root, tool_refs=[])
    snapshot = await service.admission.resolve('caller-a', service.config.callers['caller-a'], request)
    content = b'checkpoint transport\n'
    (Path(snapshot['workspace_path']) / 'report.txt').write_bytes(content)
    attempt, _ = await service.store.admit('caller-a', request.model_dump(mode='json'), snapshot, 20)
    await service.store.finish(attempt['id'], 'succeeded', 'fixture', 'confirmed', 0, {})
    observed = await service.describe('caller-a', attempt['id'])
    return {'capture': {'schemaVersion': '1', 'requestId': str(uuid4()), 'workspaceRef': observed['workspace_ref'],
                        'sourceAttemptId': attempt['id'], 'sourceRevision': None,
                        'files': [{'path': 'report.txt', 'digest': hashlib.sha256(content).hexdigest(), 'size': len(content), 'mode': '0644', 'origin': 'generated'}]},
            'restorePath': str(app.state.fixture_root / ('restored-' + str(uuid4())))}


@app.get('/checkpoint-observation')
async def checkpoint_observation(workspace_ref: str):
    """登録された fixture workspace の回復 bytes だけを検査する。"""
    row = await app.state.execution_service.store.workspace('caller-a', workspace_ref)
    path = Path(row['path'])
    if not path.is_relative_to(app.state.fixture_root):
        raise ValueError('Fixture path is outside its root')
    return {'content': (path / 'report.txt').read_text(), 'generation': row['generation'], 'writer': row['writer_attempt']}
