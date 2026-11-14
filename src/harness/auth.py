"""
認証ユーティリティ。

FastAPI の Depends() で各ルートに差し込む。

- require_api_key:          /v1/* 用。検証済み API key または移行中の旧 Bearer token
- require_basic_auth:       /admin/* (管理 UI + API) 用。HTTP Basic (user=HARNESS_BASIC_USER, pass=HARNESS_TOKEN)
- require_playground_auth:  Playground 用。Bearer または HTTP Basic

config.API_KEY (HARNESS_TOKEN) が未設定なら認証バイパス (ローカル開発用)。
"""

import secrets

import structlog
from fastapi import Depends, HTTPException, Request, status
from fastapi.security import (
    HTTPAuthorizationCredentials,
    HTTPBasic,
    HTTPBasicCredentials,
    HTTPBearer,
)

from .config import API_KEY, BASIC_AUTH_USER

_bearer = HTTPBearer(auto_error=False)
_basic = HTTPBasic(auto_error=False, realm="harness-admin")
log = structlog.get_logger()

_BASIC_REALM = "harness-admin"
_BASIC_CHALLENGE = {"WWW-Authenticate": f'Basic realm="{_BASIC_REALM}"'}


def require_api_key(
    credentials: HTTPAuthorizationCredentials | None = Depends(_bearer),
    *, verified_key: dict | None = None,
) -> None:
    """Accept a store-verified key, or validate the legacy bearer token."""
    if verified_key is not None:
        return
    if API_KEY is None:
        # 環境変数未設定 = 認証なし (開発用)
        return

    if credentials is None:
        log.warning("auth.failed")
        raise HTTPException(
            status_code=status.HTTP_401_UNAUTHORIZED,
            detail="Invalid or missing API key",
            headers={"WWW-Authenticate": "Bearer"},
        )

    token_ok = secrets.compare_digest(
        credentials.credentials.encode("utf-8"),
        API_KEY.encode("utf-8"),
    )
    if not token_ok:
        log.warning("auth.failed")
        raise HTTPException(
            status_code=status.HTTP_401_UNAUTHORIZED,
            detail="Invalid or missing API key",
            headers={"WWW-Authenticate": "Bearer"},
        )

    log.info("auth.ok")


def require_basic_auth(
    request: Request,
    credentials: HTTPBasicCredentials | None = Depends(_basic),
) -> None:
    """/admin 系エンドポイント用の HTTP Basic 認証 dependency。

    user=BASIC_AUTH_USER, password=API_KEY (HARNESS_TOKEN) を比較する。
    認証失敗時は WWW-Authenticate: Basic realm="harness-admin" を返し、
    ブラウザに資格情報入力ダイアログを出させる。
    """
    if API_KEY is None:
        # 環境変数未設定 = 認証なし (開発用)
        return

    def _unauthorized(reason: str) -> HTTPException:
        log.warning("auth.basic.failed", reason=reason, path=request.url.path)
        return HTTPException(
            status_code=status.HTTP_401_UNAUTHORIZED,
            detail="Authentication required",
            headers=_BASIC_CHALLENGE,
        )

    if credentials is None:
        raise _unauthorized("missing_credentials")

    # secrets.compare_digest でタイミング攻撃を回避
    user_ok = secrets.compare_digest(
        credentials.username.encode("utf-8"),
        BASIC_AUTH_USER.encode("utf-8"),
    )
    pass_ok = secrets.compare_digest(
        credentials.password.encode("utf-8"),
        API_KEY.encode("utf-8"),
    )
    if not (user_ok and pass_ok):
        raise _unauthorized("invalid_credentials")

    log.info("auth.basic.ok", user=credentials.username)


def admin_username(
    credentials: HTTPBasicCredentials | None = Depends(_basic),
) -> str:
    """認証済みの admin の名前 (記録の `acknowledged_by` 用)。

    router 全体の require_basic_auth が先に資格情報を検証する。ここは名前を読むだけで、
    Bearer (agent / caller の token) は読まない。認証が無効な開発環境では固定の名前を返す。
    """
    if API_KEY is None or credentials is None:
        return "auth-disabled"
    return credentials.username


def require_playground_auth(
    request: Request,
    bearer_credentials: HTTPAuthorizationCredentials | None = Depends(_bearer),
    basic_credentials: HTTPBasicCredentials | None = Depends(_basic),
) -> None:
    """Playground 用に Bearer と HTTP Basic を受け付ける認証 dependency。

    Bearer には API_KEY、Basic には BASIC_AUTH_USER と API_KEY を使用する。
    API_KEY が未設定の場合は開発用に認証をバイパスし、両方の資格情報が無効な
    場合は 401 を送出する。
    """
    if API_KEY is None:
        # 環境変数未設定 = 認証なし (開発用)
        return

    bearer_ok = bearer_credentials is not None and secrets.compare_digest(
        bearer_credentials.credentials.encode("utf-8"),
        API_KEY.encode("utf-8"),
    )
    basic_ok = False
    if basic_credentials is not None:
        user_ok = secrets.compare_digest(
            basic_credentials.username.encode("utf-8"),
            BASIC_AUTH_USER.encode("utf-8"),
        )
        pass_ok = secrets.compare_digest(
            basic_credentials.password.encode("utf-8"),
            API_KEY.encode("utf-8"),
        )
        basic_ok = user_ok and pass_ok

    if bearer_ok or basic_ok:
        log.info("auth.playground.ok", scheme="bearer" if bearer_ok else "basic")
        return

    log.warning("auth.playground.failed", path=request.url.path)
    raise HTTPException(
        status_code=status.HTTP_401_UNAUTHORIZED,
        detail="Authentication required",
        headers={"WWW-Authenticate": _playground_auth_scheme(request)},
    )


def _playground_auth_scheme(request: Request) -> str:
    """Playground の認証失敗時に提示する認証方式を選択する。"""
    authorization = request.headers.get("Authorization", "")
    return 'Basic realm="harness-admin"' if authorization.lower().startswith("basic ") else "Bearer"
