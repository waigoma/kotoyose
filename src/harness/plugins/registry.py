"""driver / host runtime session / router の唯一の registry。

builtin (`ahs-builtin`) は各 module が import 時に登録し、grant なしで信頼する。
外部 plugin は `ahs.plugins` entry point から、execution.json の `plugins` に載っているものだけを
起動時に 1 回読む。読み込みは「列挙 -> version -> digest -> 宣言の検査 -> grant との積 -> 衝突検査 -> 登録」の順で、
どこかで落ちた plugin は何も登録しない。
"""

from __future__ import annotations

import json
import os
import re
import threading
from collections.abc import Callable, Mapping
from dataclasses import dataclass
from importlib import metadata
from pathlib import Path
from typing import TYPE_CHECKING, Any

# この module は agent_spec が import 時に読む。agent_spec は provider jail 内の stdlib だけの python
# (scripts/native-codex) からも読まれるので、pydantic / structlog / manifest はここで import しない。
if TYPE_CHECKING:
    from .manifest import DriverCapabilities, DriverDecl, PluginGrant, PluginManifest

CONTRACT = "ahs.plugin/1"
ENTRY_POINT_GROUP = "ahs.plugins"


class _LazyLog:
    def __getattr__(self, name: str):
        import structlog
        return getattr(structlog.get_logger(), name)


log = _LazyLog()

BUILTIN_PLUGIN = "ahs-builtin"
_ID = re.compile(r"^[a-z0-9][a-z0-9._-]{0,63}$")
_PLUGIN_PLACES = frozenset({"host"})


class PluginRejected(ValueError):
    """宣言が契約に反するとき。plugin 全体を読み込まない。"""


@dataclass(frozen=True, slots=True)
class DiscoveredPlugin:
    """entry point の列挙結果。load() するまで plugin の code は import しない。"""

    name: str
    load: Callable[[], Any]


def discover_entry_points() -> list[DiscoveredPlugin]:
    """インストール済み distribution の `ahs.plugins` entry point。tests はこれを差し替える。"""
    return [DiscoveredPlugin(ep.name, ep.load) for ep in metadata.entry_points(group=ENTRY_POINT_GROUP)]


@dataclass(frozen=True, slots=True)
class DriverEntry:
    manifest: Any  # agent_spec.DriverManifest
    plugin: str
    version: str
    builtin: bool
    official: bool
    capabilities: DriverCapabilities | None = None
    max_surface: str | None = None


