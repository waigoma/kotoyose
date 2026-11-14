"""route / pool alias / risk ack の管理エンドポイント。

- POST/PUT/DELETE /admin/routes/{name}, POST /admin/routes/{name}/rename
- POST/DELETE     /admin/routes/{name}/ack   : 承諾の記録と取り消し (admin の Basic 認証だけ)
- POST/PUT/DELETE /admin/pools/{name}
- GET             /admin/pools/state : pool 候補の状態 (管理 UI の読み取り専用。/v1/pools と同じ view)

保存の経路は MCP などと同じ (複製 → 変更 → save_config の全体検証 → 原子的な書き込みと再読込)。
承諾を書く経路は、この router の `require_basic_auth` を通った admin だけが届く。
Bearer の agent / caller token では 401 になる。
"""

from datetime import datetime, timezone
import asyncio
import contextlib
import os
from pathlib import Path
import re
import shutil
from typing import Any

import structlog
from fastapi import APIRouter, Depends, HTTPException, Request
from pydantic import BaseModel, Field

from ..agent_sanction import route_digest, route_reasons
from ..auth import admin_username, require_basic_auth
from ..config import AgentRoute, Connection, PoolAlias, RiskAck, get_config
from ..plugins.registry import registry
from .admin import _all_presets, _save_config_or_422, _save_resource
from .admin_catalog import route_sanction_view
from .models_api import pool_view

log = structlog.get_logger()

router = APIRouter(
    prefix="/admin",
    tags=["admin"],
    dependencies=[Depends(require_basic_auth)],
)


class RouteRenameRequest(BaseModel):
    new_name: str = Field(min_length=1)


class AckRequest(BaseModel):
    note: str | None = Field(default=None, max_length=500)


def _connection_routes(cfg, conn_id: str) -> list[str]:
    """指定 connection を参照する route 名一覧。"""
    return sorted(route_name for route_name, route in cfg.routes.items() if route.connection == conn_id)


def _connection_view(cfg, conn_id: str, conn: Connection) -> dict[str, Any]:
    data = conn.model_dump(mode="json")
    if conn.kind == "subscription":
        data.setdefault("home", conn.home or "default")
    return {
        "id": conn_id,
        **data,
        "routes": _connection_routes(cfg, conn_id),
    }


@router.get("/connections", summary="connection 一覧")
async def list_connections():
    cfg = get_config()
    return {
        "connections": [
            _connection_view(cfg, conn_id, conn)
            for conn_id, conn in sorted(cfg.connections.items())
        ]
    }


@router.post("/connections/{conn_id}", summary="connection 追加")
async def create_connection(conn_id: str, connection: Connection):
    result = await _save_resource("connections", conn_id, connection, False)
    log.info("admin.connection.created", connection=conn_id)
    cfg = get_config()
    return {**result, "connection": _connection_view(cfg, conn_id, cfg.connections[conn_id])}


@router.put("/connections/{conn_id}", summary="connection 更新")
async def update_connection(conn_id: str, connection: Connection):
    result = await _save_resource("connections", conn_id, connection, True)
    log.info("admin.connection.updated", connection=conn_id)
    cfg = get_config()
    return {**result, "connection": _connection_view(cfg, conn_id, cfg.connections[conn_id])}


@router.delete("/connections/{conn_id}", summary="connection 削除")
async def delete_connection(conn_id: str):
    cfg = get_config()
    if conn_id not in cfg.connections:
        raise HTTPException(status_code=404, detail=f"connection '{conn_id}' not found")
    if references := _connection_routes(cfg, conn_id):
        raise HTTPException(
            status_code=409,
            detail=f"connection '{conn_id}' is referenced by routes: {', '.join(references)}",
        )
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.connections[conn_id]
    _save_config_or_422(new_cfg)
    log.info("admin.connection.deleted", connection=conn_id)
    return {"status": "ok", "id": conn_id}


def _route_references(cfg, name: str) -> list[str]:
    """route を使う alias (defaults を含む) と、その alias を候補に持つ pool alias。"""
    aliases = [alias for alias, preset in _all_presets(cfg).items() if preset.route == name]
    pools = [f"pool:{pool_name}" for pool_name, pool in cfg.pools.items()
             if any(candidate in aliases for candidate in pool.candidates)]
    return aliases + pools


@router.post("/routes/{name}", summary="route 追加")
async def create_route(name: str, route: AgentRoute):
    result = await _save_resource("routes", name, route, False)
    log.info("admin.route.created", route=name)
    return {**result, **route_sanction_view(get_config(), name)}


@router.put("/routes/{name}", summary="route 更新")
async def update_route(name: str, route: AgentRoute):
    result = await _save_resource("routes", name, route, True)
    log.info("admin.route.updated", route=name)
    return {**result, **route_sanction_view(get_config(), name)}


