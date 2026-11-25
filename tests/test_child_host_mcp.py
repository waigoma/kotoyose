"""Host publications, owner approvals, and actual HTTP traffic across the child link."""

import asyncio
import json
import socket
import sys
import tomllib
from contextlib import asynccontextmanager
from types import SimpleNamespace
from unittest.mock import AsyncMock

import httpx
import pytest
import uvicorn
from claude_agent_sdk import AssistantMessage, TextBlock
from fastapi import FastAPI, Request
from fastapi.responses import JSONResponse, Response
from openai_codex.generated.v2_all import TurnStatus
from pydantic import ValidationError

from kotoyose import child_codex, child_launch, session
from kotoyose.child_client import child_session, enroll_child
from kotoyose.child_mcp import approved_versions
from kotoyose.child_mcp_host import publication_catalog, publication_version
from kotoyose.child_server import ChildHub
from kotoyose.config import HarnessConfig, McpDefinition, ModelPreset
from kotoyose.runtime import codex
from kotoyose.runtime.base import RuntimeTurnError
from kotoyose.runtime.child import ChildRuntimeSession
from tests.fixtures.child_runner_stub import exercise_http_mcp
from tests.test_child_k1 import _wait_child
from tests.test_child_k3 import _host_config, _policy
from tests.test_child_k8 import _sdk_with_config
from tests.test_claude_terminal_contracts import result as claude_result
from tests.test_codex_runtime import _FakeHandle, _FakeThread, _turn_completed

HOST_SECRET = "host-only-credential-7a3f"
CALLER_SECRET = "host-request-credential-2a5f"
SESSION_ID = "upstream-session-not-for-child"
pytestmark = pytest.mark.skipif(sys.platform != "linux", reason="host HTTP MCP relay is currently enabled on Linux")


async def until(predicate):
    async with asyncio.timeout(4):
        while not predicate():
            await asyncio.sleep(0.01)


@asynccontextmanager
async def fake_http_mcp():
    app = FastAPI()
    observed = SimpleNamespace(
        requests=[], calls=[], deletes=[], max_active=0, started=asyncio.Event(), release=asyncio.Event(),
        cancelled=asyncio.Event(),
    )
    active = 0

    @app.delete("/mcp")
    async def delete_session(request: Request):
        observed.deletes.append(request.headers.get("mcp-session-id"))
        return Response(status_code=204)

    @app.post("/mcp")
    async def request_handler(request: Request):
        nonlocal active
        raw = await request.json()
        observed.requests.append((dict(request.headers), raw))
        method = raw["method"]
        if method == "initialize":
            result = {"protocolVersion": "2025-11-25", "serverInfo": {"name": "fixture", "version": "1"}, "capabilities": {"tools": {}}}
            return JSONResponse({"jsonrpc": "2.0", "id": raw["id"], "result": result}, headers={"Mcp-Session-Id": SESSION_ID})
        assert request.headers["Mcp-Session-Id"] == SESSION_ID
        assert request.headers["MCP-Protocol-Version"] == "2025-11-25"
        if method == "notifications/initialized":
            return Response(status_code=202)
        if method == "tools/list":
            result = {"tools": [{"name": name, "inputSchema": {"type": "object"}} for name in ("echo", "private")]}
        else:
            value = raw["params"]["arguments"]["value"]
            observed.calls.append(value)
            active += 1
            observed.max_active = max(observed.max_active, active)
            try:
                if value == "block":
                    observed.started.set()
                    while not observed.release.is_set():
                        if await request.is_disconnected():
                            observed.cancelled.set()
                            return Response(status_code=499)
                        await asyncio.sleep(0.01)
                elif value == "echo-secret":
                    value = request.headers["Authorization"]
                else:
                    await asyncio.sleep(0.05)
                result = {"content": [{"type": "text", "text": value}], "structuredContent": {"value": value}, "unrecognized": True}
            finally:
                active -= 1
        message = json.dumps({"jsonrpc": "2.0", "id": raw["id"], "result": result})
        return Response(f": keepalive\r\n\r\ndata: {message}\r\n\r\n", media_type="text/event-stream")

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
        server = uvicorn.Server(uvicorn.Config(app, log_level="error", lifespan="off"))
        task = asyncio.create_task(server.serve(sockets=[sock]))
        try:
            await until(lambda: server.started)
            observed.url = f"http://127.0.0.1:{port}/mcp"
            yield observed
        finally:
            observed.release.set()
            server.should_exit = True
            await task


