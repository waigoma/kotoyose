"""K2 login and quota through the real localhost TLS child link."""

import asyncio
import json
import os
from pathlib import Path
import signal
import sys
from textwrap import dedent
from types import SimpleNamespace

import httpx
import pytest
import yaml
from fastapi import FastAPI

from kotoyose import child_ops, cli_login, config, connections_probe
from kotoyose.auth import require_basic_auth
from kotoyose.child_client import ChildSession, child_session, enroll_child
from kotoyose.child_identity import load_policy
from kotoyose.child_protocol import LOGIN_MESSAGE_LIMIT, QUOTA_WINDOW_LIMIT, decode_frame, encode_frame
from kotoyose.child_relay import ChildStream, ChildStreamError, fetch_child_quota
from kotoyose.child_server import ChildHub
from kotoyose.config import HarnessConfig
from kotoyose.connection_state_store import ConnectionStateStore
from kotoyose.routes import admin_settings

pytestmark = pytest.mark.skipif(sys.platform != "linux", reason="Runs fake CLI processes in Linux PTYs")


@pytest.fixture
async def hub(tmp_path):
    host = ChildHub(tmp_path / "host")
    await host.start("127.0.0.1", 0)
    try:
        yield host
    finally:
        await cli_login.shutdown_cli_login_sessions()
        await host.stop()


@pytest.fixture
async def child_home(hub, tmp_path):
    home = tmp_path / "child"
    await enroll_child(hub.issue_enrollment_code(f"127.0.0.1:{hub.port}"), home, name="box")
    return home


def allow_logins(home, *providers):
    path = home / "policy.json"
    policy = json.loads(path.read_text())
    policy["logins"] = list(providers)
    path.write_text(json.dumps(policy))


def child_config(provider="claude", **fields):
    return HarnessConfig(connections={"sub": {
        "provider": provider, "kind": "subscription", "on": "child:box",
        "data_policy": "no_training", **fields,
    }})


@pytest.fixture
def fake_cli(tmp_path, monkeypatch):
    home = tmp_path / "os-home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(home / ".claude"))
    monkeypatch.setattr(cli_login, "resolve_print_cli_binary", fail_host_launch)
    monkeypatch.setattr(connections_probe, "resolve_connection_cli_binary", fail_host_launch)

    def install(source):
        binary = tmp_path / "fake-cli"
        binary.write_text(f"#!{sys.executable}\n" + dedent(source))
        binary.chmod(0o700)
        monkeypatch.setattr(child_ops, "resolve_child_binary", lambda *_: binary)
    return home, install


def fail_host_launch(*_args, **_kwargs):
    pytest.fail("The host tried to resolve a child CLI locally")