@router.delete("/routes/{name}", summary="route 削除")
async def delete_route(name: str):
    cfg = get_config()
    if name not in cfg.routes:
        raise HTTPException(status_code=404, detail=f"route '{name}' not found")
    if references := _route_references(cfg, name):
        raise HTTPException(status_code=409, detail=f"route '{name}' is referenced by: {', '.join(references)}")
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.routes[name]
    # 消えた route への承諾が残ると、次の読込が落ちる。承諾は route と一緒に消す。
    removed = len(new_cfg.risk_acks)
    new_cfg.risk_acks = [ack for ack in new_cfg.risk_acks if ack.route != name]
    _save_config_or_422(new_cfg)
    log.info("admin.route.deleted", route=name)
    return {"status": "ok", "name": name, "removed_acks": removed - len(new_cfg.risk_acks)}


@router.post("/routes/{name}/rename", summary="route の名前変更")
async def rename_route(name: str, body: RouteRenameRequest):
    """route 名と、それを指す alias・defaults・risk_acks を 1 回の保存で変更する。

    承諾の digest は route の名前を含まないので、改名しても承諾は有効のまま。
    """
    cfg = get_config()
    if name not in cfg.routes:
        raise HTTPException(status_code=404, detail=f"route '{name}' not found")
    if body.new_name == name:
        return {"status": "ok", "name": name}
    if body.new_name in cfg.routes:
        raise HTTPException(status_code=409, detail=f"route '{body.new_name}' already exists")
    new_cfg = cfg.model_copy(deep=True)
    new_cfg.routes[body.new_name] = new_cfg.routes.pop(name)
    for preset in _all_presets(new_cfg).values():
        if preset.route == name:
            preset.route = body.new_name
    for ack in new_cfg.risk_acks:
        if ack.route == name:
            ack.route = body.new_name
    _save_config_or_422(new_cfg)
    log.info("admin.route.renamed", old=name, new=body.new_name)
    return {"status": "ok", "name": body.new_name}


@router.post("/routes/{name}/ack", summary="route の risk を承諾")
async def acknowledge_route(name: str, body: AckRequest, user: str = Depends(admin_username)):
    cfg = get_config()
    route = cfg.routes.get(name)
    if route is None:
        raise HTTPException(status_code=404, detail=f"route '{name}' not found")
    connection = cfg.connections.get(route.connection)
    reasons = route_reasons(route, connection)
    if not reasons:
        raise HTTPException(status_code=409, detail=f"route '{name}' is official; no acknowledgement is needed")
    digest = route_digest(route, connection)
    if any(ack.route == name and ack.digest == digest for ack in cfg.risk_acks):
        raise HTTPException(status_code=409, detail=f"route '{name}' is already acknowledged")
    new_cfg = cfg.model_copy(deep=True)
    # 古い (digest の合わない) 承諾は、新しい承諾で置き換える。
    new_cfg.risk_acks = [ack for ack in new_cfg.risk_acks if ack.route != name]
    new_cfg.risk_acks.append(RiskAck(
        route=name, digest=digest, reasons=reasons, acknowledged_by=user,
        at=datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z"),
        note=(body.note or "").strip() or None,
    ))
    _save_config_or_422(new_cfg)
    log.info("admin.route.acknowledged", route=name, acknowledged_by=user, reasons=reasons)
    return {"status": "ok", "name": name, **route_sanction_view(get_config(), name)}


@router.delete("/routes/{name}/ack", summary="route の承諾を取り消す")
async def revoke_route_ack(name: str):
    cfg = get_config()
    if name not in cfg.routes:
        raise HTTPException(status_code=404, detail=f"route '{name}' not found")
    if not any(ack.route == name for ack in cfg.risk_acks):
        raise HTTPException(status_code=404, detail=f"route '{name}' has no acknowledgement")
    new_cfg = cfg.model_copy(deep=True)
    new_cfg.risk_acks = [ack for ack in new_cfg.risk_acks if ack.route != name]
    _save_config_or_422(new_cfg)
    log.info("admin.route.ack_revoked", route=name)
    return {"status": "ok", "name": name, **route_sanction_view(get_config(), name)}


@router.get("/pools/state", summary="pool 候補の状態 (管理 UI 用・読み取りのみ)")
async def pool_state(request: Request):
    """pool alias ごとの候補の状態。/v1/pools と同じ view を、admin の Basic 認証の下で返す。"""
    service = getattr(request.app.state, "execution_service", None)
    return {"pools": await pool_view(service, get_config()) or {}}


def _check_pool_name(cfg, name: str, *, creating: bool) -> None:
    if creating and (name in cfg.pools or name in cfg.models):
        raise HTTPException(status_code=409, detail=f"alias '{name}' already exists")