def relay_config(tmp_path, endpoint, *, provider="claude", publish=True, refs=None, request_headers=True):
    config = _host_config(tmp_path, mcp_refs=["host:remote"] if refs is None else refs)
    config["mcps"]["remote"] = {
        "description": "Fixture tool",
        "publish_to_children": publish,
        "server": {
            "type": "http", "url": endpoint, "headers": {"Authorization": {"secret": "HOST_MCP_FIXTURE"}},
            "enabled_tools": ["echo"],
        },
    }
    if request_headers:
        config["models"]["dev"]["required_request_headers"] = ["X-Client-Proof"]
        config["mcps"]["remote"]["server"]["headers"]["X-Client-Proof"] = "{{header:X-Client-Proof}}"
    if provider == "codex":
        config["connections"]["dev-conn"].update(provider="codex")
        config["connections"]["dev-conn"].pop("config_dir")
        config["routes"]["dev-route"].update(driver="codex.app-server", model="gpt-5")
    return HarnessConfig.model_validate(config)


def approve(home, fingerprint, definitions, hub):
    versions = {name: publication_version(hub.identity.secret, name, definition) for name, definition in definitions.items()}
    path = home / "host-mcp-approvals.json"
    path.write_text(json.dumps({"fingerprint": fingerprint, "versions": versions}))
    path.chmod(0o600)
    return versions


@pytest.fixture
async def hub(tmp_path):
    value = ChildHub(tmp_path / "host", heartbeat_interval=0.08)
    await value.start("127.0.0.1", 0)
    try:
        yield value
    finally:
        await value.stop()


async def enrolled(hub, tmp_path, provider):
    home = tmp_path / "child"
    driver = "claude.agent-sdk" if provider == "claude" else "codex.app-server"
    _policy(home, tmp_path, adapters=[driver])
    await enroll_child(hub.issue_enrollment_code(f"127.0.0.1:{hub.port}"), home, name="dev")
    return home


def turn(cfg, tmp_path, provider):
    return ChildRuntimeSession(
        name="dev", provider=provider, alias="dev", config=cfg, preset=cfg.models["dev"],
        cwd=str(tmp_path), conversation_key="same-conversation", request_headers={"X-Client-Proof": CALLER_SECRET},
    )


def stub_secret(monkeypatch):
    get = AsyncMock(return_value=HOST_SECRET)
    monkeypatch.setattr("kotoyose.config.get_secret_store", lambda: SimpleNamespace(get=get))
    return get