async def test_console_login_and_quota_online_then_offline(hub, child_home, fake_cli, monkeypatch):
    _, install = fake_cli
    install("""
        import json
        import os
        import sys

        assert "CLAUDE_CONFIG_DIR" not in os.environ
        args = sys.argv[1:]
        if args == ["auth", "login", "--claudeai"]:
            assert sys.stdin.isatty()
            print("Go to https://claude.ai@unexpected.invalid/authorize")
            print("Go to https://claude.ai/authorize?state=fake")
            print("sk-ant-oat-never-relay", flush=True)
            assert input() == "fake-code"
        elif args == ["auth", "status", "--json"]:
            print(json.dumps({"loggedIn": True, "subscriptionType": "Pro", "email": "private@example.invalid"}))
        elif args == ["-p", "/usage", "--output-format", "json"]:
            print(json.dumps({"result": "Current session: 24% used · resets 11:05pm (UTC)"}))
        else:
            sys.exit(2)
    """)
    allow_logins(child_home, "ClAuDe")
    cfg = child_config("anthropic")
    store = ConnectionStateStore()
    app = FastAPI()
    app.include_router(admin_settings.router)
    app.dependency_overrides[require_basic_auth] = lambda: None
    app.state.connection_state_store = store
    monkeypatch.setattr(admin_settings, "get_config", lambda: cfg)
    frames = []
    send = ChildSession.send_frame

    async def record(session, stream, kind, payload):
        frames.append((kind, payload))
        await send(session, stream, kind, payload)

    monkeypatch.setattr(ChildSession, "send_frame", record)
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as client:
        async with child_session(child_home):
            start = await client.post("/admin/connections/sub/cli-login")
            assert start.status_code == 200, start.text
            login = start.json()
            assert login["state"] == "waiting_for_code"
            assert login["url"] == "https://claude.ai/authorize?state=fake"
            submit = await client.post(
                f"/admin/connections/sub/cli-login/{login['session_id']}/code", json={"code": "fake-code"},
            )
            assert submit.json() == {"state": "completed"}
            rows = (await client.get("/admin/connections")).json()["connections"]
            state = rows[0]["state"]
            assert state["quota"][0]["used_percent"] == 24
            assert state["quota_source"] == "claude_cli_usage"
            assert state["auth"] == "ok"
        async with asyncio.timeout(2):
            while hub.live_for("box") is not None:
                await asyncio.sleep(0.01)
        rows = (await client.get("/admin/connections")).json()["connections"]
        assert rows[0]["state"]["quota"] == []
        offline = await connections_probe.probe_connection("sub", cfg=cfg, store=store)
        for key in ("auth", "plan", "quota", "quota_source", "expires_at"):
            assert offline[key] == state[key]
        assert offline["checked_at"] > state["checked_at"]
        assert "offline" in offline["last_error"]
    wire = repr(frames)
    for private in ("sk-ant-oat-never-relay", "private@example.invalid", "unexpected.invalid", "fake-code"):
        assert private not in wire


async def test_policy_and_pinned_argv_refusals(child_home, monkeypatch):
    def unexpected(*_):
        pytest.fail("A refused command resolved a child binary")

    monkeypatch.setattr(child_ops, "resolve_child_binary", unexpected)
    path = child_home / "policy.json"
    policy = json.loads(path.read_text())
    path.write_text(json.dumps({**policy, "adapters": ["claude.agent-sdk"]}))
    async with child_session(child_home):
        with pytest.raises(cli_login.CliLoginStartupError, match="refused by child policy"):
            await cli_login.start_cli_login_session("sub", cfg=child_config())
        with pytest.raises(ChildStreamError, match="quota refused by child policy"):
            await fetch_child_quota("box", "claude", None, 2)
        allow_logins(child_home, "claude")
        for kind, payload in (
            ("login", {"flow": "paste_code", "command": ["setup-token"]}),
            ("login", {"flow": "device_code", "command": ["auth", "login", "--claudeai"]}),
            ("quota", {"command": ["-p", "arbitrary prompt", "--output-format", "json"]}),
        ):
            stream = ChildStream("box")
            try:
                await stream.send(kind, {"provider": "claude", **payload})
                with pytest.raises(ChildStreamError, match="does not match the pinned profile"):
                    await asyncio.wait_for(stream.receive(f"{kind}_output", f"{kind}_result"), 2)
            finally:
                await stream.close(f"{kind}_cancel")


async def test_host_rechecks_the_url_from_the_child(child_home, fake_cli, monkeypatch):
    _, install = fake_cli
    install("""
        print("https://claude.ai/authorize", flush=True)
        input()
    """)
    allow_logins(child_home, "claude")
    send = ChildSession.send_frame

    async def change_url(session, stream, kind, payload):
        if kind == "login_output":
            payload = {**payload, "url": "https://claude.ai@unexpected.invalid/authorize"}
        await send(session, stream, kind, payload)

    monkeypatch.setattr(ChildSession, "send_frame", change_url)
    async with child_session(child_home):
        with pytest.raises(cli_login.CliLoginStartupError, match="approved sign-in URL"):
            await cli_login.start_cli_login_session("sub", cfg=child_config())


