"""plugin registry (ahs.plugin/1): builtin は同じ registry を通り、外部 plugin は grant と digest で絞る。"""

from __future__ import annotations

import json
import sys
from datetime import datetime, timezone
from pathlib import Path

import pytest
from fastapi import FastAPI
from fastapi.testclient import TestClient
from pydantic import ValidationError

from harness.agent_sanction import route_sanction, sanction_reasons
from harness.agent_spec import DRIVERS, driver_manifest, driver_name_for_provider
from harness.config import AgentRoute, AliasAgent, Connection, HarnessConfig, ModelPreset
from harness.execution_resources import NativeExecutionConfig
from harness.plugins import (
    BUILTIN_PLUGIN, DriverCapabilities, DriverDecl, GrantScope, PluginGrant, PluginManifest, RouterDecl, manifest_digest,
    registry,
)
registry_module = sys.modules["harness.plugins.registry"]
from harness.plugins.registry import DiscoveredPlugin
from harness.pool_strategies import PoolCandidate, PoolContext, first_available, get_strategy, strategy_names
from harness.routes import models_api
from harness.session import RUNTIME_PROVIDER_REGISTRY

NOW = datetime(2026, 11, 14, 12, 0, tzinfo=timezone.utc)
ROOT = Path(__file__).resolve().parent.parent


class FakeSession:
    provider = "fakeprov"

    def __init__(self, preset, cwd, session_id, headers):
        self.preset, self.cwd, self.session_id = preset, cwd, session_id

    async def disconnect(self) -> None:
        return None

    async def ask(self, prompt):
        raise NotImplementedError

    async def stream(self, prompt):
        yield "ok"


def reverse(candidates, context):
    return list(reversed(first_available(candidates, context)))


def make_manifest(**over) -> PluginManifest:
    fields = dict(
        name="acme", version="1.0.0",
        drivers=(DriverDecl(driver="fake.host", provider="fakeprov", session_factory=FakeSession, official=True,
                            official_interfaces=("fake-sdk",),
                            capabilities=DriverCapabilities(images=True, structured_output=True)),),
        routers=(RouterDecl("reverse", reverse),),
    )
    fields.update(over)
    return PluginManifest(**fields)


def grant_for(manifest: PluginManifest, **scope) -> PluginGrant:
    base = {"places": ["host"], "max_surface": "none", "drivers": ["fake.host"], "routers": ["reverse"]}
    base.update(scope)
    return PluginGrant(version=manifest.version, manifest_digest=manifest_digest(manifest), grant=GrantScope(**base))


@pytest.fixture
def installed(monkeypatch):
    """インストール済みの plugin を差し替える。pip は使わない。"""
    plugins: list[PluginManifest] = []
    registry.reset_plugins()
    monkeypatch.setattr(
        registry_module, "discover_entry_points",
        lambda: [DiscoveredPlugin(m.name, lambda m=m: m) for m in plugins],
    )
    yield plugins
    registry.reset_plugins()


def reasons() -> list[str]:
    return [item["reason"] for item in registry.warnings]


def cand(alias: str, provider="claude") -> PoolCandidate:
    return PoolCandidate(alias, "p", provider, "d", "available", None, None)


# --- builtin ---------------------------------------------------------------

def test_builtins_are_registered_as_ahs_builtin():
    listing = registry.listing()
    drivers = {row["driver"]: row for row in listing["drivers"]}
    assert [row.driver for row in DRIVERS] == list(drivers)[:len(DRIVERS)]
    assert all(row["plugin"] == BUILTIN_PLUGIN and row["builtin"] for row in drivers.values())
    assert {row["name"] for row in listing["routers"] if row["builtin"]} >= {"first_available", "balanced"}
    assert set(RUNTIME_PROVIDER_REGISTRY) >= {"codex", "cursor", "gemini", "antigravity"}
    assert driver_manifest("codex.app-server") is DRIVERS[1]
    assert driver_name_for_provider("antigravity", interface="sdk") == "antigravity.sdk"
    assert registry.runtime_provider("codex") is RUNTIME_PROVIDER_REGISTRY["codex"]


def test_no_grants_means_nothing_loaded(installed):
    installed.append(make_manifest())
    registry.load_plugins({})
    assert not registry.has_driver("fake.host") and "reverse" not in strategy_names()


# --- trust -----------------------------------------------------------------

