from datetime import datetime, timezone, timedelta

from harness.provider_usage_limits import normalize_provider_usage_limit

NOW = datetime(2026, 1, 1, tzinfo=timezone.utc)


def test_claude_rejected_five_hour_has_reset():
    result = normalize_provider_usage_limit('claude', {'status': 'rejected', 'rate_limit_type': 'five_hour', 'resets_at': 1767229200}, NOW)
    assert result.limit_window == 'five_hour'
    assert result.reset_at == NOW + timedelta(hours=1)
    assert result.detected_at == NOW
    assert result.resume == 'unavailable' and result.unavailable_reason == 'no_session'


def test_claude_warning_is_advisory():
    assert normalize_provider_usage_limit('claude', {'status': 'allowed_warning'}, NOW) is None


def test_codex_quota_error_is_typed():
    result = normalize_provider_usage_limit('codex', {'code': 'usageLimitExceeded'}, NOW)
    assert result and result.limit_window == 'unknown'


def test_broker_429_without_reset_is_rate_wait():
    result = normalize_provider_usage_limit('codex', {'http_status': 429}, NOW)
    assert result and result.limit_window == 'rate' and result.reset_at is None


def test_retry_after_is_normalized_without_header_leak():
    for value in ('60', 'Thu, 01 Jan 2026 00:01:00 GMT'):
        result = normalize_provider_usage_limit('codex', {'http_status': 429, 'retry_after': value, 'body': 'private'}, NOW)
        assert result.reset_at == NOW + timedelta(seconds=60)
        assert 'private' not in result.model_dump_json() and 'retry_after' not in result.model_dump_json()
    for value in ('-1', '1.5', 'bogus'):
        assert normalize_provider_usage_limit('codex', {'http_status': 429, 'retry_after': value}, NOW).reset_at is None


def test_unknown_provider_error_remains_fault():
    assert normalize_provider_usage_limit('codex', {'code': 'internalServerError'}, NOW) is None


def test_authentication_is_not_quota():
    for status in (401, 403):
        assert normalize_provider_usage_limit('codex', {'http_status': status}, NOW) is None


async def test_resume_resource_counters_are_attempt_local(tmp_path):
    import os
    from tests.fixtures.loop_limits import isolated_limits
    from tests.test_execution_store import _admit_ready
    from harness.execution_limits import AgentResourceUsage
    async with isolated_limits(os.environ.get('HARNESS_EXECUTION_TEST_DATABASE_URL')) as (store, service, _):
        _, _, request, snapshot = await _admit_ready(store, tmp_path)
        request['limits_mode'] = 'agent_work_v1'
        snapshot['kind'] = 'agent'
        first, _ = await store.admit('caller-a', request, snapshot, 1)
        initial = await service.describe_limits('caller-a', first['id'])
        first_limit = normalize_provider_usage_limit('codex', {'code': 'usageLimitExceeded'}, NOW)
        await store.finish(first['id'], 'failed', 'provider_usage_limit', 'confirmed', None, {},
            limits_result=(AgentResourceUsage(output_bytes=0, turns=0), first_limit))
        observed = await service.describe_limits('caller-a', first['id'])
        assert observed['resource_usage'] == {'output_bytes': 0, 'turns': 0}
        assert observed['provider_limit']['limit_window'] == 'unknown'
        assert observed['sequence'] > initial['sequence']
        assert observed['execution_time']['active_ms'] == 0
        assert (await store.attempt('caller-a', first['id']))['reason'] == 'provider_usage_limit'
