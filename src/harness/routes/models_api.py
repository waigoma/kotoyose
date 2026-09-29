from fastapi import APIRouter, Depends, Request

from ..execution_http import authorize_execution
from ..compatibility_http import compatibility_adapter
from ..config import get_config
from ..execution_resources import agent_execution_mode

router = APIRouter(dependencies=[Depends(authorize_execution)])


@router.get(
    "/v1/models",
    summary="モデル一覧",
    description=(
        "config.yml の models キーが定義するモデルを返します。\n"
        "Open WebUI が起動時に呼び出すエンドポイントです。"
    ),
)
async def list_models(request: Request):
    config = get_config()
    service = getattr(request.app.state, "execution_service", None)
    if service is not None:
        adapter = compatibility_adapter(request)
        principal, policy = request.state.execution_principal, request.state.execution_policy
        model_ids = list(config.models)
        model_ids.extend(alias for alias, profile in adapter.config.callers.get(principal, {}).items()
                         if alias not in config.models and profile.runtime_profile in policy.runtime_profiles)
    else:
        model_ids = list(config.models) or ["harness-chat"]
    return {
        "object": "list",
        "data": [
            {"id": m, "object": "model", "owned_by": "local",
             "agent_execution": agent_execution_mode(m, service.config if service is not None else None, config=config)
             if m in config.models else None}
            for m in model_ids
        ],
    }
