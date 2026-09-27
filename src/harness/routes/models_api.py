from fastapi import APIRouter, Depends, Request

from ..execution_http import authorize_execution
from ..compatibility_http import compatibility_adapter
from ..config import get_config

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
    if getattr(request.app.state, "execution_service", None) is not None:
        adapter = compatibility_adapter(request)
        principal, policy = request.state.execution_principal, request.state.execution_policy
        model_ids = [
            alias for alias, preset in get_config().models.items() if preset.execution == "legacy"
        ] + [
            alias for alias, profile in adapter.config.callers.get(principal, {}).items()
            if profile.runtime_profile in policy.runtime_profiles
        ]
    else:
        model_ids = list(get_config().models.keys()) or ["harness-chat"]
    return {
        "object": "list",
        "data": [
            {"id": m, "object": "model", "owned_by": "local"}
            for m in model_ids
        ],
    }
