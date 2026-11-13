from fastapi import APIRouter, Depends, Request

from ..execution_http import authorize_execution
from ..compatibility_http import compatibility_adapter
from ..config import get_config
from ..agent_route import published_agent
from ..execution_resources import agent_model_allowed, agent_profile_allowed, permitted_agent_execution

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
        model_ids = [alias for alias, preset in config.models.items() if preset.execution == "legacy"]
        model_ids.extend(
            alias for alias, profile in adapter.config.callers.get(principal, {}).items()
            if (profile.runtime_profile is not None
                and agent_profile_allowed(profile.runtime_profile, policy, service.config.runtime_profiles)
                or profile.runtime_profile is None
                and agent_model_allowed(alias, policy, service.config.runtime_profiles))
            and alias not in model_ids
        )
    else:
        model_ids = list(config.models) or ["harness-chat"]
    return {
        "object": "list",
        "data": [
            {"id": m, "object": "model", "owned_by": "local",
             "agent_execution": permitted_agent_execution(m, policy, service.config, config=config)
             if service is not None and m in config.models else None,
             # Hub は agent があればこちらを使い、無ければ agent_execution を使う。
             "agent": published_agent(m, policy, service.config, config=config)
             if service is not None and m in config.models else None}
            for m in model_ids
        ],
    }
