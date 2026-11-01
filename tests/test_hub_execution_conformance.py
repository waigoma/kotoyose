"""End-to-end traces through the actual public execution router."""
from datetime import timedelta

import pytest

from harness.hub_execution_digest import parse_hub_utc

from tests.fixtures.hub_execution_scenarios import SCENARIOS, run_scenario
from tests.test_hub_execution_routes import public_hub  # noqa: F401


@pytest.mark.asyncio
async def test_provider_resume_trace(public_hub):
    trace = await run_scenario(public_hub, SCENARIOS['provider_resume'])
    waiting, resuming, final = trace
    assert parse_hub_utc(waiting['snapshot']['next_probe_at']) == parse_hub_utc(waiting['time']) + timedelta(seconds=25)
    assert parse_hub_utc(resuming['time']) == parse_hub_utc(waiting['time']) + timedelta(seconds=26)
    assert resuming['activation']['reason'] == 'provider_resume'
    assert final['snapshot']['terminal'] == {'kind': 'succeeded'}
    assert final['attempts'] == 2
    assert [receipt['outcome'] for receipt in final['receipts']] == ['provider_zero_turn', 'executed']
    assert public_hub.runtime.jobs[-1].provider_session_ref == public_hub.runtime.session_ref
    assert waiting['snapshot']['caller_run_ref'] == final['snapshot']['caller_run_ref']


@pytest.mark.asyncio
async def test_fault_retry_trace(public_hub):
    retry, final = await run_scenario(public_hub, SCENARIOS['fault_retry'])
    assert retry['activation']['reason'] == 'fault_retry'
    assert final['snapshot']['fault_retries_used'] == 1
    assert final['snapshot']['terminal'] == {'kind': 'succeeded'}
    assert final['attempts'] == 2


@pytest.mark.asyncio
async def test_hub_gap_keeps_activation(public_hub):
    first, renewed = await run_scenario(public_hub, SCENARIOS['hub_gap'])
    assert first['activation']['nonce'] == renewed['activation']['nonce']
    assert first['activation']['charge_ref'] == renewed['activation']['charge_ref']
    assert first['attempts'] == renewed['attempts'] == 1
