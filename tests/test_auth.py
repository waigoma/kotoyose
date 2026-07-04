"""認証 dependency の単体テスト。"""

from unittest.mock import patch

import pytest
from fastapi import HTTPException
from fastapi.security import HTTPAuthorizationCredentials

from harness.auth import require_api_key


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
