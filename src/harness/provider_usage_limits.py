"""Allowlisted provider limit evidence, without provider messages or headers."""

from collections.abc import Mapping
from datetime import datetime, timedelta, timezone
from email.utils import parsedate_to_datetime
from typing import Literal

from .execution_limits import ProviderUsageLimit

_WINDOWS = frozenset({'five_hour', 'seven_day', 'seven_day_opus', 'seven_day_sonnet', 'overage'})
_CODEX_CODES = {'usageLimitExceeded': 'unknown', 'rateLimitExceeded': 'rate'}


def _retry_after(value: object, now: datetime) -> datetime | None:
    if not isinstance(value, str) or len(value) > 128:
        return None
    try:
        if value.isascii() and value.isdecimal() and len(value) <= 10:
            return now + timedelta(seconds=int(value))
        date = parsedate_to_datetime(value)
        return date.astimezone(timezone.utc) if date.tzinfo is not None else None
    except (ValueError, TypeError, OverflowError):
        return None


def normalize_provider_usage_limit(provider: Literal['codex', 'claude'], evidence: Mapping[str, object],
                                   detected_at: datetime) -> ProviderUsageLimit | None:
    """Convert known terminal evidence to the fixed, safe wire contract."""
    now = detected_at.astimezone(timezone.utc)
    reset = None
    if provider == 'claude':
        if evidence.get('status') != 'rejected' and evidence.get('subtype') != 'error_rate_limit':
            return None
        window = evidence.get('rate_limit_type')
        window = window if isinstance(window, str) and window in _WINDOWS else 'unknown'
        stamp = evidence.get('overage_resets_at') if window == 'overage' else evidence.get('resets_at')
        if type(stamp) is int and stamp >= 0:
            try:
                reset = datetime.fromtimestamp(stamp, timezone.utc)
            except (ValueError, OverflowError, OSError):
                pass
    elif provider == 'codex':
        status = evidence.get('http_status')
        if status in (401, 403):
            return None
        code = evidence.get('code')
        if type(status) is int and status == 429:
            window = 'rate'
            reset = _retry_after(evidence.get('retry_after'), now)
        elif isinstance(code, str) and code in _CODEX_CODES:
            window = _CODEX_CODES[code]
        else:
            return None
    else:
        return None
    return ProviderUsageLimit(provider=provider, limit_window=window, reset_at=reset, detected_at=now,
                              resume='unavailable', unavailable_reason='no_session')