@pytest.mark.parametrize("action", ["cancel", "disconnect", "cap"])
async def test_login_stops_process_group_and_descendants(hub, child_home, fake_cli, monkeypatch, action):
    home, install = fake_cli
    install("""
        import os
        from pathlib import Path
        import subprocess
        import sys
        import time

        descendant = subprocess.Popen(
            [sys.executable, "-c", "import time; time.sleep(30)"], process_group=0,
        )
        (Path.home() / "pids").write_text(f"{os.getpid()} {descendant.pid}")
        print("https://claude.ai/authorize", flush=True)
        time.sleep(30)
    """)
    allow_logins(child_home, "claude")
    if action == "cap":
        monkeypatch.setattr(child_ops, "LOGIN_CAP_SECONDS", 0.5)
    async with child_session(child_home):
        login = await cli_login.start_cli_login_session("sub", cfg=child_config())
        sid = login["session_id"]
        pids = [int(item) for item in (home / "pids").read_text().split()]
        if action == "cancel":
            assert (await cli_login.cancel_cli_login_session("sub", sid))["state"] == "cancelled"
        elif action == "disconnect":
            await hub.disconnect("box")
        async with asyncio.timeout(3):
            while any(process_running(pid) for pid in pids):
                await asyncio.sleep(0.02)
            while (state := await cli_login.get_cli_login_status("sub", sid))["state"] == "waiting_for_code":
                await asyncio.sleep(0.02)
        if action == "disconnect":
            assert state["state"] == "failed" and "link closed" in state["error"]
        if action == "cap":
            assert (state["state"], state["error"]) == ("expired", "Login session expired")


def process_running(pid):
    try:
        return Path(f"/proc/{pid}/stat").read_text().split(") ", 1)[1][0] != "Z"
    except FileNotFoundError:
        return False


async def test_device_login_and_pinned_quota_rpc(child_home, fake_cli):
    home, install = fake_cli
    install("""
        import json
        from pathlib import Path
        import sys
        import time

        args = sys.argv[1:]
        if args == ["login", "--device-auth"]:
            print("Use https://auth.x.ai/device")
            print("Code: AbC1-2deF", flush=True)
            while not (Path.home() / "signed-in").exists():
                time.sleep(0.01)
        elif args == ["models"]:
            assert (Path.home() / "signed-in").exists()
            print("grok-build-0.1")
        else:
            assert args == ["agent", "stdio"]
            for method, result in (
                ("initialize", {}),
                ("_x.ai/billing", {"config": {
                    "creditUsagePercent": 25,
                    "currentPeriod": {"type": "USAGE_PERIOD_TYPE_WEEKLY", "end": "2026-12-01T00:00:00Z"},
                }}),
            ):
                request = json.loads(input())
                assert request["method"] == method
                print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
    """)
    allow_logins(child_home, "grok")
    cfg = child_config("grok", profile="grok")
    async with child_session(child_home):
        login = await cli_login.start_cli_login_session("sub", cfg=cfg)
        assert (login["flow"], login["state"], login["user_code"]) == (
            "device_code", "waiting_for_browser", "AbC1-2deF",
        )
        (home / "signed-in").touch()
        async with asyncio.timeout(3):
            while (state := await cli_login.get_cli_login_status("sub", login["session_id"]))[
                "state"
            ] == "waiting_for_browser":
                await asyncio.sleep(0.02)
        assert state["state"] == "completed"
        quota = await connections_probe.probe_connection("sub", cfg=cfg, store=ConnectionStateStore())
        assert quota["quota_source"] == "grok_acp_billing"
        assert quota["quota"][0]["used_percent"] == 25


