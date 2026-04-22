"""
memory_hook モジュールのユニットテスト。
"""

from datetime import datetime
from unittest.mock import AsyncMock, patch

import pytest
from fastapi import Request

from harness.memory_hook import extract_memory_headers, post_log_fire_and_forget


def _make_request(headers: dict) -> Request:
    """Request モック: request.headers.get() だけ動けば十分。"""
    scope = {
        "type": "http",
        "headers": [(k.lower().encode(), v.encode()) for k, v in headers.items()],
    }
    return Request(scope)


def test_extract_headers_all_present():
    req = _make_request({
        "X-Memory-Source": "discord",
        "X-Memory-Channel": "#main",
        "X-Memory-Sender": "waigoma",
        "X-Conversation-Key": "channel:123",
    })
    ctx = extract_memory_headers(req)
    assert ctx is not None
    assert ctx.source == "discord"
    assert ctx.channel == "#main"
    assert ctx.sender == "waigoma"
    assert ctx.conversation_key == "channel:123"


def test_extract_headers_source_missing_returns_none():
    req = _make_request({
        "X-Memory-Channel": "#main",
        "X-Memory-Sender": "waigoma",
    })
    assert extract_memory_headers(req) is None


def test_extract_headers_source_present_other_missing_uses_defaults():
    """Channel/Sender が欠けても source があれば記録を試みる (欠損は 'unknown')。"""
    req = _make_request({"X-Memory-Source": "n8n"})
    ctx = extract_memory_headers(req)
    assert ctx is not None
    assert ctx.source == "n8n"
    assert ctx.channel == "unknown"
    assert ctx.sender == "unknown"