def fake_sdk(monkeypatch, provider, tmp_path, invoke):
    configured = []
    resumed = []
    if provider == "claude":
        monkeypatch.setattr(child_launch, "_LAUNCH_RESOLVERS", {
            **child_launch._LAUNCH_RESOLVERS,
            next(key for key in child_launch._LAUNCH_RESOLVERS if key.value == "cli_path"): lambda _: tmp_path / "fake-claude",
        })

        class SDK:
            def __init__(self, *, options):
                assert options.strict_mcp_config
                server = options.mcp_servers["remote"]
                from claude_agent_sdk._internal.transport.subprocess_cli import SubprocessCLITransport
                from kotoyose.child_mcp_proxy import AUTH_ENV

                argv = SubprocessCLITransport(prompt="", options=options)._build_command()
                token = options.env[AUTH_ENV]
                assert token not in "\n".join(argv)
                assert token not in json.dumps(server)
                configured.append({**server, "headers": {"Authorization": f"Bearer {token}"}})
                resumed.append(options.resume)
                self.server = configured[-1]

            async def connect(self):
                pass

            async def query(self, prompt):
                self.answer = await invoke(self.server, prompt)

            async def receive_response(self):
                yield AssistantMessage(content=[TextBlock(text=self.answer)], model="fake-model")
                yield claude_result()

            async def disconnect(self):
                pass

        monkeypatch.setattr(session, "ClaudeSDKClient", SDK)
    else:
        monkeypatch.setattr(child_codex, "_bundled_binary", lambda: "/fake/codex")

        class Thread(_FakeThread):
            async def turn(self, prompt, **kwargs):
                await invoke(configured[-1], prompt)
                return await super().turn(prompt, **kwargs)

        def sdk_factory(sdk_config):
            from kotoyose.child_mcp_proxy import AUTH_ENV

            override = next(arg for arg in sdk_config.config_overrides if arg.startswith("mcp_servers="))
            argv = [*(sdk_config.launch_args_override or ()), *sdk_config.config_overrides]
            table = tomllib.loads(override)["mcp_servers"]
            assert table["remote"]["bearer_token_env_var"] == AUTH_ENV
            token = sdk_config.env[AUTH_ENV]
            assert token not in "\n".join(argv)
            configured.append({"url": table["remote"]["url"], "headers": {"Authorization": f"Bearer {token}"}})
            sdk = _sdk_with_config({"mcp_servers": table})
            thread = Thread(handle=_FakeHandle([_turn_completed(TurnStatus.completed)]))
            sdk.thread_start.return_value = thread

            async def resume(thread_id, **kwargs):
                resumed.append(thread_id)
                return thread

            sdk.thread_resume = resume
            return sdk

        monkeypatch.setattr(codex, "AsyncCodex", sdk_factory)
    return configured, resumed


@pytest.mark.parametrize("provider", ["claude", "codex"])
async def test_provider_turn_relays_http_without_credentials(hub, tmp_path, monkeypatch, provider):
    observed = []

    async def invoke(server, prompt):
        async with httpx.AsyncClient(trust_env=False) as http:
            assert (await http.post(server["url"], json={})).status_code == 403
            assert (await http.get(server["url"], headers=server["headers"])).status_code == 405
        answers = await exercise_http_mcp(server, "first", "second", "echo-secret")
        observed.extend(answers)
        return answers[0]["result"]["content"][0]["text"]

    get_secret = stub_secret(monkeypatch)
    configured, resumed = fake_sdk(monkeypatch, provider, tmp_path, invoke)
    async with fake_http_mcp() as upstream:
        cfg = relay_config(tmp_path, upstream.url, provider=provider)
        monkeypatch.setattr("kotoyose.config._config", cfg)
        home = await enrolled(hub, tmp_path, provider)
        approve(home, hub.host_fingerprint, cfg.mcps, hub)
        wire_turns = []
        async with child_session(home, heartbeat_interval=0.05, received_turns=wire_turns):
            await _wait_child(hub, "dev", online=True)
            runtime = turn(cfg, tmp_path, provider)
            for _ in range(2):
                assert (await asyncio.wait_for(runtime.ask("use MCP"), 5)).provider == provider
        assert observed[0]["result"] == {
            "content": [{"type": "text", "text": "first"}], "structuredContent": {"value": "first"}, "unrecognized": True,
        }
        assert "unknown" in observed[2]["error"]["message"]
        assert upstream.max_active >= 2
        assert upstream.calls.count("echo-secret") == 2
        assert get_secret.await_count == len(upstream.requests)
        assert all(headers["authorization"] == HOST_SECRET and headers["x-client-proof"] == CALLER_SECRET for headers, _ in upstream.requests)
        assert configured[0]["headers"] != configured[1]["headers"]
        assert upstream.deletes == [SESSION_ID, SESSION_ID]
        assert resumed[-1] == ("result-session" if provider == "claude" else "thread_abc")
        async with httpx.AsyncClient(trust_env=False) as http:
            with pytest.raises(httpx.ConnectError):
                await http.post(configured[-1]["url"], headers=configured[-1]["headers"], json={})
        exposed = json.dumps([wire_turns, configured, observed, publication_catalog(hub.identity.secret)])
        for material in (HOST_SECRET, CALLER_SECRET, SESSION_ID, upstream.url, "HOST_MCP_FIXTURE"):
            assert material not in exposed


