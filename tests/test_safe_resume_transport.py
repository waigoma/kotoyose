"""TaskHub safe resume fixture の実 HTTP / Postgres 境界を確認する。"""

from copy import deepcopy
import os

import pytest
from fastapi.testclient import TestClient


pytestmark = pytest.mark.skipif(
    not os.environ.get('HARNESS_SAFE_RESUME_TEST_DATABASE_URL'),
    reason='Safe resume transport requires an explicitly isolated Postgres DB',
)


def _resume_wire(request: dict) -> dict:
    """TaskHub の native execution envelope と同じ snake_case wire に変換する。"""
    execution = request['execution']
    requirements = execution['requirements']
    result = {
        'schema_version': request['schemaVersion'],
        'predecessor_snapshot_digest': request['predecessorSnapshotDigest'],
        'checkpoint_ref': request['checkpointRef'],
        'checkpoint_digest': request['checkpointDigest'],
        'execution': {
            'schema_version': execution['schemaVersion'],
            'kind': execution['kind'],
            'idempotency_key': execution['idempotencyKey'],
            'caller_run_ref': execution['callerRunRef'],
            'workspace_ref': execution['workspaceRef'],
            'execution_grant_ref': execution['executionGrantRef'],
            'budgets_ref': execution['budgetsRef'],
            'requirements': {
                'isolation': requirements['isolation'], 'capabilities': requirements['capabilities'],
            },
            'agent_definition_ref': execution['agentDefinitionRef'],
            'runtime_profile': execution['runtimeProfile'],
            'inputs': [{
                'kind': item['kind'], 'provenance': item['provenance'], 'content_ref': item['contentRef'],
            } for item in execution['inputs']],
            'tool_refs': execution['toolRefs'],
            'skill_refs': execution['skillRefs'],
            'mcp_refs': execution['mcpRefs'],
        },
    }
    if 'artifactSpecRef' in execution:
        result['execution']['artifact_spec_ref'] = execution['artifactSpecRef']
    if 'workerRequirements' in requirements:
        worker = requirements['workerRequirements']
        result['execution']['requirements']['worker_requirements'] = {
            'os': worker['os'], 'applications': worker['applications'], 'gpu': worker['gpu'],
            'workspace_locality': worker['workspaceLocality'], 'native': worker['native'],
        }
    return result


def test_safe_resume_fixture_admits_replays_and_conflicts_for_both_modes():
    from tests.fixtures.safe_resume_transport import app

    headers = {'Authorization': 'Bearer client-transport-fixture'}
    with TestClient(app) as client:
        capabilities = client.get('/v1/capabilities', headers=headers)
        assert capabilities.status_code == 200
        assert capabilities.json()['capabilities']['safe_resume']['status'] == 'supported'
        for mode in ('native', 'durable_state'):
            fixture = client.post('/safe-resume-fixture', params={'mode': mode})
            assert fixture.status_code == 200, fixture.text
            value = fixture.json()
            predecessor_id = value['predecessorAttemptId']
            request = value['request']
            before = client.get(f'/v1/attempts/{predecessor_id}', headers=headers)
            assert before.status_code == 200
            assert before.json()['stop_confirmation'] == 'confirmed'
            assert before.json()['side_effect_resolution'] == 'resolved'
            snapshot = client.get(f'/v1/attempts/{predecessor_id}/snapshot', headers=headers)
            assert snapshot.json()['snapshot_digest'] == request['predecessorSnapshotDigest']
            first = client.post(f'/v1/attempts/{predecessor_id}/resume', json=_resume_wire(request), headers=headers)
            assert first.status_code == 202, first.text
            receipt = first.json()
            assert receipt['resume_mode'] == mode
            assert client.post(
                f'/v1/attempts/{predecessor_id}/resume', json=_resume_wire(request), headers=headers,
            ).json() == receipt
            changed = deepcopy(request)
            changed['predecessorSnapshotDigest'] = '0' * 64 if request['predecessorSnapshotDigest'] != '0' * 64 else '1' * 64
            conflict = client.post(
                f'/v1/attempts/{predecessor_id}/resume', json=_resume_wire(changed), headers=headers,
            )
            assert conflict.status_code == 409
            assert conflict.json()['error']['code'] == 'request_conflict'
            assert client.get(f'/v1/attempts/{predecessor_id}', headers=headers).json() == before.json()
