from fastapi import APIRouter

from ..session import sessions

router = APIRouter()


@router.get(
    "/health",
    summary="ヘルスチェック",
    description="サービスの生存確認。アクティブなセッション数も返します。",
)
async def health():
    return {"status": "ok", "active_sessions": len(sessions)}