class PluginRegistry:
    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._entries: dict[str, DriverEntry] = {}
        self._rows: tuple[Any, ...] = ()
        # 他 module が同じ dict を直接持つ (session.RUNTIME_PROVIDER_REGISTRY / pool_strategies._STRATEGIES)。
        self.runtime_providers: dict[str, Any] = {}
        self.routers: dict[str, Callable[..., Any]] = {}
        self._runtime_owner: dict[str, str] = {}
        self._router_owner: dict[str, tuple[str, str]] = {}
        self.plugins: dict[str, dict[str, Any]] = {BUILTIN_PLUGIN: {"version": "builtin", "builtin": True}}
        self.warnings: list[dict[str, Any]] = []
        self._loaded = False

    # ── builtin の登録 ────────────────────────────────────────────
    def register_builtin_drivers(self, rows) -> None:
        with self._lock:
            for row in rows:
                if row.driver in self._entries:
                    raise ValueError(f"duplicate driver {row.driver!r}")
                self._entries[row.driver] = DriverEntry(row, BUILTIN_PLUGIN, "builtin", True, True)
            self._rebuild()

    def register_builtin_runtime(self, provider: str, spec) -> None:
        with self._lock:
            if provider in self.runtime_providers:
                raise ValueError(f"runtime provider {provider!r} is already registered")
            self.runtime_providers[provider] = spec
            self._runtime_owner[provider] = BUILTIN_PLUGIN

    def _rebuild(self) -> None:
        self._rows = tuple(entry.manifest for entry in self._entries.values())

    # ── 検索 ──────────────────────────────────────────────────────
    def drivers(self) -> tuple[Any, ...]:
        """全 driver の DriverManifest。builtin が先、plugin は登録順。"""
        self.ensure_loaded()
        return self._rows

    def driver(self, name: str):
        self.ensure_loaded()
        try:
            return self._entries[name].manifest
        except KeyError:
            raise KeyError(name) from None

    def has_driver(self, name: str) -> bool:
        self.ensure_loaded()
        return name in self._entries

    def driver_entry(self, name: str) -> DriverEntry:
        self.ensure_loaded()
        return self._entries[name]

    def driver_entries(self) -> list[tuple[str, DriverEntry]]:
        self.ensure_loaded()
        return list(self._entries.items())

    def driver_for_provider(self, provider: str):
        """provider の最初の行。同じ provider の行は公式 interface 以外で矛盾しない。"""
        for row in self.drivers():
            if row.provider == provider:
                return row
        raise KeyError(provider)

    def _builtin_runtimes(self) -> None:
        """builtin の host session builder は harness.session が import 時に登録する。"""
        self.ensure_loaded()
        from .. import session  # noqa: F401

    def has_runtime_provider(self, provider: str) -> bool:
        self._builtin_runtimes()
        return provider in self.runtime_providers

    def runtime_provider(self, provider: str):
        self._builtin_runtimes()
        return self.runtime_providers[provider]

    def router(self, name: str):
        self.ensure_loaded()
        return self.routers[name]

    def router_names(self) -> list[str]:
        self.ensure_loaded()
        return sorted(self.routers)

    def plugin_providers_with(self, capability: str) -> frozenset[str]:
        """plugin driver が capability を名乗る provider。builtin は pool_strategies の表が持つ。"""
        self.ensure_loaded()
        return frozenset(
            entry.manifest.provider for entry in self._entries.values()
            if entry.capabilities is not None and getattr(entry.capabilities, capability, False)
        )

    def listing(self) -> dict[str, Any]:
        """GET /v1/capabilities/extensions の本体。"""
        self._builtin_runtimes()
        drivers = []
        for name, entry in self._entries.items():
            drivers.append({
                "driver": name, "provider": entry.manifest.provider, "plugin": entry.plugin,
                "version": entry.version, "builtin": entry.builtin, "official": entry.official,
                "places": sorted(entry.manifest.places),
                "host_session": entry.manifest.provider in self.runtime_providers,
                **({"capabilities": {
                    "images": entry.capabilities.images, "resume": entry.capabilities.resume,
                    "structured_output": entry.capabilities.structured_output, "effort": entry.capabilities.effort,
                }} if entry.capabilities is not None else {}),
            })
        routers = [
            {"name": name, "plugin": owner, "version": version, "builtin": owner == BUILTIN_PLUGIN}
            for name, (owner, version) in sorted(self._router_owner.items()) if name in self.routers
        ]
        return {
            "contract": CONTRACT, "drivers": drivers, "routers": routers,
            "plugins": [{"name": name, **info} for name, info in self.plugins.items()],
            "warnings": list(self.warnings),
        }

    # ── 外部 plugin の読み込み (起動時だけ) ───────────────────────
    def ensure_loaded(self) -> None:
        """最初の検索で 1 回だけ、execution.json の `plugins` を読む。以後は再読み込みしない。"""
        if self._loaded:
            return
        with self._lock:
            if self._loaded:
                return
            self._loaded = True
            from ..config_paths import resolve_execution_config_path

            grants = _read_grants(resolve_execution_config_path(), self._warn)
            if grants:
                self.load_plugins(grants)

    def load_plugins(self, grants: Mapping[str, PluginGrant]) -> None:
        """列挙済みの外部 plugin のうち、grant に載っているものだけを読む。"""
        from .manifest import PluginManifest, manifest_digest
        self._loaded = True
        # builtin の driver 表を確実に登録してから衝突を見る。
        from .. import agent_spec, pool_strategies  # noqa: F401
        discovered = {item.name: item for item in discover_entry_points()}
        for name, grant in grants.items():
            item = discovered.get(name)
            if item is None:
                self._warn(name, "not_installed", "no installed ahs.plugins entry point with this name")
                continue
            try:
                obj = item.load()
                manifest = obj if isinstance(obj, PluginManifest) else obj()
            except Exception as exc:  # plugin の code は信頼しない。
                self._warn(name, "load_failed", f"{type(exc).__name__}: {exc}")
                continue
            if not isinstance(manifest, PluginManifest):
                self._warn(name, "invalid_manifest", "entry point did not return a PluginManifest")
                continue
            if manifest.name != name:
                self._warn(name, "name_mismatch", f"manifest name is {manifest.name!r}")
                continue
            if manifest.contract != CONTRACT:
                self._warn(name, "contract_mismatch", f"manifest contract is {manifest.contract!r}, need {CONTRACT}")
                continue
            if manifest.version != grant.version:
                self._warn(name, "version_mismatch",
                           f"installed {manifest.version!r} differs from granted {grant.version!r}")
                continue
            digest = manifest_digest(manifest)
            if digest != grant.manifest_digest:
                self._warn(name, "digest_mismatch",
                           f"installed manifest digest {digest} differs from granted {grant.manifest_digest}")
                continue
            try:
                self._register(manifest, grant)
            except PluginRejected as exc:
                self._warn(name, "rejected", str(exc))

    def _register(self, manifest: PluginManifest, grant: PluginGrant) -> None:
        from ..agent_spec import manifest_from_decl
        name = manifest.name
        if name == BUILTIN_PLUGIN:
            raise PluginRejected(f"{BUILTIN_PLUGIN} is reserved")
        if manifest.surfaces:
            raise PluginRejected("TODO: surface plugins are not supported by ahs.plugin/1 yet")
        for decl in manifest.drivers:
            if not _ID.match(decl.driver) or not _ID.match(decl.provider):
                raise PluginRejected(f"invalid driver/provider id {decl.driver!r}/{decl.provider!r}")
            if not callable(decl.session_factory):
                raise PluginRejected(f"driver {decl.driver!r} needs a callable session_factory")
            extra = set(decl.places) - _PLUGIN_PLACES
            if extra:
                raise PluginRejected(
                    f"driver {decl.driver!r} declares places {sorted(extra)}; "
                    "TODO: isolated launch plans for plugin drivers (plugins may declare host only)"
                )
        for router in manifest.routers:
            if not _ID.match(router.name) or not callable(router.function):
                raise PluginRejected(f"invalid router {router.name!r}")
        scope = grant.grant
        allowed_drivers, allowed_routers = set(scope.drivers or ()), set(scope.routers or ())
        picked: list[tuple[DriverDecl, frozenset[str]]] = []
        for decl in manifest.drivers:
            if decl.driver not in allowed_drivers:
                self._warn(name, "driver_not_granted", f"driver {decl.driver!r} is not in grant.drivers")
                continue
            places = frozenset(decl.places) & set(scope.places)
            if not places:
                self._warn(name, "driver_no_granted_place", f"driver {decl.driver!r} has no place inside grant.places")
                continue
            picked.append((decl, places))
        routers = []
        for router in manifest.routers:
            if router.name in allowed_routers:
                routers.append(router)
            else:
                self._warn(name, "router_not_granted", f"router {router.name!r} is not in grant.routers")
        with self._lock:
            self._check_free(picked, routers)
            for decl, places in picked:
                row = manifest_from_decl(decl, places)
                self._entries[decl.driver] = DriverEntry(
                    row, name, manifest.version, False, decl.official, decl.capabilities, "none",
                )
                self.runtime_providers[decl.provider] = _runtime_spec(decl)
                self._runtime_owner[decl.provider] = name
            for router in routers:
                self.routers[router.name] = router.function
                self._router_owner[router.name] = (name, manifest.version)
            self._rebuild()
            self.plugins[name] = {
                "version": manifest.version, "builtin": False,
                "drivers": [decl.driver for decl, _ in picked], "routers": [r.name for r in routers],
                "grant": scope.model_dump(mode="json"),
            }
        log.info("plugin.loaded", plugin=name, version=manifest.version,
                 drivers=[decl.driver for decl, _ in picked], routers=[r.name for r in routers])

    def _check_free(self, picked, routers) -> None:
        seen_drivers: set[str] = set()
        seen_providers: set[str] = set()
        seen_routers: set[str] = set()
        owned_providers = {entry.manifest.provider for entry in self._entries.values()}
        for decl, _ in picked:
            if decl.driver in self._entries or decl.driver in seen_drivers:
                raise PluginRejected(f"driver id {decl.driver!r} is already owned")
            if decl.provider in owned_providers or decl.provider in self.runtime_providers or decl.provider in seen_providers:
                raise PluginRejected(f"provider id {decl.provider!r} is already owned")
            seen_drivers.add(decl.driver)
            seen_providers.add(decl.provider)
        for router in routers:
            if router.name in self.routers or router.name in seen_routers:
                raise PluginRejected(f"router name {router.name!r} is already owned")
            seen_routers.add(router.name)

    def _warn(self, plugin: str, reason: str, detail: str) -> None:
        record = {"plugin": plugin, "reason": reason, "detail": detail}
        self.warnings.append(record)
        log.warning("plugin.skipped", **record)

    def reset_plugins(self, *, loaded: bool = True) -> None:
        """外部 plugin の登録だけを消す。tests が registry を元に戻すために使う。"""
        with self._lock:
            self._entries = {k: v for k, v in self._entries.items() if v.builtin}
            for provider in [p for p, owner in self._runtime_owner.items() if owner != BUILTIN_PLUGIN]:
                self.runtime_providers.pop(provider, None)
                self._runtime_owner.pop(provider, None)
            for name in [n for n, (owner, _) in self._router_owner.items() if owner != BUILTIN_PLUGIN]:
                self.routers.pop(name, None)
                self._router_owner.pop(name, None)
            self.plugins = {BUILTIN_PLUGIN: self.plugins[BUILTIN_PLUGIN]}
            self.warnings = []
            self._rebuild()
            self._loaded = loaded

    def note_router_owner(self, name: str) -> None:
        """register_strategy が直接 routers に書いた builtin 戦略の持ち主を記録する。"""
        self._router_owner[name] = (BUILTIN_PLUGIN, "builtin")


def _runtime_spec(decl: DriverDecl):
    from ..runtime.base import RuntimeProviderSpec
    return RuntimeProviderSpec(decl.session_factory, decl.provider)


def _read_grants(path: str | None, warn) -> dict[str, PluginGrant]:
    """execution.json の `plugins` だけを読む。ファイル全体の検証は execution service が行う。"""
    if not path:
        return {}
    try:
        raw = json.loads(Path(path).read_text()).get("plugins")
    except (OSError, ValueError, AttributeError):
        return {}
    if not isinstance(raw, dict):
        return {}
    from .manifest import PluginGrant
    grants: dict[str, PluginGrant] = {}
    for name, value in raw.items():
        try:
            grants[name] = PluginGrant.model_validate(value)
        except ValueError as exc:
            warn(str(name), "invalid_grant", str(exc).splitlines()[0])
    return grants


registry = PluginRegistry()
