"""Claude 認証 adapter の単体テスト。"""

import json
from unittest.mock import MagicMock

from harness.runtime.claude_auth import get_oauth_token


def test_valid_oauth_token_avoids_refresh_request(tmp_path):
    """有効期限に余裕がある token は network I/O なしで返す。"""
    credentials = tmp_path / ".credentials.json"
    credentials.write_text(json.dumps({
        "claudeAiOauth": {
            "accessToken": "valid-token",
            "expiresAt": 2_000_000,
            "refreshToken": "refresh-token",
        }
    }))
    request_factory = MagicMock()
    urlopen = MagicMock()

    token = get_oauth_token(
        credentials,
        request_factory=request_factory,
        urlopen=urlopen,
        now_ms=lambda: 1_000_000,
        logger=MagicMock(),
    )

    assert token == "valid-token"
    request_factory.assert_not_called()
    urlopen.assert_not_called()


def test_oauth_refresh_failure_is_logged_and_returns_none(tmp_path):
    """Refresh 失敗を warning に残し、認証 fallback 用の None を返す。"""
    credentials = tmp_path / ".credentials.json"
    credentials.write_text(json.dumps({
        "claudeAiOauth": {
            "accessToken": "expired-token",
            "expiresAt": 0,
            "refreshToken": "refresh-token",
        }
    }))
    logger = MagicMock()
    urlopen = MagicMock(side_effect=ValueError("refresh failed"))

    token = get_oauth_token(
        credentials,
        request_factory=MagicMock(return_value=object()),
        urlopen=urlopen,
        now_ms=lambda: 1_000_000,
        logger=logger,
    )

    assert token is None
    logger.warning.assert_called_once_with(
        "oauth.token_refresh_failed",
        error="refresh failed",
    )