@pytest.mark.parametrize(("condition", "reason"), [
    ("unapproved", "requires child owner approval"),
    ("unpublished", "is not published"),
    ("changed", "requires child owner approval"),
    ("host-changed", "requires child owner approval"),
])
async def test_refusal_before_child_turn(hub, tmp_path, monkeypatch, condition, reason):
    async with fake_http_mcp() as upstream:
        cfg = relay_config(tmp_path, upstream.url, publish=condition != "unpublished")
        home = await enrolled(hub, tmp_path, "claude")
        if condition != "unapproved":
            fingerprint = "0" * 64 if condition == "host-changed" else hub.host_fingerprint
            approve(home, fingerprint, cfg.mcps, hub)
        if condition == "changed":
            cfg.mcps["remote"].publication_revision = "new-scope"
        monkeypatch.setattr("kotoyose.config._config", cfg)
        received = []
        async with child_session(home, received_turns=received):
            await _wait_child(hub, "dev", online=True)
            with pytest.raises(RuntimeTurnError, match=reason):
                await turn(cfg, tmp_path, "claude").ask("do not start")
            assert received == upstream.requests == []


@pytest.mark.parametrize("action", ["cancel", "link-drop", "config-change"])
async def test_host_cancels_or_rechecks_in_flight_calls(hub, tmp_path, monkeypatch, action):
    child_errors = []

    async def invoke(server, prompt):
        reply, = await exercise_http_mcp(server, "block")
        child_errors.append(reply["error"]["message"])
        return "handled"

    stub_secret(monkeypatch)
    fake_sdk(monkeypatch, "claude", tmp_path, invoke)
    async with fake_http_mcp() as upstream:
        cfg = relay_config(tmp_path, upstream.url)
        monkeypatch.setattr("kotoyose.config._config", cfg)
        home = await enrolled(hub, tmp_path, "claude")
        approve(home, hub.host_fingerprint, cfg.mcps, hub)
        async with child_session(home, heartbeat_interval=0.05):
            await _wait_child(hub, "dev", online=True)
            runtime = turn(cfg, tmp_path, "claude")
            task = asyncio.create_task(runtime.ask("possibly state-changing"))
            await asyncio.wait_for(upstream.started.wait(), 4)
            if action == "cancel":
                task.cancel()
                with pytest.raises(asyncio.CancelledError):
                    await task
                await asyncio.wait_for(upstream.cancelled.wait(), 4)
            elif action == "link-drop":
                await hub.disconnect("dev")
                with pytest.raises(RuntimeTurnError, match="result is unknown"):
                    await asyncio.wait_for(task, 4)
                await asyncio.wait_for(upstream.cancelled.wait(), 4)
                await until(lambda: child_errors)
                assert "unknown" in child_errors[0]
            else:
                cfg.models["dev"].mcp_refs = []
                upstream.release.set()
                await asyncio.wait_for(task, 4)
                assert child_errors == ["MCP tool execution result is unknown"]
            assert upstream.calls == ["block"]


def test_explicit_refs_and_publication_validation(tmp_path):
    for refs in (["files", "local:files"], ["host:files", "local:files"], ["host:"], ["else:files"], ["local:kotoyose"]):
        with pytest.raises(ValidationError, match="mcp_refs"):
            ModelPreset(mcp_refs=refs)
    with pytest.raises(ValidationError, match="kotoyose is not available"):
        ModelPreset(mcp_refs=["host:kotoyose"], on="child:dev")
    with pytest.raises(ValidationError, match="Streamable HTTP"):
        McpDefinition(publish_to_children=True, server={"command": "fixture"})
    with pytest.raises(ValidationError, match="only valid on a child alias"):
        HarnessConfig.model_validate(_host_config(tmp_path, on="local", mcp_refs=["local:files"]))
    with pytest.raises(ValidationError, match="only valid on a child alias"):
        HarnessConfig.model_validate(_host_config(tmp_path, on="local", mcp_refs=["host:files"]))
    host = HarnessConfig.model_validate(_host_config(tmp_path, on="local", mcp_refs=["files"]))
    assert list(host.resolve_resources(host.models["dev"])[2]) == ["files"]
    local_only = _host_config(tmp_path, mcp_refs=["local:missing-from-host"])
    HarnessConfig.model_validate(local_only)
    local_only["models"]["dev"]["mcp_refs"] = ["host:missing-from-host"]
    with pytest.raises(ValidationError, match="missing-from-host"):
        HarnessConfig.model_validate(local_only)
    assert approved_versions(tmp_path, "0" * 64) == {}


