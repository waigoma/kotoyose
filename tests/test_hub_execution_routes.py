"""Public router contract for the Hub and command entry points."""
import os
import asyncio
from unittest.mock import AsyncMock

import httpx
import pytest
from fastapi import FastAPI

from harness.routes.executions import router
from tests.fixtures.hub_execution import ScriptedRuntime, isolated_hub
from tests.test_hub_execution_runner import wait_snapshot
from tests.test_execution_contract import _agent_execution, _command_execution


@pytest.fixture
async def public_hub(tmp_path, monkeypatch):
    async with isolated_hub(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL'), tmp_path, monkeypatch, execute=True) as hub:
        hub.runtime = ScriptedRuntime("wait")
        hub.service.agent_executor.runtime = hub.runtime
        app = FastAPI()
        app.state.execution_service = hub.service
        app.include_router(router)
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url='http://test',
                                     headers={'Authorization': 'Bearer caller-a'}) as client:
            hub.client = client
            try:
                yield hub
            finally:
                for event in list(hub.service._cancels.values()):
                    event.set()
                if hub.service._tasks:
                    await asyncio.gather(*list(hub.service._tasks.values()), return_exceptions=True)


@pytest.mark.asyncio
async def test_agent_post_returns_hub_ack(public_hub, monkeypatch):
    hub = public_hub
    raw = hub.create_body(await hub.register_work())
    result = await hub.client.post('/v1/executions', json=raw)
    assert result.status_code == 202, result.text
    assert result.json()['schema_version'] == 'hub_execution_v1'
    capabilities = (await hub.client.get('/v1/capabilities')).json()['capabilities']
    assert capabilities['hub_execution_v1']['status'] == 'supported'
    assert all(name not in capabilities for name in ('agent_work_time_v1', 'provider_usage_limit_v1', 'native_resume_required_v1'))
    invalid = await hub.client.post('/v1/executions', json=raw, headers={'Authorization': 'Bearer invalid'})
    assert invalid.status_code == 403 and invalid.json()['error']['type'] == 'hub_execution_error'
    monkeypatch.setattr('harness.auth.API_KEY', None)
    unconfigured = FastAPI()
    unconfigured.include_router(router)
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=unconfigured), base_url='http://test') as client:
        response = await client.post('/v1/executions', json=raw)
        assert response.status_code == 501 and response.json()['error']['code'] == 'unsupported_capability'
        caps = (await client.get('/v1/capabilities')).json()['capabilities']
        assert caps['hub_execution_v1']['status'] == 'unsupported'


@pytest.mark.asyncio
async def test_old_agent_shape_is_rejected(public_hub):
    result = await public_hub.client.post('/v1/executions', json=_agent_execution())
    assert result.status_code == 422
    assert await public_hub.store.pool.fetchval('SELECT count(*) FROM harness.execution_attempts') == 0


@pytest.mark.asyncio
async def test_command_post_still_returns_attempt(public_hub):
    public_hub.service.dispatch = AsyncMock(return_value='attempt-1')
    result = await public_hub.client.post('/v1/executions', json=_command_execution())
    assert result.status_code == 202
    assert result.json() == {'schema_version': '1', 'attempt_id': 'attempt-1'}


@pytest.mark.asyncio
async def test_removed_routes_are_gone(public_hub):
    assert (await public_hub.client.post('/v1/attempts/id/resume', json={})).status_code in (404, 405)
    assert (await public_hub.client.get('/v1/attempts/id/limits')).status_code in (404, 405)


@pytest.mark.asyncio
async def test_hub_routes_require_original_principal(public_hub):
    hub = public_hub
    raw = hub.create_body(await hub.register_work())
    assert (await hub.client.post('/v1/executions', json=raw)).status_code == 202
    path = '/v1/executions/by-key/' + raw['execution']['idempotency_key']
    await asyncio.wait_for(hub.runtime.started.wait(), 3)
    before = await wait_snapshot(hub, raw['execution']['idempotency_key'], lambda value: value['state'] == 'running')
    headers = {'Authorization': 'Bearer caller-b'}
    result_body = {'client_key': 'x', 'generation': 1, 'activation_nonce': 'nonce', 'tool_ref': 'tool',
                   'arguments_digest': 'a' * 64, 'disposition': 'applied', 'result': {}}
    calls = [('GET', '', None), ('PUT', '/authorization', raw['execution']['initial_authorization']),
             ('POST', '/try-now', {'action_key': 'a', 'expected_revision': 1}),
             ('POST', '/client-connections', {'client_key': 'x', 'generation': 1}),
             ('GET', '/client-calls?client_key=x&generation=1', None),
             ('POST', '/client-calls/c/results', result_body),
             ('POST', '/client-calls/c/reconciliation', {**result_body, 'evidence_ref': 'evidence'})]
    for method, suffix, body in calls:
        result = await hub.client.request(method, path + suffix, json=body, headers=headers)
        assert result.status_code == 404, (suffix, result.text)
        assert result.json()['error']['current'] is None
    closed = await hub.client.post(path + '/cancel', json={'action_key': 'b', 'reason': 'owner_abort'}, headers=headers)
    assert closed.status_code == 200 and closed.json()['outcome'] == 'not_admitted'
    rows = await hub.store.pool.fetch('SELECT principal FROM harness.hub_execution_cancellations WHERE idempotency_key=$1', raw['execution']['idempotency_key'])
    assert [row['principal'] for row in rows] == ['caller-b']
    later = await hub.client.post('/v1/executions', json=raw, headers=headers)
    assert later.status_code == 409
    assert later.json()['error']['code'] == 'request_conflict' and later.json()['error']['current'] is None
    for method, suffix, body in calls:
        result = await hub.client.request(method, path + suffix, json=body, headers=headers)
        assert result.status_code == 404, (suffix, result.text)
        assert result.json()['error']['current'] is None
    after = (await hub.client.get(path)).json()
    assert after['state'] == 'running' and not after['cancel_requested'] and not after['admission_closed']
    assert after['execution_id'] == before['execution_id'] and after['activation'] == before['activation']
    assert len(hub.runtime.jobs) == 1
    result = await hub.client.get(path, headers={'Authorization': 'Bearer invalid'})
    assert result.status_code == 403
    assert result.json()['error']['type'] == 'hub_execution_error'