async def test_windows_refuses_pty_but_runs_quota(child_home, fake_cli, monkeypatch):
    _, install = fake_cli
    install("""
        import sys

        assert not sys.stdin.isatty()
        if sys.argv[1:] == ["auth", "status", "--json"]:
            print('{"loggedIn": true}')
        else:
            assert sys.argv[1:] == ["-p", "/usage", "--output-format", "json"]
            print('{"result": "Current session: 31% used · resets 11:05pm (UTC)"}')
    """)
    monkeypatch.setattr(child_ops, "sys", SimpleNamespace(platform="win32"))
    allow_logins(child_home, "anthropic")
    async with child_session(child_home):
        with pytest.raises(cli_login.CliLoginStartupError, match="Windows child does not support login relay"):
            await cli_login.start_cli_login_session("sub", cfg=child_config())
        state = await connections_probe.probe_connection("sub", cfg=child_config(), store=ConnectionStateStore())
        assert state["quota"][0]["used_percent"] == 31


@pytest.mark.parametrize("logins", [None, "claude", ["claude", "CLAUDE"], ["bad provider"], [1]])
def test_policy_rejects_invalid_login_list(tmp_path, logins):
    path = tmp_path / "policy.json"
    base = {"workspace_roots": [], "adapters": [], "mcp": {}}
    path.write_text(json.dumps(base))
    assert load_policy(path).logins == ()
    path.write_text(json.dumps({**base, "logins": logins}))
    with pytest.raises(ValueError, match="logins"):
        load_policy(path)


@pytest.mark.parametrize(("stream", "kind", "payload"), [
    (0, "quota_cancel", {}),
    (1, "login", {"provider": "claude", "flow": [], "command": ["auth"]}),
    (1, "login", {"provider": "claude", "flow": "paste_code", "command": ["a" * 129]}),
    (1, "login_input", {"code": "line\nbreak"}),
    (1, "login_input", {"code": "a" * 513}),
    (1, "login_output", {"url": "a" * 4097}),
    (1, "login_exit", {"returncode": 0, "success": "true"}),
    (1, "quota_result", {"auth": "ok", "quota": [{"window": "5h", "used_percent": float("nan")}]}),
])
def test_child_frame_constraints(stream, kind, payload):
    with pytest.raises(ValueError):
        decode_frame(encode_frame(stream, kind, payload))


async def test_codex_quota_uses_official_sdk_without_reading_auth(child_home, fake_cli, monkeypatch):
    import openai_codex

    home, install = fake_cli
    codex_home = home / "custom-codex-home"
    codex_home.mkdir()
    monkeypatch.setenv("CODEX_HOME", str(codex_home))
    install("""
        import os
        from pathlib import Path
        import sys

        assert os.environ["CODEX_HOME"] == str(Path.home() / "custom-codex-home")
        assert sys.argv[1:] == ["--version"]
        (Path.home() / "version-checked").touch()
        print("codex-cli 1.2.3")
    """)
    monkeypatch.setattr(connections_probe, "read_subscription_expiry", fail_host_launch)

    class Sdk:
        def __init__(self, config):
            self._client = self
            assert config.env["CODEX_HOME"] == str(codex_home)
            assert f"CODEX_HOME={codex_home}" in config.launch_args_override
            assert config.launch_args_override[-3:] == ("app-server", "--listen", "stdio://")

        async def account(self, *, refresh_token):
            assert not refresh_token
            return SimpleNamespace(account=SimpleNamespace(plan_type="plus"))

        async def request(self, method, params, *, response_model):
            assert method == "account/rateLimits/read" and params is None
            return SimpleNamespace(rate_limits=SimpleNamespace(primary=SimpleNamespace(used_percent=36)))

        async def models(self, *, include_hidden):
            assert not include_hidden

        async def close(self):
            pass

    monkeypatch.setattr(openai_codex, "AsyncCodex", Sdk)
    allow_logins(child_home, "codex")
    async with child_session(child_home):
        state = await connections_probe.probe_connection(
            "sub", cfg=child_config("codex"), store=ConnectionStateStore(), force_refresh=True,
        )
        assert state["quota_source"] == "official_rpc"
        assert state["quota"][0]["used_percent"] == 36
        assert (home / "version-checked").exists()


