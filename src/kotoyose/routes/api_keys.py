"""Admin management of client API keys."""

import json

import asyncpg
from fastapi import APIRouter, Depends, HTTPException, Query, Request
from fastapi.encoders import jsonable_encoder
from fastapi.responses import JSONResponse
from pydantic import BaseModel, Field

from ..auth import require_basic_auth
from ..config import Client, get_clients
from ..execution_http import authorize_execution
from ..interactions import (
    _summarize_prompt_title,
    get_scoped_session_turns,
    get_session_title,
    list_sessions,
)

router = APIRouter(prefix="/admin", dependencies=[Depends(require_basic_auth)])


class CreateKey(BaseModel):
    name: str = Field(min_length=1, max_length=128, pattern=r"^[A-Za-z0-9_.-]+$")
    client: str = Field(min_length=1, max_length=128)


def _serialize_key(row: dict) -> dict:
    return {
        **{k: v for k, v in row.items() if k != "caller"},
        "client": row.get("caller"),
    }


def _client_policies(clients: dict[str, Client]) -> list[dict]:
    policies = []
    for name in sorted(clients):
        policy = clients[name]
        policies.append({
            "name": name,
            "models": list(getattr(policy, "models", ()) or ()),
            "scopes": list(getattr(policy, "scopes", ()) or ()),
            "places": list(getattr(policy, "places", ()) or ()),
            "max_surface": getattr(policy, "max_surface", None),
            "workspace_roots": [str(root) for root in (getattr(policy, "workspace_roots", ()) or ())],
            "workspace_roots_count": len(getattr(policy, "workspace_roots", ()) or ()),
        })
    return policies


@router.get("/api-keys")
async def list_keys(request: Request):
    clients = get_clients()
    keys = await request.app.state.api_key_store.list()
    return {"keys": [_serialize_key(row) for row in keys],
            "clients": sorted(clients),
            "client_policies": _client_policies(clients)}


@router.post("/api-keys")
async def create_key(body: CreateKey, request: Request):
    clients = get_clients()
    if body.client not in clients:
        raise HTTPException(status_code=422, detail="Unknown client")
    try:
        row, key = await request.app.state.api_key_store.create(body.name, body.client)
    except (ValueError, asyncpg.UniqueViolationError):
        raise HTTPException(status_code=409, detail="Key name already exists") from None
    return JSONResponse(
        jsonable_encoder({**_serialize_key(row), "key": key}),
        headers={"Cache-Control": "no-store"},
    )


@router.post("/api-keys/{name}/revoke")
async def revoke_key(name: str, request: Request):
    row = await request.app.state.api_key_store.revoke(name)
    if row is None:
        raise HTTPException(status_code=404, detail="Key not found")
    return _serialize_key(row)


@router.delete("/api-keys/{name}")
async def delete_key(name: str, request: Request):
    if not await request.app.state.api_key_store.delete(name):
        raise HTTPException(status_code=409, detail="Key not found or not revoked")
    return {"status": "ok"}


client_router = APIRouter(prefix="/v1", dependencies=[Depends(authorize_execution)])


@client_router.get("/sessions", summary="List this API key's conversations")
async def list_client_sessions(
    request: Request,
    limit: int = Query(50, ge=1, le=200),
    offset: int = Query(0, ge=0),
    q: str | None = Query(default=None),
    include_subagents: bool = Query(False),
):
    key_name = getattr(request.state, "api_key_name", None)
    if key_name is None:
        return {"items": [], "total": 0, "limit": limit, "offset": offset}
    extra: dict = {}
    if include_subagents:
        extra["include_subagents"] = True
    if q and q.strip():
        extra["q"] = q.strip()
    return await list_sessions(limit=limit, offset=offset, api_key_name=key_name, **extra)


@client_router.get("/sessions/{conversation_key:path}")
async def session_detail(
    conversation_key: str, request: Request, runtime_session_id: str | None = None,
    provider: str | None = None, claude_session_id: str | None = None,
):
    session_id = runtime_session_id or claude_session_id
    turns = await get_scoped_session_turns(conversation_key, request.state.api_key_name, session_id, provider)
    custom_title = await get_session_title(conversation_key) if turns else None
    native_title = None
    for turn in reversed(turns):
        metadata = turn.get("metadata")
        if isinstance(metadata, str):
            try:
                metadata = json.loads(metadata)
            except ValueError:
                continue
        if isinstance(metadata, dict) and isinstance(metadata.get("session_title"), str) and metadata["session_title"]:
            native_title = metadata["session_title"]
            break
    first_prompt = next((turn.get("prompt") for turn in turns if (turn.get("prompt") or "").strip()), None)
    title = custom_title or native_title or _summarize_prompt_title(first_prompt) if turns else None
    return {
        "title": title,
        "custom_title": custom_title,
        "conversation_key": conversation_key,
        "runtime_session_id": session_id,
        "provider": provider,
        "claude_session_id": claude_session_id,
        "turns": turns,
    }
