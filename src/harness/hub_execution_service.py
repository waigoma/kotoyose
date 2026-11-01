"""Admission and observation of durable Hub logical executions."""
from datetime import datetime, timezone

from pydantic import ValidationError

from .hub_execution_contract import HubExecutionAck, HubExecutionCreate, HubExecutionError, validate_create
from .hub_execution_digest import hub_request_digest
from .hub_execution_digest import parse_hub_utc
from .hub_execution_store import HubExecutionStore
from .hub_work_admission import pin_work
from .hub_execution_authority import HubLeaseRegistry, apply_authorization
from .hub_execution_runner import HubExecutionRunner


class HubExecutionService:
    def __init__(self, execution, *, clock=None):
        self.execution = execution
        self.store = HubExecutionStore(getattr(execution.store, 'pool', None))
        self.clock = clock or (lambda: datetime.now(timezone.utc))
        self.leases = HubLeaseRegistry(self.clock)
        self.runner = HubExecutionRunner(self)
        execution.agent_executor.hub_leases = self.leases

    async def _replay(self, principal, key, digest):
        existing = await self.store.find(principal, key)
        if existing is None:
            return None
        if existing.get('closed'):
            raise HubExecutionError('request_conflict', 'Key was closed', 409)
        if existing['request_digest'] != digest:
            current = await self.store.snapshot(principal, key, 0, self.clock())
            raise HubExecutionError('request_conflict', 'Key has a different request', 409, current)
        return HubExecutionAck.model_validate({'schema_version': 'hub_execution_v1', 'execution_id': str(existing['id']),
            'idempotency_key': key, 'request_digest': digest}).model_dump(mode='json')

    async def create(self, principal, policy, raw) -> dict:
        try:
            create = HubExecutionCreate.model_validate(raw)
            validate_create(create, raw)
            digest = hub_request_digest(raw)
        except (ValidationError, ValueError, KeyError, TypeError) as exc:
            raise HubExecutionError('invalid_request', 'Invalid execution request', 422) from exc
        key = create.execution.idempotency_key
        replay = await self._replay(principal, key, digest)
        if replay is not None:
            return replay
        self.execution._require_accepting()
        try:
            plan = await pin_work(self.execution, principal, policy, create)
            self.execution._require_accepting()
        except Exception:
            replay = await self._replay(principal, key, digest)
            if replay is not None:
                return replay
            raise
        row, created = await self.store.create(principal, raw, request_digest=digest,
            work_digest=create.execution.work_digest, pinned_plan=plan, now=self.clock())
        if not created:
            return await self._replay(principal, key, digest)
        allow = raw['execution']['initial_authorization']
        ceiling = parse_hub_utc(allow['authority_ceiling_at']) if allow['authority_ceiling_at'] else None
        self.leases.update((str(row['id']), allow['activation_nonce']), allow, base_active_ms=0,
            grace_ms=create.execution.time.grace_ms, ceiling_at=ceiling)
        await self.runner.kick(str(row['id']))
        return HubExecutionAck.model_validate({'schema_version': 'hub_execution_v1', 'execution_id': str(row['id']),
            'idempotency_key': key, 'request_digest': digest}).model_dump(mode='json')

    async def read(self, principal, key, after_receipt) -> dict:
        await self.runner.observe(principal, key)
        return await self.store.snapshot(principal, key, after_receipt, self.clock())

    async def authorize(self, principal, key, raw) -> dict:
        snapshot = await apply_authorization(self, principal, key, raw, self.clock())
        if raw['decision'] == 'deny':
            self.runner.interrupt(snapshot['execution_id'], 'deny')
        else:
            await self.runner.kick(snapshot['execution_id'])
        return snapshot
