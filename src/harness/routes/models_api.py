from fastapi import APIRouter, Depends

from ..auth import require_api_key
from ..config import get_config

router = APIRouter(dependencies=[Depends(require_api_key)])


@router.get(
    "/v1/models",
    summary="モデル一覧",
    description=(
        "config.yml の models キーが定義するモデルを返します。\n"
        "Open WebUI が起動時に呼び出すエンドポイントです。"
    ),
)
async def list_models():
    model_ids = list(get_config().models.keys()) or ["harness-chat"]
    return {
        "object": "list",
        "data": [
            {"id": m, "object": "model", "owned_by": "local"}
            for m in model_ids
        ],
    }
