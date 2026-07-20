"""Playground UI 専用の内部 API。"""

from __future__ import annotations

import json
from collections.abc import AsyncIterator
from typing import Any

from fastapi import APIRouter, Depends, Header, HTTPException, Request
from fastapi.responses import StreamingResponse
from pydantic import BaseModel, Field, field_validator

from ..auth import require_api_key
from ..config import HarnessConfig, ModelPreset, get_config
from ..session import SDKConnectionError, get_or_resume_client, stream_claude

router = APIRouter(
    prefix="/internal/playground",
    tags=["playground"],
    dependencies=[Depends(require_api_key)],
)


class PlaygroundChatRequest(BaseModel):
    """Playground から送る単発メッセージ。"""

    model: str = Field(min_length=1)
    message: str = Field(min_length=1)

    @field_validator("model", "message")
    @classmethod
    def _reject_blank(cls, value: str) -> str:
        """空白だけの値を preset / prompt として受け付けない。"""
        value = value.strip()
        if not value:
            raise ValueError("空白だけの値は指定できません")
        return value


def _preset_summary(name: str, preset: ModelPreset, cfg: HarnessConfig) -> dict[str, Any]:
    """Playground の選択 UI 用に secret を含まない preset 概要を作る。"""
    resolved = cfg.preset_for(name) if name != "defaults" else cfg.defaults
    _, _, mcp_servers = cfg.resolve_resources(resolved)
    return {
        "id": name,
        "provider": resolved.provider,
        "model": resolved.model,
        "mcp_servers": list(mcp_servers),
    }


def _required_headers(request: Request, preset: ModelPreset) -> dict[str, str]:
    """preset が宣言した request header だけを runtime へ渡す。"""
    missing = [name for name in preset.required_request_headers if not request.headers.get(name)]
    if missing:
        raise HTTPException(
            status_code=400,
            detail=f"missing required request header(s): {', '.join(missing)}",
        )
    return dict(request.headers)


def _mapping(value: Any) -> dict[str, Any]:
    """SDK の dict / Pydantic / dataclass 形式を JSON 用 dict に正規化する。"""
    if isinstance(value, dict):
        return value
    model_dump = getattr(value, "model_dump", None)
    if callable(model_dump):
        result = model_dump()
        if isinstance(result, dict):
            return result
    return vars(value) if hasattr(value, "__dict__") else {}


def _tool_summary(tool: Any) -> dict[str, Any]:
    """SDK の MCP tool 情報から UI に必要な公開項目だけを抜き出す。"""
    data = _mapping(tool)
    result: dict[str, Any] = {"name": data.get("name", "")}
    for key in ("description", "annotations"):
        if data.get(key) is not None:
            result[key] = data[key]
    return result


def _server_summary(server: Any) -> dict[str, Any]:
    """SDK の MCP server status を secret を含まない API 形式へ変換する。"""
    data = _mapping(server)
    result: dict[str, Any] = {
        "name": data.get("name", ""),
        "status": data.get("status", "unknown"),
        "tools": [_tool_summary(tool) for tool in (data.get("tools") or [])],
    }
    if data.get("serverInfo") is not None:
        result["server_info"] = _mapping(data["serverInfo"])
    if data.get("error") is not None:
        result["error"] = data["error"]
    return result


def _sse(event: dict[str, Any]) -> str:
    """Playground SSE event を生成する。"""
    return f"data: {json.dumps(event, ensure_ascii=False)}\n\n"


@router.get("/presets", summary="Playground 用 preset / model 一覧")
async def list_playground_presets():
    """設定済み preset と解決済み runtime model を選択 UI へ返す。"""
    cfg = get_config()
    summaries = [
        _preset_summary("defaults", cfg.defaults, cfg),
        *(_preset_summary(name, preset, cfg) for name, preset in cfg.models.items()),
    ]
    return {"default": "defaults", "presets": summaries, "models": summaries}


@router.get("/mcp-tools", summary="選択 preset の MCP tool 検出結果")
async def list_playground_mcp_tools(
    model: str,
    request: Request,
):
    """選択 preset を実際に接続し、Claude SDK の MCP status を返す。

    MCP を持たない preset は接続せず空の一覧を返す。Claude 以外の runtime は
    現在 MCP status API を持たないため、設定済み server を unsupported として返す。
    """
    cfg = get_config()
    preset = cfg.preset_for(model)
    _, _, configured = cfg.resolve_resources(preset)
    if not configured:
        return {"model": model, "provider": preset.provider, "servers": []}
    if preset.provider != "claude":
        return {
            "model": model,
            "provider": preset.provider,
            "servers": [
                {"name": name, "status": "unsupported", "tools": []}
                for name in configured
            ],
        }

    headers = _required_headers(request, preset)
    client = None
    try:
        client, _ = await get_or_resume_client(
            None,
            model,
            request_headers=headers if preset.required_request_headers else None,
        )
        sdk_client = getattr(client, "client", client)
        get_status = getattr(sdk_client, "get_mcp_status", None)
        if not callable(get_status):
            raise HTTPException(status_code=501, detail="MCP tool discovery is unavailable")
        status = _mapping(await get_status())
        servers = [_server_summary(server) for server in (status.get("mcpServers") or [])]
        return {"model": model, "provider": preset.provider, "servers": servers}
    except SDKConnectionError as exc:
        raise HTTPException(status_code=503, detail=f"MCP connection failed: {exc}") from exc
    finally:
        if client is not None:
            await client.disconnect()


@router.post("/chat", summary="Playground 単発 streaming chat")
async def playground_chat(
    body: PlaygroundChatRequest,
    request: Request,
):
    """既存 runtime 経路で単発 prompt を実行し、結果を SSE で返す。"""
    cfg = get_config()
    preset = cfg.preset_for(body.model)
    headers = _required_headers(request, preset)
    try:
        client, _ = await get_or_resume_client(
            None,
            body.model,
            request_headers=headers if preset.required_request_headers else None,
        )
    except SDKConnectionError as exc:
        raise HTTPException(status_code=503, detail=f"runtime connection failed: {exc}") from exc

    async def events() -> AsyncIterator[str]:
        """runtime の chunk を Playground 用 SSE に変換し、終了時に接続を閉じる。"""
        usage: dict | None = None
        try:
            yield _sse({"type": "start", "model": body.model})
            async for item in stream_claude(client, body.message):
                if isinstance(item, tuple):
                    _, usage, _ = item
                    continue
                yield _sse({"type": "text", "text": item})
            yield _sse({"type": "done", "usage": usage})
        except Exception as exc:
            yield _sse({"type": "error", "message": str(exc)})
        finally:
            await client.disconnect()

    return StreamingResponse(events(), media_type="text/event-stream")
