"""実 pinned CLI と偽 Responses API。実 DNS/upstream/model/資格情報を使用しない。"""

import asyncio
import os
from pathlib import Path
from unittest.mock import AsyncMock

import pytest

from harness.execution_jobs import WorkerResult
from harness.native_codex import NativeCodexWorker
from tests.codex_fake_api import COMMAND, fake_api
from tests.test_native_codex import job, provider  # noqa: F401
from tests.codex_runtime_fixture import codex_rootfs  # noqa: F401


BINARY = os.environ.get("HARNESS_CODEX_CONFORMANCE_BINARY")
pytestmark = pytest.mark.skipif(not BINARY, reason="Explicit reviewed 0.160.0 CLI fixture required")


@pytest.mark.parametrize("tool", [False, True])
async def test_real_cli_uses_only_admitted_provider_auth_model_and_dynamic_tools(provider, tmp_path, monkeypatch, tool):
    callback = AsyncMock(return_value=WorkerResult("succeeded", 0, b"ok", b"", "confirmed", "completed"))
    async with fake_api(monkeypatch, tool=tool) as calls:
        result = await NativeCodexWorker().execute(job(tmp_path, cli_binary=Path(BINARY),
            credential_value="fake-provider-key", instructions="Follow the supplied fixture transcript.",
            tool_refs=("builtin:sandbox-exec@1",) if tool else (), max_turns=4, timeout_seconds=8,
            output_limit_bytes=65536), asyncio.Event(), callback, on_process_started=AsyncMock())
    assert (result.status, result.content, result.stop_confirmation) == ("succeeded", b"fixture answer", "confirmed"), result
    assert len(calls) == (2 if tool else 1)
    for request, body in calls:
        assert request.startswith(b"POST /v1/responses HTTP/1.1\r\n")
        assert b"host: api.openai.com\r\n" in request
        assert b"authorization: Bearer fake-provider-key\r\n" in request
        assert b"responses-lite" not in request and b"x-codex" not in request
        assert body["model"] == "gpt-6-luna" and "client_metadata" not in body
        assert body["stream"] is True and body["store"] is False
        tools = [{key: item[key] for key in ("type", "name") if key in item} for item in body["tools"]]
        assert tools == ([{"type": "function", "name": "sandbox_exec"}] if tool else [])
        assert not any(item["type"] == "additional_tools" for item in body["input"])
    if tool:
        callback.assert_awaited_once_with(tuple(COMMAND), ".")
        outputs = [item for item in calls[1][1]["input"] if item["type"] == "function_call_output"]
        assert len(outputs) == 1 and outputs[0]["call_id"] == "call_fixture"
        assert "ok" in str(outputs[0]["output"])
    else:
        callback.assert_not_awaited()
