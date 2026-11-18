"""Exercise the extension points using a test-only CLI and an unrelated output format."""

import asyncio
from dataclasses import replace
from pathlib import Path
import sys
from textwrap import dedent
from types import SimpleNamespace

import pytest

from harness import cli_login, model_discovery, print_cli_hooks, print_cli_profiles
from harness.agent_route import resolve_declared_agent
from harness.config import HarnessConfig
from harness.connection_state_store import ConnectionStateStore
from harness.connections_probe import probe_connection
from harness.execution_resources import DriverInstall
from harness.print_cli_agent import PrintCliJob, PrintCliWorker
from harness.print_cli_events import PrintCliStreamOutcome
from harness.print_cli_profiles import PrintCliLoginSpec, PrintCliProfile, QuotaErrorPattern, SurfaceCliSpec
from harness.runtime.base import RuntimeEvent


class FakeParser:
    def __init__(self):
        self.content = ""

    def feed_line(self, line):
        prefix, self.content = line.rstrip("\r\n").split(":", 1)
        assert prefix == "DONE"
        return [RuntimeEvent(kind="assistant_text", summary=self.content)]

    def finalize(self):
        return PrintCliStreamOutcome(saw_result=True, result_status="SUCCESS", content=self.content)


def fake_models(stdout):
    label, model = stdout.decode().strip().split("|")
    return [{"id": model, "label": label, "name": label}]


def fake_quota(stdout: bytes, *, stderr: bytes) -> print_cli_hooks.ParsedQuota:
    assert stderr == b""
    return {
        "auth": "ok",
        "quota": [{"window": "session", "used_percent": int(stdout)}],
        "last_error": None,
    }


@pytest.fixture
def fake_profile(monkeypatch, request):
    profile = PrintCliProfile(
        id="fakecli",
        # Sharing the provider with agy detects any lookup that silently picks its default.
        provider=getattr(request, "param", "antigravity"),
        binary="fakecli-not-on-path",
        min_version=(1,),
        argv_template=("ask", "{model}", "{prompt}"),
        surfaces={"read": SurfaceCliSpec()},
        settings_flag=None,
        parser="fake_stream",
        login_home_env="FAKE_HOME",
        exit_codes={},
        quota_error_patterns=(QuotaErrorPattern("custom_quota", http_statuses=(429,)),),
        classify_stderr="fake_stderr",
        parse_models="fake_models",
        parse_quota="fake_quota",
        models_command=("catalog",),
        quota_command=("balance",),
        fixed_env={"CLI_MODE": "managed"},
        login_flow="fake_login",
        login=PrintCliLoginSpec(
            command=("signin",),
            url_pattern=r"https://example\.invalid/login",
            code_prompt_pattern=r"Enter demo value",
            cli_timeout_seconds=10,
            success_json_field=None,
        ),
    )
    for module, attr in [
        (print_cli_profiles, "_REGISTRY"),
        (print_cli_hooks, "_parsers"),
        (print_cli_hooks, "_stderr"),
        (print_cli_hooks, "_models"),
        (print_cli_hooks, "_quota"),
        (print_cli_hooks, "_login"),
    ]:
        # Registration itself is part of the test, with registry state restored at teardown.
        monkeypatch.setattr(module, attr, dict(getattr(module, attr)))
    monkeypatch.setattr(
        print_cli_profiles, "PRINT_CLI_PROFILES", print_cli_profiles._REGISTRY,
    )
    print_cli_profiles.register_print_cli_profile(profile)
    print_cli_hooks.register_parser("fake_stream", FakeParser)
    print_cli_hooks.register_stderr_classifier(
        "fake_stderr", lambda stderr: {"http_status": 429} if stderr.strip() == "BUSY" else {},
    )
    print_cli_hooks.register_models_parser("fake_models", fake_models)
    print_cli_hooks.register_quota_parser("fake_quota", fake_quota)
    paste_code = print_cli_hooks.get_login_flow("paste_code")
    print_cli_hooks.register_login_flow("fake_login", replace(
        paste_code, succeeded=lambda spec, code, output: code == 0 and "accepted" in output,
    ))
    return profile


@pytest.fixture
def fake_binary(tmp_path):
    binary = tmp_path / "configured-executable"
    binary.write_text(f"#!{sys.executable}\n" + dedent("""
        import os
        import sys

        action, *args = sys.argv[1:]
        assert os.environ["CLI_MODE"] == "managed"
        assert "PARENT_ONLY" not in os.environ
        if action == "--version":
            print("Fake CLI 1.2")
            sys.exit(0)

        assert "FAKE_HOME" in os.environ
        if action == "ask":
            model, prompt = args
            print(f"DONE:{model}/{prompt}")
            if prompt == "over quota":
                print("BUSY", file=sys.stderr)
                sys.exit(1)
        elif action == "catalog":
            print("Fake Model|fake-model")
        elif action == "balance":
            print("21")
        elif action == "signin":
            print("https://example.invalid/login", flush=True)
            print("Enter demo value", flush=True)
            if input() == "demo-value":
                print("accepted")
        else:
            sys.exit(2)
        """), encoding="utf-8")
    binary.chmod(0o700)
    return binary