def test_ungranted_plugin_is_ignored(installed):
    installed.append(make_manifest())
    other = make_manifest(name="other")
    registry.load_plugins({"other": grant_for(other)})  # acme は列挙されても、grant に無い
    assert not registry.has_driver("fake.host")
    assert reasons() == ["not_installed"]


def test_version_mismatch_is_skipped_with_warning(installed):
    manifest = make_manifest()
    installed.append(make_manifest(version="1.1.0"))
    registry.load_plugins({"acme": grant_for(manifest)})
    assert not registry.has_driver("fake.host")
    assert reasons() == ["version_mismatch"] and "1.1.0" in registry.warnings[0]["detail"]


def test_widened_declaration_changes_digest_and_is_skipped(installed):
    granted = make_manifest()
    wider = make_manifest(routers=(RouterDecl("reverse", reverse), RouterDecl("extra", reverse)))
    installed.append(wider)
    registry.load_plugins({"acme": grant_for(granted)})
    assert reasons() == ["digest_mismatch"] and not registry.has_driver("fake.host")
    assert "extra" not in strategy_names()


def test_effective_capability_is_declaration_intersect_grant(installed):
    two = DriverDecl(driver="fake.two", provider="fakeprov2", session_factory=FakeSession)
    manifest = make_manifest(drivers=make_manifest().drivers + (two,),
                             routers=(RouterDecl("reverse", reverse), RouterDecl("unlisted", reverse)))
    installed.append(manifest)
    registry.load_plugins({"acme": grant_for(manifest)})
    assert registry.has_driver("fake.host") and not registry.has_driver("fake.two")
    assert "fakeprov2" not in registry.runtime_providers
    assert "reverse" in strategy_names() and "unlisted" not in strategy_names()
    assert {"driver_not_granted", "router_not_granted"} <= set(reasons())


def test_place_outside_grant_is_dropped(installed):
    manifest = make_manifest()
    installed.append(manifest)
    registry.load_plugins({"acme": grant_for(manifest, places=["isolated"])})
    assert not registry.has_driver("fake.host") and "driver_no_granted_place" in reasons()
    assert registry.has_driver("claude.agent-sdk")


def test_omitted_allow_lists_grant_nothing(installed):
    manifest = make_manifest()
    installed.append(manifest)
    registry.load_plugins({"acme": grant_for(manifest, drivers=None, routers=None)})
    assert not registry.has_driver("fake.host") and "reverse" not in strategy_names()


# --- declaration rules -----------------------------------------------------

@pytest.mark.parametrize("make, needle", [
    (lambda: make_manifest(surfaces=("read",)), "TODO: surface plugins"),
    (lambda: make_manifest(drivers=(DriverDecl("fake.host", "fakeprov", FakeSession, places=("host", "isolated")),)),
     "TODO: isolated launch plans"),
    (lambda: make_manifest(drivers=(DriverDecl("codex.app-server", "fakeprov", FakeSession),)), "already owned"),
    (lambda: make_manifest(drivers=(DriverDecl("fake.host", "cursor", FakeSession),)), "already owned"),
    (lambda: make_manifest(routers=(RouterDecl("balanced", reverse),)), "already owned"),
    (lambda: make_manifest(name=BUILTIN_PLUGIN), "reserved"),
])
def test_invalid_declarations_reject_the_whole_plugin(installed, make, needle):
    manifest = make()
    installed.append(manifest)
    registry.load_plugins({manifest.name: grant_for(manifest, drivers=["fake.host", "codex.app-server"],
                                                    routers=["reverse", "balanced"])})
    assert reasons() == ["rejected"] and needle in registry.warnings[0]["detail"]
    assert not registry.has_driver("fake.host") and "reverse" not in strategy_names()
    assert driver_manifest("codex.app-server") is DRIVERS[1]


def test_second_plugin_cannot_take_an_owned_id(installed):
    first = make_manifest()
    second = make_manifest(name="rival")
    installed.extend([first, second])
    registry.load_plugins({"acme": grant_for(first), "rival": grant_for(second)})
    assert registry.driver_entry("fake.host").plugin == "acme"
    assert reasons() == ["rejected"] and registry.warnings[0]["plugin"] == "rival"


def test_digest_ignores_callables_and_is_stable():
    assert manifest_digest(make_manifest()) == manifest_digest(make_manifest(routers=(RouterDecl("reverse", first_available),)))
    assert manifest_digest(make_manifest()) != manifest_digest(make_manifest(version="2"))


