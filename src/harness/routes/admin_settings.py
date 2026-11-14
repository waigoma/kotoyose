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

import structlog
from fastapi import APIRouter, Depends, HTTPException, Request
from pydantic import BaseModel, Field

from ..agent_sanction import route_digest, route_reasons
from ..auth import admin_username, require_basic_auth
from ..config import AgentRoute, PoolAlias, RiskAck, get_config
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
    reasons = route_reasons(route)
    if not reasons:
        raise HTTPException(status_code=409, detail=f"route '{name}' is official; no acknowledgement is needed")
    digest = route_digest(route)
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