@router.post("/pools/{name}", summary="pool alias 追加")
async def create_pool(name: str, pool: PoolAlias):
    _check_pool_name(get_config(), name, creating=True)
    new_cfg = get_config().model_copy(deep=True)
    new_cfg.pools[name] = pool
    _save_config_or_422(new_cfg)
    log.info("admin.pool.created", pool=name)
    return {"status": "ok", "name": name}


@router.put("/pools/{name}", summary="pool alias 更新")
async def update_pool(name: str, pool: PoolAlias):
    cfg = get_config()
    if name not in cfg.pools:
        raise HTTPException(status_code=404, detail=f"pool '{name}' not found")
    new_cfg = cfg.model_copy(deep=True)
    new_cfg.pools[name] = pool
    _save_config_or_422(new_cfg)
    log.info("admin.pool.updated", pool=name)
    return {"status": "ok", "name": name}


@router.delete("/pools/{name}", summary="pool alias 削除")
async def delete_pool(name: str):
    cfg = get_config()
    if name not in cfg.pools:
        raise HTTPException(status_code=404, detail=f"pool '{name}' not found")
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.pools[name]
    _save_config_or_422(new_cfg)
    log.info("admin.pool.deleted", pool=name)
    return {"status": "ok", "name": name}


_CLI_VERSION_TIMEOUT_SECONDS = 1.5
_CLI_PROBE_REAP_TIMEOUT_SECONDS = 1.0
_SAFE_SUBPROCESS_ENV_KEYS = ("PATH", "HOME", "LANG", "LC_ALL", "TERM", "USER")
_ANSI_ESCAPE_RE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
_CLI_VERSION_CACHE: dict[tuple[str, int, int], dict[str, str | None]] = {}


async def _stop_probe_process(process: asyncio.subprocess.Process) -> None:
    """Stop and reap a CLI version probe process after timeout or cancellation."""
    with contextlib.suppress(ProcessLookupError):
        process.kill()
    with contextlib.suppress(asyncio.CancelledError, Exception):
        async with asyncio.timeout(_CLI_PROBE_REAP_TIMEOUT_SECONDS):
            await process.wait()


async def _probe_cli_version(cli_binary: Path | str | None) -> dict[str, str | None]:
    """Safely run `<binary> --version` with a tight timeout, minimal env, and per-process cache."""
    if cli_binary is None:
        return {"version": None, "note": None}
    raw = str(cli_binary).strip()
    if not raw:
        return {"version": None, "note": None}

    candidate = Path(raw)
    if not candidate.is_absolute():
        found = shutil.which(raw)
        if found is None:
            return {"version": None, "note": "Skipped: binary not found on PATH"}
        candidate = Path(found)

    try:
        resolved = candidate.resolve(strict=True)
        stat_result = resolved.stat()
    except OSError:
        return {"version": None, "note": "Skipped: binary not found on host"}

    if not resolved.is_file() or not os.access(resolved, os.X_OK):
        return {"version": None, "note": "Skipped: binary is not an executable file"}

    cache_key = (str(resolved), stat_result.st_mtime_ns, stat_result.st_size)
    cached = _CLI_VERSION_CACHE.get(cache_key)
    if cached is not None:
        return cached

    safe_env = {k: v for k, v in os.environ.items() if k in _SAFE_SUBPROCESS_ENV_KEYS}
    try:
        process = await asyncio.create_subprocess_exec(
            str(resolved),
            "--version",
            stdin=asyncio.subprocess.DEVNULL,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
            env=safe_env,
        )
    except OSError:
        result = {"version": None, "note": "Skipped: could not execute binary"}
        _CLI_VERSION_CACHE[cache_key] = result
        return result

    try:
        stdout, stderr = await asyncio.wait_for(
            process.communicate(), timeout=_CLI_VERSION_TIMEOUT_SECONDS,
        )
    except TimeoutError:
        await _stop_probe_process(process)
        result = {"version": None, "note": "Skipped: --version timed out"}
        _CLI_VERSION_CACHE[cache_key] = result
        return result
    except asyncio.CancelledError:
        await _stop_probe_process(process)
        raise
    except OSError:
        await _stop_probe_process(process)
        result = {"version": None, "note": "Skipped: --version failed"}
        _CLI_VERSION_CACHE[cache_key] = result
        return result

    raw_bytes = (stdout or b"")[:512] or (stderr or b"")[:512]
    text = _ANSI_ESCAPE_RE.sub("", raw_bytes.decode("utf-8", errors="replace"))
    lines = [line.strip() for line in text.splitlines() if line.strip()]
    version_line = lines[0][:120] if lines else ""

    if process.returncode != 0:
        result = {"version": None, "note": f"Skipped: exited with status {process.returncode}"}
    elif not version_line:
        result = {"version": None, "note": "Skipped: no version output"}
    else:
        result = {"version": version_line, "note": None}

    _CLI_VERSION_CACHE[cache_key] = result
    return result


