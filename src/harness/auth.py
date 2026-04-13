"""
API キー認証ユーティリティ。

FastAPI の Depends() で各ルートに差し込む。
config.API_KEY が設定されている場合、
Authorization: Bearer <key> ヘッダーを必須とする。
"""

import structlog
from fastapi import Depends, HTTPException, status
from fastapi.security import HTTPAuthorizationCredentials, HTTPBearer

from .config import API_KEY

_bearer = HTTPBearer(auto_error=False)
log = structlog.get_logger()


def require_api_key(
    credentials: HTTPAuthorizationCredentials | None = Depends(_bearer),
) -> None:
    """API_KEY が設定されているエンドポイントに差し込む認証 dependency。"""
    if API_KEY is None:
        # 環境変数未設定 = 認証なし (開発用)
        return

    if credentials is None or credentials.credentials != API_KEY:
        log.warning("auth.failed")
        raise HTTPException(
            status_code=status.HTTP_401_UNAUTHORIZED,
            detail="Invalid or missing API key",
            headers={"WWW-Authenticate": "Bearer"},
        )

    log.info("auth.ok")
