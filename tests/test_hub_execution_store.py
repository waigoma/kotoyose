import asyncio
import copy
import os
from datetime import datetime, timedelta, timezone
from uuid import UUID, uuid4

import asyncpg
import pytest

from harness.hub_execution_digest import hub_utc, hub_work_digest
from tests.fixtures.hub_execution import isolated_hub


@pytest.fixture
async def hub(tmp_path, monkeypatch):
    async with isolated_hub(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL'), tmp_path, monkeypatch) as harness:
        yield harness


def redigest(raw):
    body = raw['execution']
    body['work_digest'] = hub_work_digest(raw)
    body['initial_authorization']['work_digest'] = body['work_digest']


@pytest.mark.asyncio
async def test_create_is_idempotent_under_race(hub):
    raw = hub.create_body(await hub.register_work())
    responses = await asyncio.gather(*(hub.client.post('/v1/executions', json=raw) for _ in range(4)))
    assert [x.status_code for x in responses] == [202] * 4, [x.text for x in responses]
    assert all(x.json() == responses[0].json() for x in responses)
    for table, count in [('hub_executions', 1), ('hub_execution_activations', 1), ('hub_execution_charge_units', 1),
                         ('hub_execution_authorizations', 1), ('execution_attempts', 0)]:
        assert await hub.store.pool.fetchval(f'SELECT count(*) FROM harness.{table}') == count
    plan = await hub.store.pool.fetchval('SELECT pinned_plan FROM harness.hub_executions')
    assert raw['execution']['work']['resource_refs'][0] in plan


@pytest.mark.asyncio
async def test_same_key_with_other_body_conflicts(hub):
    raw = hub.create_body(await hub.register_work())
    assert (await hub.client.post('/v1/executions', json=raw)).status_code == 202
    other = copy.deepcopy(raw)
    other['execution']['initial_authorization']['activation_nonce'] = 'another'
    result = await hub.client.post('/v1/executions', json=other)
    assert result.status_code == 409 and result.json()['error']['current']['idempotency_key'] == raw['execution']['idempotency_key']
    key = str(uuid4())
    await hub.hub.store.close_key('caller-a', key, {'action_key': 'cancel', 'reason': 'owner_abort'}, datetime.now(timezone.utc))
    other = copy.deepcopy(raw)
    other['execution']['idempotency_key'] = key
    result = await hub.client.post('/v1/executions', json=other)
    assert result.status_code == 409 and result.json()['error']['current'] is None
    for i in range(2):
        successor = copy.deepcopy(raw)
        successor['execution']['idempotency_key'] = str(uuid4())
        successor['execution']['predecessor'] = {'idempotency_key': 'prior', 'execution_id': 'prior-id', 'relation': 'rerun'}
        redigest(successor)
        response = await hub.client.post('/v1/executions', json=successor)
        assert response.status_code == (202 if i == 0 else 409), response.text


@pytest.mark.asyncio
async def test_create_validates_before_storing(hub):
    refs = await hub.register_work()
    raw = hub.create_body(refs)
    variants = []
    other = copy.deepcopy(raw); other['execution']['work']['policy_ref'] = 'other'; redigest(other); variants.append((other, 403, 'permission_denied'))
    other = copy.deepcopy(raw); other['execution']['work']['resource_refs'] = ['outside']; redigest(other); variants.append((other, 403, 'permission_denied'))
    other = copy.deepcopy(raw); other['execution']['work']['resource_refs'] = []; redigest(other); variants.append((other, 422, 'invalid_request'))
    other = copy.deepcopy(raw); other['execution']['idempotency_key'] = 'a/b'; variants.append((other, 422, 'invalid_request'))
    other = copy.deepcopy(raw); other['execution']['work_digest'] = '0' * 64; variants.append((other, 422, 'invalid_request'))
    other = copy.deepcopy(raw); other['execution']['work']['requirements']['capabilities'] = ['missing']; redigest(other); variants.append((other, 501, 'unsupported_capability'))
    other = copy.deepcopy(raw); other['execution']['work']['workspace_ref'] = refs['workspace'].rsplit(':', 1)[0] + ':999'; redigest(other); variants.append((other, 409, 'request_conflict'))
    for value, status, code in variants:
        response = await hub.client.post('/v1/executions', json=value)
        assert response.status_code == status and response.json()['error']['code'] == code, response.text
    assert await hub.store.pool.fetchval('SELECT count(*) FROM harness.hub_executions') == 0
    now = datetime.now(timezone.utc) - timedelta(minutes=2)
    raw['execution']['initial_authorization'].update(issued_at=hub_utc(now), not_before=hub_utc(now), expires_at=hub_utc(now + timedelta(seconds=30)))
    response = await hub.client.post('/v1/executions', json=raw)
    assert response.status_code == 202, response.text
    snapshot = (await hub.client.get('/v1/executions/by-key/' + raw['execution']['idempotency_key'])).json()
    assert snapshot['state'] == 'queued' and snapshot['activation']['authority_required'] is True and snapshot['workspace_ref'] is None


@pytest.mark.asyncio
async def test_receipts_page_by_cursor(hub):
    raw = hub.create_body(await hub.register_work())
    result = await hub.client.post('/v1/executions', json=raw)
    assert result.status_code == 202, result.text
    eid = UUID(result.json()['execution_id'])
    receipt = {'charge_ref': None, 'reservation_ref': None, 'allocation_units': None, 'activation_nonces': [],
               'outcome': 'not_started_closed', 'units': '0', 'active_ms': 0, 'turns': 0, 'output_bytes': 0,
               'execution_confirmed': False, 'stop_confirmation': 'confirmed', 'side_effect_resolution': 'resolved',
               'finished_at': hub_utc(datetime.now(timezone.utc))}
    async with hub.store.pool.acquire() as conn, conn.transaction():
        for i in range(101):
            await hub.hub.store.append_receipt(conn, eid, i + 1, receipt)
    key = raw['execution']['idempotency_key']
    first = (await hub.client.get('/v1/executions/by-key/' + key)).json()
    second = (await hub.client.get('/v1/executions/by-key/' + key, params={'after_receipt': 100})).json()
    assert len(first['receipts']) == 100 and first['next_receipt_cursor'] == 100 and first['final_receipt_cursor'] == 101
    assert len(second['receipts']) == 1 and second['next_receipt_cursor'] == 101
    assert (await hub.client_b.get('/v1/executions/by-key/' + key)).status_code == 404
    assert (await hub.client.get('/v1/executions/by-key/' + key, params={'after_receipt': -1})).json()['error']['code'] == 'invalid_request'
    for part in ('receipts', 'next_receipt_cursor'):
        first.pop(part); second.pop(part)
    assert first == second
    from tests.test_execution_store import _admit_ready
    artifact_root = hub.root / 'artifact-fixture'
    artifact_root.mkdir()
    _, _, attempt_request, attempt_plan = await _admit_ready(hub.store, artifact_root)
    attempt, _ = await hub.store.admit('caller-a', attempt_request, attempt_plan, 1)
    await hub.store.finish(attempt['id'], 'succeeded', 'done', 'confirmed', 0, {'result': b'answer'})
    await hub.store.pool.execute("UPDATE harness.hub_execution_activations SET attempt_id=$2,state='ended',launch='started',measurement='complete',turns=1,output_bytes=6 WHERE execution_id=$1", eid, attempt['id'])
    snapshot = (await hub.client.get('/v1/executions/by-key/' + key)).json()
    assert snapshot['artifacts'][0]['name'] == 'result' and snapshot['artifacts'][0]['size'] == 6
    for command in ('UPDATE harness.hub_execution_receipts SET digest=digest', 'DELETE FROM harness.hub_execution_receipts'):
        with pytest.raises(asyncpg.RaiseError):
            await hub.store.pool.execute(command)


@pytest.mark.asyncio
async def test_input_pin_is_atomic_and_replay_does_not_increment(hub):
    from harness.hub_execution_contract import HubExecutionError
    from harness.hub_execution_digest import hub_request_digest

    refs = await hub.register_work()
    raw = hub.create_body(refs)
    ref = 'artifact:input:pin-test'
    raw['execution']['work']['inputs'][0]['content_ref'] = ref
    redigest(raw)
    workspace = await hub.store.workspace('caller-a', refs['workspace'])
    plan = {'workspace_id': workspace['id'], 'generation': workspace['generation']}
    args = {'request_digest': hub_request_digest(raw), 'work_digest': raw['execution']['work_digest'],
            'pinned_plan': plan, 'now': datetime.now(timezone.utc)}
    with pytest.raises(HubExecutionError):
        await hub.hub.store.create('caller-a', raw, **args)
    assert await hub.store.pool.fetchval('SELECT count(*) FROM harness.hub_executions') == 0
    await hub.store.pool.execute('''INSERT INTO harness.execution_input_artifacts
        (ref,principal,digest,content,media_type,byte_size,expires_at,state)
        VALUES($1,'caller-a',$2,$3,'image/png',3,$4,'active')''',
        ref, 'a' * 64, b'png', datetime.now(timezone.utc) + timedelta(minutes=1))
    first, created = await hub.hub.store.create('caller-a', raw, **args)
    again, replay_created = await hub.hub.store.create('caller-a', raw, **args)
    assert created and not replay_created and first['id'] == again['id']
    assert await hub.store.pool.fetchval('SELECT pin_count FROM harness.execution_input_artifacts WHERE ref=$1', ref) == 1
    assert await hub.store.pool.fetchval('SELECT count(*) FROM harness.hub_execution_input_pins') == 1