def _machine_driver_view(install: Any, version_info: dict[str, str | None]) -> dict[str, Any]:
    """Safe view of DriverInstall: paths, digest prefixes; never file contents or token values."""
    cells: dict[str, dict[str, Any]] = {}
    for cell_name, cell in sorted((getattr(install, "cells", None) or {}).items()):
        egress = getattr(cell, "codex_egress_limits", None)
        digest = getattr(cell, "rootfs_digest", "") or ""
        cells[cell_name] = {
            "rootfs": str(cell.rootfs),
            "rootfs_digest_prefix": digest[:12],
            "codex_egress_limits": egress.model_dump(mode="json") if egress is not None else None,
        }

    cli_binary = getattr(install, "cli_binary", None)
    return {
        "cli_binary": str(cli_binary) if cli_binary is not None else None,
        "cli_version": version_info.get("version"),
        "cli_version_note": version_info.get("note"),
        "cells": cells,
    }


def _machine_caller_view(name: str, policy: Any) -> dict[str, Any]:
    """Safe view of CallerPolicy ceilings; never touches token_env or environment values."""
    return {
        "name": name,
        "places": list(getattr(policy, "places", []) or []),
        "max_surface": getattr(policy, "max_surface", None),
        "agent_models": list(getattr(policy, "agent_models", []) or []),
        "max_concurrent": getattr(policy, "max_concurrent", None),
        "max_seconds": getattr(policy, "max_seconds", None),
        "max_memory_bytes": getattr(policy, "max_memory_bytes", None),
        "max_pids": getattr(policy, "max_pids", None),
        "max_cpus": getattr(policy, "max_cpus", None),
    }


def _machine_container_view(container: Any) -> dict[str, Any] | None:
    if container is None:
        return None
    return {
        "max_containers": container.max_containers,
        "workspace_memory_bytes": container.workspace_memory_bytes,
        "cpus": container.cpus,
        "pids_limit": container.pids_limit,
        "min_free_disk_bytes": container.min_free_disk_bytes,
        "agent_root": container.agent_root,
        "home_root": container.home_root,
        "egress_socket_root": container.egress_socket_root,
    }


def _machine_plugins_view(config: Any) -> list[dict[str, Any]]:
    loaded_plugins = getattr(registry, "plugins", {}) or {}
    items: list[dict[str, Any]] = []
    for name, grant in sorted((getattr(config, "plugins", None) or {}).items()):
        loaded_info = loaded_plugins.get(name)
        scope = grant.grant
        items.append({
            "name": name,
            "version": grant.version,
            "loaded": loaded_info is not None,
            "drivers": list(
                loaded_info.get("drivers")
                if isinstance(loaded_info, dict) and "drivers" in loaded_info
                else (scope.drivers or [])
            ),
            "routers": list(
                loaded_info.get("routers")
                if isinstance(loaded_info, dict) and "routers" in loaded_info
                else (scope.routers or [])
            ),
            "places": list(scope.places),
            "max_surface": scope.max_surface,
        })
    return items


@router.get("/machine", summary="ホスト実行設定の安全な読み取りビュー")
async def get_machine(request: Request):
    """Return a read-only, secret-free summary of NativeExecutionConfig and plugin grants."""
    service = getattr(request.app.state, "execution_service", None)
    if service is None:
        return {
            "enabled": False,
            "sanction_enforcement": "off",
            "legacy_bearer": True,
            "native_worker": None,
            "drivers": {},
            "callers": [],
            "agent_container": None,
            "plugins": [],
            "plugin_warnings": list(getattr(registry, "warnings", [])),
        }

    config = service.config
    raw_drivers = dict(sorted((getattr(config, "drivers", None) or {}).items()))
    driver_names = list(raw_drivers.keys())
    version_results = await asyncio.gather(
        *(_probe_cli_version(getattr(raw_drivers[name], "cli_binary", None)) for name in driver_names),
    )
    drivers_view = {
        name: _machine_driver_view(raw_drivers[name], version_info)
        for name, version_info in zip(driver_names, version_results, strict=True)
    }
    callers_view = [
        _machine_caller_view(name, policy)
        for name, policy in sorted((getattr(config, "callers", None) or {}).items())
    ]

    return {
        "enabled": True,
        "sanction_enforcement": getattr(config, "sanction_enforcement", "off"),
        "legacy_bearer": bool(getattr(config, "legacy_bearer", True)),
        "native_worker": getattr(config, "native_worker", None),
        "drivers": drivers_view,
        "callers": callers_view,
        "agent_container": _machine_container_view(getattr(config, "agent_container", None)),
        "plugins": _machine_plugins_view(config),
        "plugin_warnings": list(getattr(registry, "warnings", [])),
    }
