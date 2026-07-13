"""Cursor SDK runtime adapter の単体テスト。"""
import asyncio
from types import SimpleNamespace

import pytest

from harness.runtime.base import RuntimeResult
from harness.runtime.cursor import CursorRuntimeSession, _normalize_usage, build_cursor_session


class FakeClient:
    def __init__(self):
        self.closed = False

    async def aclose(self):
        self.closed = True


class FakeRun:
    def __init__(self, events, usage=None):
        self._events = events
        self.usage = usage

    async def events(self):
        for event in self._events:
            yield event


class FakeAgent:
    def __init__(self, agent_id="agent-new", run=None):
        self.agent_id = agent_id
        self.run = run
        self.prompts = []
        self.closed = False

    async def send(self, prompt):
        self.prompts.append(prompt)
        return self.run

    async def close(self):
        self.closed = True


def assistant(text):
    return SimpleNamespace(
        sdk_message=SimpleNamespace(
            type="assistant",
            message=SimpleNamespace(content=[SimpleNamespace(text=text)]),
        ),
        result=None,
    )


@pytest.fixture
def sdk(monkeypatch):
    client = FakeClient()
    calls = {}

    async def launch_bridge(**kwargs):
        calls["bridge"] = kwargs
        return client

    async def create(options, *, client):
        calls["create"] = options
        return calls["agent"]

    async def resume(agent_id, options, *, client):
        calls["resume"] = (agent_id, options)
        return calls["agent"]
    monkeypatch.setenv("CURSOR_API_KEY", "test")
    monkeypatch.setattr("harness.runtime.cursor.AsyncClient.launch_bridge", launch_bridge)
    monkeypatch.setattr("harness.runtime.cursor.AsyncAgent.create", create)
    monkeypatch.setattr("harness.runtime.cursor.AsyncAgent.resume", resume)
    return client, calls


async def test_new_session_prepends_preamble_streams_text_and_returns_agent_id(sdk):
    _, calls = sdk
    calls["agent"] = FakeAgent(run=FakeRun([assistant("hello"), assistant(" world")]))
    session = CursorRuntimeSession("model", "/tmp/work", system_preamble="be helpful")
    values = [item async for item in session.stream("hi")]
    assert values[:-1] == ["hello", " world"]
    assert values[-1] == RuntimeResult("hello world", None, "agent-new", "cursor")
    assert calls["agent"].prompts == ["be helpful\n\nhi"]
    assert calls["bridge"] == {"workspace": "/tmp/work"}
    assert calls["create"].local.cwd == "/tmp/work"


async def test_resume_omits_preamble(sdk):
    _, calls = sdk
    calls["agent"] = FakeAgent("agent-old", FakeRun([]))
    session = CursorRuntimeSession(None, "/tmp/work", session_id="agent-old", system_preamble="ignored")
    [item async for item in session.stream("continue")]
    assert calls["resume"][0] == "agent-old"
    assert calls["agent"].prompts == ["continue"]


def test_normalizes_sdk_usage():
    usage = SimpleNamespace(input_tokens=2, output_tokens=3, cache_read_tokens=5, cache_write_tokens=7, total_tokens=10)
    assert _normalize_usage(usage) == {"input_tokens": 2, "output_tokens": 3, "cache_read_tokens": 5, "cache_write_tokens": 7, "total_tokens": 10}


async def test_error_event_becomes_runtime_error(sdk):
    _, calls = sdk
    calls["agent"] = FakeAgent(
        run=FakeRun([SimpleNamespace(sdk_message=None, result={"status": "error", "message": "boom"})])
    )
    with pytest.raises(RuntimeError, match="boom"):
        async for _ in CursorRuntimeSession(None, "/tmp").stream("x"):
            pass


async def test_stream_normalizes_usage_into_runtime_result(sdk):
    _, calls = sdk
    usage = SimpleNamespace(input_tokens=2, output_tokens=3, cache_read_tokens=5, cache_write_tokens=7, total_tokens=10)
    calls["agent"] = FakeAgent(run=FakeRun([], usage=usage))
    values = [item async for item in CursorRuntimeSession(None, "/tmp").stream("x")]
    assert values[-1].usage == _normalize_usage(usage)


async def test_idle_timeout_becomes_runtime_error(sdk):
    _, calls = sdk
    class SlowRun:
        usage = None
        async def events(self):
            await asyncio.sleep(.05)
            yield assistant("late")
    calls["agent"] = FakeAgent(run=SlowRun())
    with pytest.raises(RuntimeError, match="idle timeout"):
        async for _ in CursorRuntimeSession(None, "/tmp", config={"timeout": .01}).stream("x"):
            pass


def test_builder_resolves_preamble_mcp_and_cwd(tmp_path, monkeypatch):
    from harness.config import HarnessConfig, McpDefinition, ModelPreset, PromptFileDefinition
    prompt = tmp_path / "role.md"
    prompt.write_text("role")
    cfg = HarnessConfig(
        prompt_files={"p": PromptFileDefinition(path=str(prompt))},
        mcps={"m": McpDefinition(server={"command": "tool"})},
    )
    monkeypatch.setattr("harness.config._config", cfg)
    session = build_cursor_session(
        ModelPreset(provider="cursor", cwd="/ignored", prompt_file_refs=["p"], mcp_refs=["m"]),
        str(tmp_path),
        None,
    )
    assert session.cwd == str(tmp_path)
    assert session.system_preamble == "role"
    assert session.mcp_servers["m"].command == "tool"
