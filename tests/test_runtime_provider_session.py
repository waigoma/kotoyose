"""runtime provider ごとの session routing を固定するテスト。"""

from unittest.mock import AsyncMock, patch

import pytest

from harness.config import HarnessConfig, ModelPreset
from harness.runtime.antigravity import AntigravityRuntimeSession
from harness.runtime.cursor import CursorRuntimeSession
from harness.runtime.gemini import GeminiRuntimeSession
from harness.session import get_or_resume_client, session_last_used, sessions


@pytest.fixture(autouse=True)
def clear_runtime_session_cache():
    """グローバル session cache が provider routing テストへ漏れないようにする。"""
    sessions.clear()
    session_last_used.clear()
    yield
    sessions.clear()
    session_last_used.clear()


@pytest.mark.asyncio
async def test_get_or_resume_client_builds_cursor_runtime_session(tmp_path):
    """provider=cursor は runtime_session_id を CursorRuntimeSession に resume する。"""
    config = HarnessConfig(
        models={
            "cursor-coding": ModelPreset(
                provider="cursor",
                model="gpt-5.1",
                cwd=str(tmp_path),
                cursor={"output_format": "stream-json"},
            )
        }
    )

    lookup = AsyncMock(return_value="chat_abc")
    with (
        patch("harness.session.get_config", return_value=config),
        patch("harness.session.lookup_runtime_session", new=lookup),
    ):
        client, was_resumed = await get_or_resume_client("conv:cursor", "cursor-coding")

    assert isinstance(client, CursorRuntimeSession)
    assert client.provider == "cursor"
    assert client.session_id == "chat_abc"
    assert was_resumed is True
    lookup.assert_awaited_once_with("conv:cursor", provider="cursor")
    assert sessions["conv:cursor"] is client


@pytest.mark.asyncio
async def test_get_or_resume_client_builds_gemini_runtime_session(tmp_path):
    """provider=gemini は runtime_session_id を GeminiRuntimeSession に resume する。"""
    config = HarnessConfig(
        models={
            "gemini-coding": ModelPreset(
                provider="gemini",
                model="gemini-2.5-flash",
                cwd=str(tmp_path),
                gemini={"output_format": "stream-json"},
            )
        }
    )

    lookup = AsyncMock(return_value="sess_abc")
    with (
        patch("harness.session.get_config", return_value=config),
        patch("harness.session.lookup_runtime_session", new=lookup),
    ):
        client, was_resumed = await get_or_resume_client("conv:gemini", "gemini-coding")

    assert isinstance(client, GeminiRuntimeSession)
    assert client.provider == "gemini"
    assert client.session_id == "sess_abc"
    assert was_resumed is True
    lookup.assert_awaited_once_with("conv:gemini", provider="gemini")
    assert sessions["conv:gemini"] is client


@pytest.mark.asyncio
async def test_get_or_resume_client_builds_antigravity_runtime_session(tmp_path):
    """provider=antigravity は runtime_session_id を AntigravityRuntimeSession に resume する。"""
    config = HarnessConfig(
        models={
            "antigravity-coding": ModelPreset(
                provider="antigravity",
                model="Gemini 3.5 Flash (High)",
                cwd=str(tmp_path),
                antigravity={"print_timeout": "30s"},
            )
        }
    )

    lookup = AsyncMock(return_value="conv_abc")
    with (
        patch("harness.session.get_config", return_value=config),
        patch("harness.session.lookup_runtime_session", new=lookup),
    ):
        client, was_resumed = await get_or_resume_client("conv:antigravity", "antigravity-coding")

    assert isinstance(client, AntigravityRuntimeSession)
    assert client.provider == "antigravity"
    assert client.session_id == "conv_abc"
    assert was_resumed is True
    lookup.assert_awaited_once_with("conv:antigravity", provider="antigravity")
    assert sessions["conv:antigravity"] is client