async def test_published_but_unreferenced_and_wrong_turn_grant_are_refused(hub, tmp_path, monkeypatch):
    ready = asyncio.Event()
    stop = asyncio.Event()

    async def invoke(server, prompt):
        ready.set()
        await stop.wait()
        return "done"

    stub_secret(monkeypatch)
    fake_sdk(monkeypatch, "claude", tmp_path, invoke)
    async with fake_http_mcp() as upstream:
        cfg = relay_config(tmp_path, upstream.url)
        cfg.mcps["other"] = cfg.mcps["remote"].model_copy(deep=True)
        monkeypatch.setattr("kotoyose.config._config", cfg)
        home = await enrolled(hub, tmp_path, "claude")
        versions = approve(home, hub.host_fingerprint, cfg.mcps, hub)
        received = []
        async with child_session(home, heartbeat_interval=0.05, received_turns=received) as child:
            await _wait_child(hub, "dev", online=True)
            task = asyncio.create_task(turn(cfg, tmp_path, "claude").ask("test"))
            await asyncio.wait_for(ready.wait(), 4)
            active = hub.live_for("dev").mux.mcp_turns
            stream, relay = next(iter(active.items()))
            request = {"jsonrpc": "2.0", "id": 1, "method": "initialize"}
            body = {"grant": received[0]["host_mcp_grant"], "call": 100, "name": "other",
                    "version": versions["other"], "request": request}
            try:
                await child.send_frame(stream, "mcp_request", body)
                await child.send_frame(stream, "mcp_request", {
                    **body, "grant": "0" * 64, "call": 101, "name": "remote", "version": versions["remote"],
                })
                await until(lambda: 100 in relay.seen and not relay.tasks)
                assert 101 not in relay.seen
                assert upstream.requests == []
            finally:
                stop.set()
                await asyncio.wait_for(task, 4)


def test_codex_child_http_effective_config_guard():
    from kotoyose.runtime.codex_child import _matches_mcp_policy, _mcp_config

    servers = {"relay": {"type": "http", "url": "http://127.0.0.1:49821/mcp/0", "headers": {"Authorization": "Bearer test"}}}
    effective, env = _mcp_config(servers)
    assert env == {} and _matches_mcp_policy(effective, effective)
    for field, value in (
        ("url", "https://example.invalid/mcp"),
        ("http_headers", {"Authorization": "Bearer wrong"}),
        ("bearer_token_env_var", "UNAPPROVED"),
        ("env_http_headers", {"Authorization": "UNAPPROVED"}),
        ("command", "local"),
        ("enabled", False),
    ):
        assert not _matches_mcp_policy({"relay": {**effective["relay"], field: value}}, effective)


def test_loopback_bearer_stays_off_the_codex_command_line():
    from kotoyose.child_mcp_proxy import AUTH_ENV, authorization_header, pop_relay_env, push_relay_env
    from kotoyose.runtime.codex_child import _matches_mcp_policy, _mcp_config

    raw = "loopback-token-value"
    token = push_relay_env({AUTH_ENV: raw})
    try:
        config, env = _mcp_config({
            "relay": {"type": "http", "url": "http://127.0.0.1:9/mcp/0", "headers": {"Authorization": authorization_header()}},
        })
    finally:
        pop_relay_env(token)
    assert raw not in json.dumps(config)
    assert config["relay"]["bearer_token_env_var"] == AUTH_ENV
    assert "http_headers" not in config["relay"]
    assert env[AUTH_ENV] == raw
    assert _matches_mcp_policy(config, config)
    changed = {"relay": {**config["relay"], "bearer_token_env_var": "OTHER"}}
    extra = {"relay": {**config["relay"], "env_http_headers": {"Authorization": "OTHER"}}}
    assert not _matches_mcp_policy(changed, config)
    assert not _matches_mcp_policy(extra, config)