@pytest.mark.parametrize(
    ("explicit_profile", "fake_profile"), [(False, "antigravity"), (True, "second-provider")],
    indirect=["fake_profile"],
)
async def test_second_profile_across_host_entry_points(
    tmp_path, monkeypatch, fake_profile, fake_binary, explicit_profile,
):
    home = tmp_path / "login"
    home.mkdir(mode=0o700)
    connection = {"provider": fake_profile.provider, "kind": "subscription", "config_dir": home}
    if explicit_profile:
        connection["profile"] = fake_profile.id
    cfg = HarnessConfig(
        connections={"fake": connection},
        routes={"fake": {
            "driver": "cli.print", "profile": fake_profile.id,
            "connection": "fake", "model": "fake-model",
        }},
        models={"fake": {"route": "fake", "agent": {"place": "host", "surface": "read"}}},
    )
    settings = SimpleNamespace(drivers={"cli.print": DriverInstall(
        cli_binary=Path("/unused/legacy-binary"),
        profile_binaries={"agy": Path("/unused/agy-binary"), fake_profile.id: fake_binary},
    )})
    service = SimpleNamespace(config=settings)
    monkeypatch.setattr(model_discovery, "get_config", lambda: cfg)
    model_discovery.clear_connection_discovery_cache()
    monkeypatch.setenv("CLI_MODE", "parent")
    monkeypatch.setenv("PARENT_ONLY", "fake-secret")

    resolved = resolve_declared_agent(
        "fake", cfg.preset_for("fake"), settings, cfg, resolve_preferences=False, resolve_prompts=False,
    )
    assert resolved.profile == fake_profile.id
    assert resolved.cli_binary == fake_binary
    assert print_cli_profiles.resolve_print_cli_binary(print_cli_profiles.AGY_PROFILE, settings) == Path(
        "/unused/agy-binary",
    )

    job = PrintCliJob(
        profile_id=resolved.profile, cli_binary=resolved.cli_binary, model=resolved.model,
        workspace=tmp_path, login_home=resolved.login_home, surface="read", instructions="",
        prompt="hello", output_contract="text", timeout_seconds=3, grace_seconds=0.2,
        output_limit_bytes=4096, memory_bytes=128 * 1024 * 1024, pids_limit=32, cpus=1.0,
    )
    events = []

    async def started(*args, **kwargs):
        pass

    async def event(kind, payload):
        events.append((kind, payload))

    worker = PrintCliWorker()
    result = await worker.execute(job, asyncio.Event(), on_process_started=started, on_event=event)
    assert result.status == "succeeded"
    assert result.content == b"fake-model/hello"
    assert any(payload.get("summary") == "fake-model/hello" for _, payload in events)
    limited = await worker.execute(
        replace(job, prompt="over quota"), asyncio.Event(), on_process_started=started, on_event=event,
    )
    assert limited.reason == "provider_usage_limit"

    discovered = await model_discovery.discover_models(
        fake_profile.provider, connection="fake", execution_service=service,
    )
    assert discovered["models"] == ["fake-model"]
    assert discovered["source"] == "fakecli_cli_models"
    via_alias = await model_discovery.discover_models(
        fake_profile.provider, preset=cfg.preset_for("fake"), execution_service=service,
    )
    assert via_alias == discovered

    store = ConnectionStateStore()
    state = await probe_connection("fake", cfg=cfg, execution_service=service, store=store)
    assert state["auth"] == "ok"
    assert state["cli_version"] == "Fake CLI 1.2"
    assert state["quota"][0]["used_percent"] == 21
    assert state["quota_source"] == "print_cli_usage"

    try:
        session = await cli_login.start_cli_login_session("fake", cfg=cfg, execution_service=service)
        assert session["url"] == "https://example.invalid/login"
        result = await cli_login.submit_cli_login_code(
            "fake", session["session_id"], "demo-value", cfg=cfg, execution_service=service, state_store=store,
        )
        assert result == {"state": "completed"}
    finally:
        await cli_login.shutdown_cli_login_sessions()


async def test_profile_without_quota_hook_reports_unknown(tmp_path, fake_profile, fake_binary):
    profile = replace(fake_profile, id="fake-no-quota", parse_quota=None)
    print_cli_profiles.register_print_cli_profile(profile)
    cfg = HarnessConfig(connections={"fake": {
        "provider": profile.provider, "kind": "subscription", "profile": profile.id, "config_dir": tmp_path,
    }})
    service = SimpleNamespace(config=SimpleNamespace(drivers={"cli.print": DriverInstall(
        profile_binaries={profile.id: fake_binary},
    )}))
    state = await probe_connection("fake", cfg=cfg, execution_service=service, store=ConnectionStateStore())
    assert state["auth"] == "unknown"
    assert state["quota"] == []
    assert state["quota_source"] is None
    assert state["last_error"] is None


def test_route_rejects_different_profile_for_same_provider(tmp_path, fake_profile):
    with pytest.raises(ValueError, match="cli.print profile"):
        HarnessConfig(
            connections={"fake": {
                "provider": fake_profile.provider,
                "kind": "subscription",
                "profile": "agy",
                "config_dir": tmp_path,
            }},
            routes={"fake": {
                "driver": "cli.print", "profile": fake_profile.id,
                "connection": "fake", "model": "fake-model",
            }},
        )