def test_grant_shape_is_part_of_execution_json():
    manifest = make_manifest()
    grant = grant_for(manifest).model_dump(mode="json")
    assert set(grant) == {"version", "manifest_digest", "grant"}
    with pytest.raises(ValidationError):
        PluginGrant.model_validate({**grant, "extra": 1})
    fixture = json.loads((ROOT / "tests/fixtures/agent_resolution/execution.json").read_text())
    config = NativeExecutionConfig.model_validate({**fixture, "plugins": {"acme": grant}})
    assert config.plugins["acme"].grant.drivers == ["fake.host"]
    assert "plugins" not in NativeExecutionConfig.model_validate(fixture).model_dump(mode="json")


def test_grants_are_read_from_execution_json_once(installed, monkeypatch, tmp_path):
    manifest = make_manifest()
    installed.append(manifest)
    path = tmp_path / "execution.json"
    path.write_text(json.dumps({"plugins": {"acme": grant_for(manifest).model_dump(mode="json"),
                                            "bad": {"version": 1}}}))
    monkeypatch.setenv("HARNESS_EXECUTION_CONFIG", str(path))
    registry.reset_plugins(loaded=False)
    assert registry.has_driver("fake.host")
    assert reasons() == ["invalid_grant"]


# --- behaviour of a granted plugin ------------------------------------------

def _config(driver="fake.host", **route) -> HarnessConfig:
    provider = driver.split(".", 1)[0] + "prov" if driver in ("fake.host", "loose.host") else "claude"
    return HarnessConfig(
        connections={"k": Connection(provider=provider, kind="api_key", data_policy="no_training", secret="env:K")},
        routes={"r": AgentRoute(driver=driver, model="fake-1", connection="k", **route)},
        models={"m": ModelPreset(cwd="/tmp", route="r", execution="direct", agent=AliasAgent(place="host", surface="write"))},
    )


def test_unknown_driver_is_rejected_until_plugin_is_granted(installed):
    with pytest.raises(ValidationError, match="unknown driver"):
        _config()
    manifest = make_manifest()
    installed.append(manifest)
    registry.load_plugins({"acme": grant_for(manifest)})
    assert _config().routes["r"].driver == "fake.host"


def test_plugin_host_driver_runs_through_its_session(installed):
    manifest = make_manifest()
    installed.append(manifest)
    registry.load_plugins({"acme": grant_for(manifest)})
    config = _config()
    preset = config.preset_for("m")
    assert preset.provider == "fakeprov" and preset.model == "fake-1"
    session = registry.runtime_provider(preset.provider).builder(preset, "/tmp", "sess-1", None)
    assert isinstance(session, FakeSession) and session.session_id == "sess-1"
    manifest_row = driver_manifest("fake.host")
    assert manifest_row.places == frozenset({"host"}) and manifest_row.allows_direct_output_schema
    assert not any(cell.admitted for cell in manifest_row.surfaces)


def test_plugin_router_is_usable_by_a_pool_alias(installed):
    manifest = make_manifest()
    installed.append(manifest)
    registry.load_plugins({"acme": grant_for(manifest)})
    conns = {n: {"provider": "claude", "kind": "api_key", "data_policy": "no_training", "secret": f"env:{n}"} for n in ("a", "b")}
    routes = {n: {"driver": "claude.agent-sdk", "model": "claude-x", "connection": n} for n in ("a", "b")}
    agent = {"place": "isolated", "surface": "write"}
    config = HarnessConfig.model_validate({
        "connections": conns,
        "routes": routes,
        "models": {"m-a": {"route": "a", "agent": agent}, "m-b": {"route": "b", "agent": agent},
                   "pool": {"candidates": ["m-a", "m-b"], "policy": "reverse"}},
    })
    assert config.pools["pool"].policy == "reverse"
    ordered = get_strategy("reverse")([cand("m-a"), cand("m-b")], PoolContext("pool", frozenset(), NOW))
    assert [item.alias for item in ordered] == ["m-b", "m-a"]


def test_plugin_image_capability_feeds_pool_requires(installed):
    manifest = make_manifest()
    installed.append(manifest)
    ctx = PoolContext("pool", frozenset({"images"}), NOW)
    assert first_available([cand("x", "fakeprov")], ctx) == []
    registry.load_plugins({"acme": grant_for(manifest)})
    assert [item.alias for item in first_available([cand("x", "fakeprov")], ctx)] == ["x"]


# --- sanction --------------------------------------------------------------

