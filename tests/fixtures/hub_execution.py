"""Isolated PostgreSQL and non-executing HTTP app for Hub boundary tests."""
import copy
import json
from contextlib import asynccontextmanager
from datetime import datetime, timedelta, timezone
from pathlib import Path
from urllib.parse import urlparse
from uuid import uuid4

import asyncpg
import httpx
from fastapi import Depends, FastAPI

from harness.execution_http import authorize_execution
from harness.execution_resources import NativeExecutionConfig
from harness.execution_service import ExecutionService
from harness.execution_store import ExecutionStore
from harness.hub_execution_digest import hub_utc, hub_work_digest
from harness.routes.hub_executions import HubExecutionRoute, hub_create, router
from tests.test_execution_agent import _config, _NoopWorker, _resources


class HubHarness:
    def __init__(self, store, service, app, client, client_b, root):
        self.store, self.service, self.hub, self.app = store, service, service.hub, app
        self.client, self.client_b, self.root = client, client_b, root

    async def register_work(self, **overrides):
        request, workspace, refs = await _resources(self.service, self.service.config.callers['caller-a'],
            self.root / str(uuid4()), **overrides)
        return {'request': request, 'workspace': workspace, **refs}

    def create_body(self, refs, **overrides):
        fixture = json.loads((Path(__file__).parent / 'hub_execution_v1.json').read_text())
        raw = copy.deepcopy(fixture['creates'][0]['value'])
        body, request = raw['execution'], refs['request']
        body.update(idempotency_key=str(uuid4()), caller_run_ref=request.caller_run_ref)
        body['work'].update(workspace_ref=refs['workspace'], agent_definition_ref=refs['definition'],
            policy_ref='policy-agent', scope_grant_ref=refs['grant'], resource_refs=[refs['budget']],
            model=None, runtime_profile=request.runtime_profile, required_authentication_mode=None,
            expected_authentication_binding_digest=None, required_provider=None, required_billing_mode=None,
            inputs=[{'kind': x.kind, 'provenance': x.provenance, 'content_ref': x.content_ref,
                     'expected_revocation_epoch': x.expected_revocation_epoch} for x in request.inputs],
            tool_refs=request.tool_refs, requirements=request.requirements.model_dump(mode='json'))
        body['time'] = {'run_hard_ms': 10000, 'grace_ms': 1000}
        body.update(overrides)
        body['work_digest'] = hub_work_digest(raw)
        body['initial_authorization'] = self.allow(raw)
        return raw

    def allow(self, create_or_snapshot, **overrides):
        body = create_or_snapshot.get('execution', create_or_snapshot)
        now = datetime.now(timezone.utc)
        result = {'decision': 'allow', 'revision': 1, 'activation_nonce': str(uuid4()),
            'work_digest': body['work_digest'], 'caller_run_ref': body['caller_run_ref'],
            'issued_at': hub_utc(now), 'not_before': hub_utc(now - timedelta(seconds=1)),
            'expires_at': hub_utc(now + timedelta(seconds=50)), 'allowed_active_ms': 10000,
            'stop_limit': 'run_seconds', 'charge': {'charge_ref': 'charge:' + str(uuid4()),
            'reservation_ref': 'reservation:' + str(uuid4()), 'allocation_units': '1.250000000001'},
            'authority_ceiling_at': None, 'approval': None, 'settled_receipt_cursor': 0}
        result.update(overrides)
        return result

    def deny(self, create_or_snapshot, reason, **overrides):
        body = create_or_snapshot.get('execution', create_or_snapshot)
        result = {'decision': 'deny', 'revision': 2, 'activation_nonce': body.get('activation', {}).get('nonce', 'nonce'),
                  'work_digest': body['work_digest'], 'caller_run_ref': body['caller_run_ref'], 'reason': reason,
                  'settled_receipt_cursor': 0}
        result.update(overrides)
        return result

    async def bind_internal_attempt(self, execution_id):
        from tests.test_execution_store import _admit_ready
        root = self.root / str(uuid4())
        root.mkdir()
        _, refs, request, snapshot = await _admit_ready(self.store, root, key=str(uuid4()))
        attempt, _ = await self.store.admit('caller-a', request, snapshot, 1)
        await self.store.pool.execute("UPDATE harness.execution_attempts SET api_operation='hub_activation',status='running' WHERE id=$1", attempt['id'])
        await self.store.pool.execute("UPDATE harness.hub_execution_activations SET attempt_id=$2,state='running',launch='started' WHERE execution_id=$1", execution_id, attempt['id'])
        return attempt, refs


@asynccontextmanager
async def isolated_hub(database_url, tmp_path, monkeypatch):
    if not database_url:
        raise RuntimeError('Isolated test database connection is required')
    admin = await asyncpg.connect(database_url)
    name = 'ahs_execution_test_hub_' + uuid4().hex
    pool = None
    created = False
    try:
        await admin.execute(f'CREATE DATABASE "{name}"')
        created = True
        pool = await asyncpg.create_pool(urlparse(database_url)._replace(path='/' + name).geturl(), min_size=1, max_size=8)
        await pool.execute('CREATE SCHEMA harness')
        store = ExecutionStore(pool)
        await store.initialize()
        config = _config(tmp_path)
        config.callers['caller-b'] = config.callers['caller-a'].model_copy(deep=True)
        def authenticate(config, auth):
            principal = auth.removeprefix('Bearer ')
            if principal not in config.callers:
                from harness.execution_resources import ExecutionError
                raise ExecutionError('permission_denied', 'Unknown caller', 403)
            return principal, config.callers[principal]
        monkeypatch.setattr(NativeExecutionConfig, 'authenticate', authenticate)
        monkeypatch.setenv('AHS_AGENT_PROVIDER_TOKEN', 'test-provider-token')
        service = ExecutionService(config, store, _NoopWorker())
        service._accepting = True
        app = FastAPI()
        app.state.execution_service = service
        app.include_router(router)
        app.router.add_api_route('/v1/executions', hub_create, methods=['POST'], dependencies=[Depends(authorize_execution)],
                                 route_class_override=HubExecutionRoute)
        transport = httpx.ASGITransport(app=app, raise_app_exceptions=True)
        async with httpx.AsyncClient(transport=transport, base_url='http://test', headers={'Authorization': 'Bearer caller-a'}) as client:
            async with httpx.AsyncClient(transport=transport, base_url='http://test', headers={'Authorization': 'Bearer caller-b'}) as client_b:
                yield HubHarness(store, service, app, client, client_b, tmp_path)
    finally:
        if pool is not None:
            await pool.close()
        if created:
            await admin.execute(f'DROP DATABASE "{name}"')
        await admin.close()