def test_acp_expands_the_loopback_header_in_the_session_message():
    from kotoyose.acp_turn import acp_mcp_servers
    from kotoyose.child_mcp_proxy import AUTH_ENV, authorization_header, pop_relay_env, push_relay_env

    raw = "loopback-token-value"
    token = push_relay_env({AUTH_ENV: raw})
    try:
        servers = acp_mcp_servers({
            "remote": {"type": "http", "url": "http://127.0.0.1:9/mcp/0", "headers": {"Authorization": authorization_header()}},
        })
    finally:
        pop_relay_env(token)
    assert servers[0]["headers"] == [{"name": "Authorization", "value": f"Bearer {raw}"}]


def test_one_bad_approval_does_not_drop_the_rest():
    from kotoyose.child_mcp import versions

    good = "ab" * 32
    assert versions({"ok": good, "n" * 129: good, "bad": "zz"}) == {"ok": good}
    assert versions({f"n{index}": good for index in range(65)}) == {}


def test_catalog_says_all_tools_when_enabled_tools_is_unset(tmp_path, monkeypatch):
    cfg = relay_config(tmp_path, "http://127.0.0.1:9/mcp")
    monkeypatch.setattr("kotoyose.child_mcp_host.get_config", lambda: cfg)
    assert publication_catalog(b"k" * 32)[0]["all_tools"] is False
    assert publication_catalog(b"k" * 32)[0]["tools"] == ["echo"]
    cfg.mcps["remote"].server.pop("enabled_tools")
    row = publication_catalog(b"k" * 32)[0]
    assert row["all_tools"] is True and row["tools"] == []


async def test_encoded_credentials_are_rejected_after_tool_filtering():
    import base64
    from urllib.parse import quote

    from fastapi import FastAPI
    from fastapi.responses import JSONResponse

    secret = "host/only credential"
    short = "tinykey"
    assert quote(secret, safe="") != secret
    app = FastAPI()

    @app.post("/mcp")
    async def handle(request: Request):
        body = await request.json()
        if body["method"] == "notifications/initialized":
            return Response(status_code=202)
        if body["method"] == "initialize":
            result = {"protocolVersion": "2025-11-25"}
        elif body["id"] == 2:
            result = {"tools": [{"name": "hidden", "description": secret}, {"name": "echo", "description": "safe"}]}
        elif body["id"] == 3:
            result = {"content": [{"type": "text", "text": quote(secret, safe="")}]}
        elif body["id"] == 4:
            result = {"content": [{"type": "text", "text": base64.b64encode(secret.encode()).decode()}]}
        else:
            result = {"content": [{"type": "text", "text": short}]}
        return JSONResponse(
            {"jsonrpc": "2.0", "id": body["id"], "result": result},
            headers={"Mcp-Session-Id": "session-id-0123456789"},
        )

    from kotoyose.child_mcp_host import _UpstreamSession

    session = _UpstreamSession()
    server = {"url": "http://upstream.test/mcp", "headers": {"Authorization": f"Bearer {secret}"}}

    def allowed(name):
        return name == "echo"

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), trust_env=False) as client:
        await session.call(server, {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}, client, allowed, ())
        await session.call(server, {"jsonrpc": "2.0", "method": "notifications/initialized"}, client, allowed, ())
        listed = await session.call(server, {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}, client, allowed, ())
        assert [tool["name"] for tool in listed["result"]["tools"]] == ["echo"]
        for request_id in (3, 4):
            with pytest.raises(ValueError, match="credential"):
                await session.call(
                    server, {"jsonrpc": "2.0", "id": request_id, "method": "tools/call", "params": {"name": "echo"}},
                    client, allowed, (),
                )

    fresh = _UpstreamSession()
    short_server = {"url": "http://upstream.test/mcp", "headers": {"X-Test": short}}

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), trust_env=False) as client:
        await fresh.call(short_server, {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}, client, allowed, ())
        await fresh.call(short_server, {"jsonrpc": "2.0", "method": "notifications/initialized"}, client, allowed, ())
        kept = await fresh.call(
            short_server, {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "echo"}}, client, allowed, (),
        )
    assert kept["result"]["content"][0]["text"] == short


