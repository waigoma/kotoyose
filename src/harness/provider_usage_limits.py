"""Allowlisted provider limit evidence, without provider messages or headers."""

from collections.abc import Mapping
from datetime import datetime, timedelta, timezone
from email.utils import parsedate_to_datetime
import re
from typing import Literal

from .execution_limits import ProviderUsageLimit

_WINDOWS = frozenset({'five_hour', 'seven_day', 'seven_day_opus', 'seven_day_sonnet', 'overage'})
_CODEX_CODES = {'usageLimitExceeded': 'unknown', 'rateLimitExceeded': 'rate'}
_WEEKDAYS = ('Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday')
_HTTP_DATES = tuple(re.compile(pattern, re.ASCII) for pattern in (
    r'(Mon|Tue|Wed|Thu|Fri|Sat|Sun), [0-9]{2} (Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) [0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2} GMT',
    r'(Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday), [0-9]{2}-(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)-([0-9]{2}) [0-9]{2}:[0-9]{2}:[0-9]{2} GMT',
    r'(Mon|Tue|Wed|Thu|Fri|Sat|Sun) (Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) (?: [1-9]|[0-9]{2}) [0-9]{2}:[0-9]{2}:[0-9]{2} [0-9]{4}',
))


def _retry_after(value: object, now: datetime) -> datetime | None:
    if not isinstance(value, str) or len(value) > 128:
        return None
    try:
        if value.isascii() and value.isdecimal() and len(value) <= 10:
            return now + timedelta(seconds=int(value))
        match = next(((index, parts) for index, pattern in enumerate(_HTTP_DATES)
                      if (parts := pattern.fullmatch(value)) is not None), None)
        if match is None:
            return None
        index, parts = match
        date = parsedate_to_datetime(value)
        if index == 1:
            year = now.year // 100 * 100 + int(parts.group(3))
            date = date.replace(year=year)
            try:
                threshold = now.replace(year=now.year + 50)
            except ValueError:
                threshold = now.replace(year=now.year + 50, day=28)
            if date > threshold:
                date = date.replace(year=year - 100)
        date = date.replace(tzinfo=timezone.utc) if date.tzinfo is None else date.astimezone(timezone.utc)
        weekday = _WEEKDAYS[date.weekday()]
        if (weekday if index == 1 else weekday[:3]) != parts.group(1):
            return None
        return date
    except (ValueError, TypeError, OverflowError):
        return None


def normalize_provider_usage_limit(provider: Literal['codex', 'claude'], evidence: Mapping[str, object],
                                   detected_at: datetime) -> ProviderUsageLimit | None:
    """Convert known terminal evidence to the fixed, safe wire contract."""
    now = detected_at.astimezone(timezone.utc)
    reset = None
    if provider == 'claude':
        http_status = evidence.get('http_status')
        if type(http_status) is int and http_status in (401, 403):
            return None
        if type(http_status) is int and http_status == 429:
            window = 'rate'
        elif evidence.get('status') == 'rejected' or evidence.get('subtype') == 'error_rate_limit':
            window = evidence.get('rate_limit_type')
        else:
            return None
        window = window if isinstance(window, str) and window in _WINDOWS | {'rate'} else 'unknown'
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