async def test_browser_login_requires_successful_child_status(child_home, fake_cli):
    _, install = fake_cli
    install("""
        import os
        import sys

        if sys.argv[1:] == ["login"]:
            assert os.environ["NO_OPEN_BROWSER"] == "1"
            print("https://cursor.com/login", flush=True)
        else:
            assert sys.argv[1:] == ["status", "--format", "json"]
            print('{"authenticated": false}')
            sys.exit(1)
    """)
    allow_logins(child_home, "cursor")
    async with child_session(child_home):
        login = await cli_login.start_cli_login_session("sub", cfg=child_config("cursor", profile="cursor"))
        assert login["flow"] == "browser_wait"
        async with asyncio.timeout(3):
            while (state := await cli_login.get_cli_login_status("sub", login["session_id"]))[
                "state"
            ] == "waiting_for_browser":
                await asyncio.sleep(0.02)
        assert state["state"] == "failed"
        assert "did not confirm sign-in" in state["error"]


async def test_pty_spawn_survives_repeated_cancellation(tmp_path, monkeypatch):
    spawn_started = asyncio.Event()
    finish_spawn = asyncio.Event()
    fd, writer = os.pipe()
    os.close(writer)
    events = []

    async def spawn(*args, **kwargs):
        spawn_started.set()
        await finish_spawn.wait()
        return SimpleNamespace(pid=123, returncode=None, wait=wait), fd

    async def wait():
        events.append("wait")
        with pytest.raises(OSError):
            os.fstat(fd)

    monkeypatch.setattr(cli_login, "spawn_pty_process", spawn)
    monkeypatch.setattr(child_ops.os, "killpg", lambda pid, sig: events.append((pid, sig)))
    monkeypatch.setattr(child_ops, "kill_session", lambda pid: events.append(("session", pid)))
    session = SimpleNamespace(cli_binary=tmp_path / "fake", temp_cwd=tmp_path)

    async def login():
        async with child_ops.ChildOps._pty(session, ("login",), {}):
            pytest.fail("A cancelled spawn entered the PTY context")

    task = asyncio.create_task(login())
    try:
        await spawn_started.wait()
        for _ in range(2):
            task.cancel()
            await asyncio.sleep(0)
        finish_spawn.set()
        async with asyncio.timeout(2):
            with pytest.raises(asyncio.CancelledError):
                await task
        assert events == [(123, signal.SIGKILL), ("session", 123), "wait"]
    finally:
        finish_spawn.set()
        await asyncio.gather(task, return_exceptions=True)
        if not events:
            os.close(fd)


def test_reaped_process_is_never_signalled(monkeypatch):
    def unexpected(*_):
        pytest.fail("Attempted to signal a reaped process")

    monkeypatch.setattr(child_ops.os, "killpg", unexpected)
    monkeypatch.setattr(child_ops, "kill_session", unexpected)
    child_ops.ChildOps._kill_process_session(SimpleNamespace(pid=123, returncode=0))


async def test_busy_child_replies_to_login_and_quota(child_home, monkeypatch):
    started = asyncio.Event()
    unblock = asyncio.Event()
    monkeypatch.setattr(child_ops, "_REQUEST_LIMIT", 1)

    async def hold_quota(ops, stream, payload):
        started.set()
        await unblock.wait()
        await ops._send(stream, "quota_result", {"auth": "ok", "quota": []})

    monkeypatch.setattr(child_ops.ChildOps, "_quota", hold_quota)
    async with child_session(child_home):
        async with asyncio.timeout(3):
            pending = asyncio.create_task(fetch_child_quota("box", "claude", None, 3))
            try:
                await started.wait()
                for kind, payload in (
                    ("login", {"flow": "paste_code", "command": ["auth", "login", "--claudeai"]}),
                    ("quota", {"command": ["-p", "/usage", "--output-format", "json"]}),
                ):
                    stream = ChildStream("box")
                    try:
                        await stream.send(kind, {"provider": "claude", **payload})
                        with pytest.raises(ChildStreamError, match="^child busy$"):
                            await stream.receive(f"{kind}_result")
                    finally:
                        await stream.close(f"{kind}_cancel")
            finally:
                unblock.set()
                assert await pending == {"auth": "ok", "quota": []}


