"""plugin manifest (ahs.plugin/1) と、execution.json の grant の形。

manifest は plugin が「何を足したいか」の宣言。grant は owner が「何を許すか」の記録。
実効の能力は宣言と grant の積で、digest が合わない更新は読み込まない (広がる宣言は黙って効かない)。
"""

from __future__ import annotations

import hashlib
import json
from collections.abc import Callable
from dataclasses import dataclass, field
from typing import Any, Literal

from pydantic import BaseModel, ConfigDict, Field

CONTRACT = "ahs.plugin/1"
ENTRY_POINT_GROUP = "ahs.plugins"


@dataclass(frozen=True, slots=True)
class DriverCapabilities:
    """driver が名乗る能力。この slice では記録と公開だけで、images は pool の requires に効く。"""

    images: bool = False
    resume: bool = False
    structured_output: bool = False
    effort: bool = False


@dataclass(frozen=True, slots=True)
class DriverDecl:
    """plugin が足す 1 driver。この slice は host の session factory だけ。"""

    driver: str
    provider: str
    session_factory: Callable[..., Any]
    official: bool = False
    official_interfaces: tuple[str, ...] = ()
    # 宣言できるのは host だけ。isolated の launch plan は core 専用 (TODO)。
    places: tuple[str, ...] = ("host",)
    capabilities: DriverCapabilities = field(default_factory=DriverCapabilities)


@dataclass(frozen=True, slots=True)
class RouterDecl:
    """pool alias の policy 名に対応する、候補を並べる純関数。"""

    name: str
    function: Callable[..., Any]


@dataclass(frozen=True, slots=True)
class PluginManifest:
    name: str
    version: str
    drivers: tuple[DriverDecl, ...] = ()
    routers: tuple[RouterDecl, ...] = ()
    # この slice では未対応。1 件でもあれば plugin 全体を拒む。
    surfaces: tuple[Any, ...] = ()
    contract: str = CONTRACT


def canonical_declaration(manifest: PluginManifest) -> dict[str, Any]:
    """callable を含まない宣言。digest の入力。"""
    return {
        "contract": manifest.contract,
        "name": manifest.name,
        "version": manifest.version,
        "drivers": sorted((
            {
                "driver": d.driver, "provider": d.provider, "official": d.official,
                "official_interfaces": sorted(d.official_interfaces), "places": sorted(d.places),
                "capabilities": {
                    "images": d.capabilities.images, "resume": d.capabilities.resume,
                    "structured_output": d.capabilities.structured_output, "effort": d.capabilities.effort,
                },
            } for d in manifest.drivers
        ), key=lambda row: row["driver"]),
        "routers": sorted(r.name for r in manifest.routers),
        "surfaces": [repr(item) for item in manifest.surfaces],
    }


def manifest_digest(manifest: PluginManifest) -> str:
    text = json.dumps(canonical_declaration(manifest), sort_keys=True, separators=(",", ":"), ensure_ascii=True)
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


class GrantScope(BaseModel):
    """owner が許す範囲。drivers / routers は allow-list で、書かなければ何も許さない。"""

    model_config = ConfigDict(extra="forbid")
    places: list[Literal["host", "isolated"]]
    max_surface: Literal["none", "read", "exec", "write"]
    drivers: list[str] | None = Field(default=None, exclude_if=lambda value: value is None)
    routers: list[str] | None = Field(default=None, exclude_if=lambda value: value is None)


class PluginGrant(BaseModel):
    """execution.json の `plugins.<name>`。version と digest が両方合ったときだけ読む。"""

    model_config = ConfigDict(extra="forbid")
    version: str = Field(min_length=1)
    manifest_digest: str = Field(pattern=r"^[0-9a-f]{64}$")
    grant: GrantScope
