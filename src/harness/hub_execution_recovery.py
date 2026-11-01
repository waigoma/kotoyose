"""Recover interrupted activations and retry physical stop confirmation."""


class HubExecutionRecovery:
    def __init__(self, hub):
        self.hub = hub

    async def recover(self) -> None:
        rows = await self.hub.store.pool.fetch('''SELECT e.principal,a.attempt_id
            FROM harness.hub_executions e JOIN harness.hub_execution_activations a ON a.execution_id=e.id
            WHERE e.state!='terminal' AND a.state IN ('starting','running') AND a.attempt_id IS NOT NULL''')
        for row in rows:
            attempt = await self.hub.execution.store.attempt(row['principal'], row['attempt_id'])
            if attempt['finished_at'] is not None:
                await self.hub.runner.settle(attempt)
        await self.reconcile_pass(self.hub.clock())

    async def reconcile_pass(self, now) -> int:
        rows = await self.hub.store.pool.fetch('''SELECT e.principal,a.attempt_id
            FROM harness.hub_executions e JOIN harness.hub_execution_activations a
              ON a.execution_id=e.id AND a.nonce=e.current_nonce
            JOIN harness.execution_attempts t ON t.id=a.attempt_id
            WHERE e.state!='terminal' AND t.finished_at IS NOT NULL AND t.stop_confirmation='unconfirmed' ''')
        count = 0
        for row in rows:
            attempt = await self.hub.execution.store.attempt(row['principal'], row['attempt_id'])
            if await self.hub.execution._stop_attempt(attempt) == 'confirmed':
                await self.hub.execution.store.confirm_stop(row['attempt_id'])
                await self.hub.runner.settle(attempt)
                count += 1
        return count