@pytest.mark.parametrize(("kind", "payload"), [
    ("login_error", {"message": ""}),
    ("login_error", {"message": "x" * (LOGIN_MESSAGE_LIMIT + 1)}),
    ("login_exit", {"returncode": 1_000_000, "success": False}),
    ("quota_result", {"auth": "invalid", "quota": []}),
])
async def test_child_sends_a_valid_error_for_invalid_output(tmp_path, kind, payload):
    frames = []

    async def send(stream, response, body):
        frames.append(decode_frame(encode_frame(stream, response, body)))

    await child_ops.ChildOps(tmp_path, send)._send(1, kind, payload)
    operation = kind.split("_", 1)[0]
    assert [(frame.kind, frame.payload) for frame in frames] == [
        (f"{operation}_error", {"message": f"{operation} failed"}),
    ]


async def test_invalid_frames_in_both_directions_keep_the_link_open(hub, child_home, monkeypatch):
    async def quota(ops, stream, payload):
        await ops._send(stream, "quota_result", child_ops._public_quota({
            "auth": "ok",
            "quota": [{"window": "x" * 65, "label": "y" * 201, "used_percent": 24}],
        }))

    monkeypatch.setattr(child_ops.ChildOps, "_quota", quota)
    async with child_session(child_home) as session:
        live = hub.live_for("box")
        async with live.lock:
            await live.ws.send(encode_frame(1, "login_input", {"code": ""}))
            await live.ws.send("[" * 2000 + "0" + "]" * 2000)
        await session.send_frame(1, "login_error", {"message": ""})
        result = await fetch_child_quota("box", "claude", None, 2)
        [item] = result["quota"]
        assert item["window"] == "x" * QUOTA_WINDOW_LIMIT
        assert item["label"] == "y" * LOGIN_MESSAGE_LIMIT


@pytest.mark.parametrize("failure", [TimeoutError(), {
    "auth": "unknown", "quota": [], "plan": None, "last_error": "quota unavailable",
}])
async def test_child_quota_errors_preserve_the_last_good_result(monkeypatch, failure):
    async def fetch(*args):
        if isinstance(failure, TimeoutError):
            raise failure
        return failure

    monkeypatch.setattr("kotoyose.child_relay.fetch_child_quota", fetch)
    store = ConnectionStateStore()
    previous = await store.upsert(
        "sub", auth="ok", plan="Pro", quota=[{"window": "5h", "used_percent": 24}],
        quota_source="claude_cli_usage", checked_at="2026-01-01T00:00:00+00:00",
    )
    state = await connections_probe.probe_connection("sub", cfg=child_config(), store=store)
    assert state == {
        **previous, "checked_at": state["checked_at"],
        "last_error": "child quota timed out" if isinstance(failure, TimeoutError) else "quota unavailable",
    }
    assert state["checked_at"] > previous["checked_at"]


async def test_console_put_persists_child_on(tmp_path, monkeypatch):
    path = tmp_path / "test-connections.yaml"
    monkeypatch.setenv("KOTOYOSE_CONFIG", str(path))
    monkeypatch.setattr(config, "_config", child_config())
    app = FastAPI()
    app.include_router(admin_settings.router)
    app.dependency_overrides[require_basic_auth] = lambda: None
    app.state.connection_state_store = ConnectionStateStore()

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as client:
        response = await client.put("/admin/connections/sub", json={
            "provider": "claude", "kind": "subscription", "data_policy": "no_training",
            "on": "child:other", "show_quota": False,
        })
        assert response.status_code == 200, response.text
        assert response.json()["connection"]["on"] == "child:other"
    assert config.get_config().connections["sub"].on == "child:other"
    saved = yaml.safe_load(path.read_text())["connections"]["sub"]
    assert (saved["on"], saved["show_quota"]) == ("child:other", False)