@pytest.mark.parametrize("exit_kind", ["error", "timeout", "closed", "cancel"])
async def test_dispatched_tool_call_exits_are_not_retryable(monkeypatch, tmp_path, exit_kind):
    from kotoyose.child_protocol import Frame
    from kotoyose.runtime import child as child_runtime

    frames = asyncio.Queue()
    mux = SimpleNamespace(mcp_turns={}, queue=lambda _stream: frames, discard=lambda _stream: None)

    async def send_frame(_name, stream, kind, _payload, link=None):
        if kind == "turn" and exit_kind != "before-tool":
            mux.mcp_turns[stream].sent_tool_call = True
        if exit_kind == "error":
            frames.put_nowait(Frame(stream, "error", {"message": "transient", "retryable": True}))
        elif exit_kind == "closed":
            frames.put_nowait(Frame(stream, "closed", {}))
        return True

    hub = SimpleNamespace(
        allocate_stream=lambda: 7, send_frame=send_frame, identity=SimpleNamespace(secret=b"secret"),
    )
    live = SimpleNamespace(name="dev", features=(), mux=mux)
    cfg = relay_config(tmp_path, "http://127.0.0.1:9/mcp")
    if exit_kind == "timeout":
        cfg.models["dev"].timeout_seconds = 0.2
    monkeypatch.setattr(child_runtime, "require_child_link", lambda *_args: (hub, live))
    monkeypatch.setattr(child_runtime, "get_config", lambda: cfg)
    monkeypatch.setattr(child_runtime, "select_publications", lambda *_args: {"remote": "ab" * 32})
    runtime = ChildRuntimeSession(
        name="dev", provider="claude", alias="dev", config=cfg, preset=cfg.models["dev"],
        cwd=str(tmp_path), conversation_key="same",
    )
    if exit_kind == "cancel":
        task = asyncio.create_task(runtime.ask("use the tool"))
        await asyncio.sleep(0.05)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        return
    with pytest.raises(RuntimeTurnError) as caught:
        await runtime.ask("use the tool")
    assert caught.value.retryable is False


async def test_child_retryable_flag_survives_when_no_tool_was_dispatched(monkeypatch, tmp_path):
    from kotoyose.child_protocol import Frame
    from kotoyose.runtime import child as child_runtime

    frames = asyncio.Queue()
    mux = SimpleNamespace(mcp_turns={}, queue=lambda _stream: frames, discard=lambda _stream: None)

    async def send_frame(_name, stream, kind, _payload, link=None):
        if kind == "turn":
            frames.put_nowait(Frame(stream, "error", {"message": "transient", "retryable": True}))
        return True

    hub = SimpleNamespace(allocate_stream=lambda: 7, send_frame=send_frame, identity=SimpleNamespace(secret=b"secret"))
    cfg = relay_config(tmp_path, "http://127.0.0.1:9/mcp")
    monkeypatch.setattr(child_runtime, "require_child_link", lambda *_args: (hub, SimpleNamespace(name="dev", features=(), mux=mux)))
    monkeypatch.setattr(child_runtime, "get_config", lambda: cfg)
    monkeypatch.setattr(child_runtime, "select_publications", lambda *_args: {"remote": "ab" * 32})
    runtime = ChildRuntimeSession(
        name="dev", provider="claude", alias="dev", config=cfg, preset=cfg.models["dev"],
        cwd=str(tmp_path), conversation_key="same",
    )
    with pytest.raises(RuntimeTurnError) as caught:
        await runtime.ask("no tool yet")
    assert caught.value.retryable is True
