from fastapi import APIRouter, Depends, Request

from ..execution_http import authorize_execution
from ..compatibility_http import compatibility_adapter
from ..config import get_config
from ..agent_route import published_agent
from ..agent_sanction import with_sanction
from ..execution_resources import agent_model_allowed

router = APIRouter(dependencies=[Depends(authorize_execution)])


def _agent_with_sanction(alias, policy, service, config) -> dict | None:
    """published_agent に route の判定を足す。published_agent 自体は変えない。"""
    return with_sanction(published_agent(alias, policy, service.config, config=config), config, alias)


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
        model_ids = [alias for alias, preset in config.models.items() if preset.execution == "legacy"]
        model_ids.extend(
            alias for alias, profile in adapter.config.callers.get(principal, {}).items()
            if agent_model_allowed(alias, policy)
            and alias not in model_ids
        )
    else:
        model_ids = list(config.models) or ["harness-chat"]
    return {
        "object": "list",
        "data": [
            {"id": m, "object": "model", "owned_by": "local",
             "agent": _agent_with_sanction(m, policy, service, config)
             if service is not None and m in config.models else None}
            for m in model_ids
        ],
    }
