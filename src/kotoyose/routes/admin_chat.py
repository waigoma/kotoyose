"""管理コンソール専用のチャット実行・ツール承認 API。

既存の /v1/chat/completions と同じ _chat_completions() 実行経路と SSE プロトコル
(X-Conversation-Key / X-Kotoyose-Events / X-Kotoyose-Approvals) を共有する。
"""

from __future__ import annotations

from fastapi import APIRouter, Depends, Header, HTTPException, Request, Response

from .. import delegation
from ..auth import require_basic_auth
from ..config import get_config
from ..execution_resources import ExecutionError
from ..models import ChatCompletionRequest, ChatCompletionResponse
from .chat import (
    RESOLVED_MODEL_HEADER,
    ApprovalDecision,
    _chat_completions,
    _resolve_pool_model,
)

ADMIN_CHAT_PRINCIPAL = "admin:console"

router = APIRouter(
    prefix="/admin",
    tags=["admin-chat"],
    dependencies=[Depends(require_basic_auth)],
)


def _check_admin_header_forwarding(model: str) -> None:
    """管理コンソールの資格情報をそのまま外部ヘッダへ転送するエイリアスを拒否する。"""
    preset = get_config().models.get(model)
    forwarded = {name.lower() for name in getattr(preset, "required_request_headers", ())}
    if forwarded & {"authorization", "cookie"}:
        raise ExecutionError(
            "unsupported_capability",
            "Admin chat cannot forward admin credentials to this alias",
            501,
        )


@router.post("/chat/completions", summary="管理コンソール向けチャット補完", response_model=None)
async def admin_chat_completions(
    req: ChatCompletionRequest,
    request: Request,
    response: Response,
    x_conversation_key: str | None = Header(default=None),
):
    if (x_conversation_key or "").startswith(delegation.KEY_PREFIX):
        raise ExecutionError("permission_denied", "Reserved conversation key", 403)
    cfg = get_config()
    if req.model not in cfg.models and req.model not in cfg.pools:
        raise ExecutionError("model_not_found", f"Model '{req.model}' does not exist", 404)
    request.state.api_key_name = None
    request.state.execution_policy = None
    request.state.execution_principal = ADMIN_CHAT_PRINCIPAL
    resolved = None
    if req.model in cfg.pools:
        req, resolved = await _resolve_pool_model(request, req)
    _check_admin_header_forwarding(req.model)
    if (
        getattr(request.app.state, "execution_service", None) is not None
        and cfg.compatibility_config.has_model(req.model)
    ):
        raise ExecutionError("unsupported_capability", "Admin chat requires a direct chat runtime", 501)
    result = await _chat_completions(
        req,
        request,
        response,
        x_conversation_key,
        source_override="console_chat",
    )
    if resolved is not None:
        if isinstance(result, ChatCompletionResponse):
            result.resolved_model = resolved
            response.headers[RESOLVED_MODEL_HEADER] = resolved
        elif isinstance(result, Response):
            result.headers[RESOLVED_MODEL_HEADER] = resolved
    return result


@router.post("/chat/approvals/{request_id}", status_code=204, summary="管理コンソール向けツール承認応答")
async def decide_admin_chat_approval(
    request_id: str,
    body: ApprovalDecision,
    request: Request,
) -> Response:
    registry = getattr(request.app.state, "chat_approvals", None)
    if registry is None or not registry.decide(ADMIN_CHAT_PRINCIPAL, request_id, body.decision):
        raise HTTPException(status_code=404, detail="Approval request not found")
    return Response(status_code=204)
