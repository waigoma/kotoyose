"""認証 dependency の単体テスト。"""

from unittest.mock import patch

import pytest
from fastapi import HTTPException
from fastapi.security import HTTPAuthorizationCredentials, HTTPBasicCredentials
from starlette.requests import Request

from harness.auth import require_api_key, require_playground_auth


def _request(path: str = "/internal/playground") -> Request:
    """認証 dependency に渡すテスト用 Request を作る。"""
    return Request({"type": "http", "method": "GET", "path": path, "headers": []})


def _basic_credentials(username: str = "harness-service", password: str = "secret-token") -> HTTPBasicCredentials:
    """認証テスト用の Basic credentials を作る。"""
    return HTTPBasicCredentials(username=username, password=password)


def test_require_api_key_uses_compare_digest_for_bearer_token():
    """Bearer token 比較は secrets.compare_digest 経由で行う。"""
    credentials = HTTPAuthorizationCredentials(
        scheme="Bearer",
        credentials="secret-token",
    )
    with (
        patch("harness.auth.API_KEY", "secret-token"),
        patch("harness.auth.secrets.compare_digest", return_value=True) as compare_digest,
    ):
        require_api_key(credentials)

    compare_digest.assert_called_once_with(b"secret-token", b"secret-token")


def test_require_api_key_rejects_invalid_bearer_token():
    """Bearer token が違う場合は 401 を返す。"""
    credentials = HTTPAuthorizationCredentials(
        scheme="Bearer",
        credentials="wrong-token",
    )
    with patch("harness.auth.API_KEY", "secret-token"):
        with pytest.raises(HTTPException) as exc:
            require_api_key(credentials)

    assert exc.value.status_code == 401
    assert exc.value.headers == {"WWW-Authenticate": "Bearer"}


def test_require_api_key_rejects_missing_bearer_credentials():
    """Bearer credentials が無い場合も 401 を返す。"""
    with patch("harness.auth.API_KEY", "secret-token"):
        with pytest.raises(HTTPException) as exc:
            require_api_key(None)

    assert exc.value.status_code == 401
    assert exc.value.headers == {"WWW-Authenticate": "Bearer"}


def test_require_playground_auth_accepts_bearer_credentials():
    """Playground 認証は Bearer token を受け付ける。"""
    credentials = HTTPAuthorizationCredentials(
        scheme="Bearer",
        credentials="secret-token",
    )
    with patch("harness.auth.API_KEY", "secret-token"):
        require_playground_auth(_request(), credentials, None)


def test_require_playground_auth_accepts_basic_credentials():
    """Playground 認証は Basic credentials を受け付ける。"""
    with patch("harness.auth.API_KEY", "secret-token"):
        require_playground_auth(_request(), None, _basic_credentials())


def test_require_playground_auth_rejects_missing_credentials():
    """Playground 認証は Bearer / Basic の両方が無い場合に 401 を返す。"""
    with patch("harness.auth.API_KEY", "secret-token"):
        with pytest.raises(HTTPException) as exc:
            require_playground_auth(_request(), None, None)

    assert exc.value.status_code == 401
    assert exc.value.headers == {"WWW-Authenticate": "Bearer"}