def test_plugin_driver_sanction_follows_the_declared_official_flag(installed):
    official = make_manifest()
    unofficial = make_manifest(name="loose", drivers=(DriverDecl("loose.host", "looseprov", FakeSession),),
                               routers=())
    installed.extend([official, unofficial])
    registry.load_plugins({"acme": grant_for(official),
                           "loose": grant_for(unofficial, drivers=["loose.host"], routers=None)})
    assert sanction_reasons("fake.host", "fake-1", None) == []
    assert sanction_reasons("loose.host", "fake-1", None) == ["unofficial_plugin_driver"]
    config = HarnessConfig(
        connections={
            "ok-conn": Connection(provider="fakeprov", kind="api_key", data_policy="no_training", secret="env:K"),
            "loose-conn": Connection(provider="looseprov", kind="api_key", data_policy="no_training", secret="env:K"),
        },
        routes={"ok": AgentRoute(driver="fake.host", model="m", connection="ok-conn"),
                "loose": AgentRoute(driver="loose.host", model="m", connection="loose-conn")},
    )
    assert route_sanction(config, "ok").status == "official"
    assert route_sanction(config, "loose").status == "needs_ack"
    assert sanction_reasons("claude.agent-sdk", "claude-x", None) == []  # builtin は変わらない


# --- /v1/capabilities/extensions ---------------------------------------------

def test_extensions_endpoint_lists_plugin_name_version_and_builtin(installed, client_api_key):
    manifest = make_manifest()
    installed.append(manifest)
    registry.load_plugins({"acme": grant_for(manifest)})
    from harness.app import app as main_app
    from tests.fixtures.api_keys import TEST_API_HEADERS

    app = FastAPI()
    app.state.api_key_store = main_app.state.api_key_store
    app.include_router(models_api.router)
    body = TestClient(app).get("/v1/capabilities/extensions", headers=TEST_API_HEADERS).json()
    drivers = {row["driver"]: row for row in body["drivers"]}
    assert drivers["fake.host"]["plugin"] == "acme" and drivers["fake.host"]["version"] == "1.0.0"
    assert drivers["fake.host"]["builtin"] is False and drivers["fake.host"]["host_session"] is True
    assert drivers["fake.host"]["capabilities"]["images"] is True
    assert drivers["codex.app-server"]["builtin"] is True and drivers["codex.app-server"]["plugin"] == BUILTIN_PLUGIN
    routers = {row["name"]: row for row in body["routers"]}
    assert routers["reverse"]["plugin"] == "acme" and routers["balanced"]["builtin"] is True
    assert body["contract"] == "ahs.plugin/1"


# --- sample plugin -----------------------------------------------------------

def test_sample_plugin_round_robin_loads_with_its_grant(installed, monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "examples/plugins/ahs-router-sample/src"))
    sys.modules.pop("ahs_router_sample", None)
    import ahs_router_sample
    manifest = ahs_router_sample.manifest()
    installed.append(manifest)
    registry.load_plugins({manifest.name: grant_for(manifest, places=[], drivers=None, routers=["round_robin"])})
    ctx = PoolContext("pool", frozenset(), NOW)
    base = [cand("a"), cand("b"), cand("c")]
    assert [c.alias for c in get_strategy("round_robin")(base, ctx)] == ["a", "b", "c"]
    picked = [PoolCandidate(c.alias, c.pool, c.provider, c.driver, c.state, None, NOW if c.alias == "b" else None) for c in base]
    assert [c.alias for c in get_strategy("round_robin")(picked, ctx)] == ["c", "a", "b"]


def test_agent_spec_imports_without_third_party_modules():
    """provider jail 内の stdlib だけの python (scripts/native-codex) も agent_spec を import する。"""
    import subprocess
    import sys
    from pathlib import Path

    code = (
        "import sys\nsys.path.insert(0, sys.argv[1])\n"
        "class Block:\n"
        "    def find_spec(self, name, path=None, target=None):\n"
        "        if name.split('.')[0] in {'pydantic', 'structlog'}:\n"
        "            raise ModuleNotFoundError(name)\n"
        "sys.meta_path.insert(0, Block())\n"
        "from harness.agent_spec import admitted_execution_cell, runtime_for\n"
        "from harness.codex_coding_policy import validate_mode, DEFAULT_CODEX_MODE\n"
        "validate_mode(DEFAULT_CODEX_MODE)\n"
        "assert not {'pydantic', 'structlog'} & set(sys.modules)\n"
    )
    src = Path(__file__).resolve().parents[1] / "src"
    result = subprocess.run([sys.executable, "-I", "-S", "-c", code, str(src)],
                            capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
