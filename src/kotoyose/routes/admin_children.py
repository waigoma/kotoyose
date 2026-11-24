"""child の登録コード、一覧、revoke。"""

from __future__ import annotations

from fastapi import APIRouter, Depends, HTTPException, Request
from fastapi.responses import JSONResponse
from pydantic import BaseModel, Field

from ..auth import require_basic_auth
from ..child_identity import default_host_child_home
from ..child_server import ChildHub
from ..child_workspace import workspace_alias_warnings
from ..config import get_config

router = APIRouter(
    prefix="/admin",
    tags=["admin"],
    dependencies=[Depends(require_basic_auth)],
)


class IssueEnrollment(BaseModel):
    address: str = Field(min_length=3, max_length=255)


def child_hub_for(request: Request) -> ChildHub:
    hub = getattr(request.app.state, "child_hub", None)
    if hub is None:
        hub = ChildHub(default_host_child_home())
        request.app.state.child_hub = hub
    return hub


@router.get("/children", summary="List enrolled children")
async def list_children(request: Request):
    children = child_hub_for(request).list_children()
    config = get_config() if any(child["workspace_policy"] is not None for child in children) else None
    for child in children:
        if config is not None and (report := child["workspace_policy"]) is not None:
            child["alias_warnings"] = workspace_alias_warnings(child["name"], report, config.models, config.routes)
    return {"children": children}


@router.post("/children/enrollment-codes", summary="Issue a one-time child enrollment code")
async def issue_enrollment_code(body: IssueEnrollment, request: Request):
    hub = child_hub_for(request)
    if not hub.listening:
        raise HTTPException(status_code=409, detail="child listener is off (set KOTOYOSE_CHILD_PORT)")
    try:
        issued = hub.issue_enrollment(body.address)
    except ValueError as exc:
        raise HTTPException(status_code=422, detail=str(exc)) from None
    return JSONResponse(issued, headers={"Cache-Control": "no-store"})


@router.post("/children/{name}/revoke", summary="Revoke a child")
async def revoke_child(name: str, request: Request):
    try:
        return await child_hub_for(request).revoke(name)
    except KeyError:
        raise HTTPException(status_code=404, detail="child not found") from None
