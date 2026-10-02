"""Claude 認証 adapter の単体テスト。"""

import json
from unittest.mock import MagicMock

import pytest
from claude_agent_sdk import ClaudeAgentOptions

from harness.config import HarnessConfig, ModelPreset
from harness.runtime.claude_auth import build_auth_env, get_oauth_token, validate_auth_options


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


@pytest.mark.parametrize("bare", [True, False])
def test_oauth_uses_its_own_authentication_channel(monkeypatch, bare):
    for key in ("ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"):
        monkeypatch.delenv(key, raising=False)
    preset = ModelPreset(bare=bare)
    assert build_auth_env(preset, HarnessConfig(), lambda: "oauth-fixture") == {
        "CLAUDE_CODE_OAUTH_TOKEN": "oauth-fixture",
    }
    # bare の auth 制限を API key への偽装や bare=false への変更で迂回しない。
    assert preset.bare is bare


def test_explicit_api_key_overrides_inherited_oauth(monkeypatch):
    monkeypatch.delenv("ANTHROPIC_AUTH_TOKEN", raising=False)
    monkeypatch.setenv("ANTHROPIC_API_KEY", "api-fixture")
    monkeypatch.setenv("CLAUDE_CODE_OAUTH_TOKEN", "host-oauth-fixture")
    fallback = MagicMock()
    assert build_auth_env(ModelPreset(), HarnessConfig(), fallback) == {
        "ANTHROPIC_API_KEY": "api-fixture", "CLAUDE_CODE_OAUTH_TOKEN": "",
    }
    fallback.assert_not_called()


def test_existing_oauth_environment_precedes_file_fallback(monkeypatch):
    monkeypatch.delenv("ANTHROPIC_AUTH_TOKEN", raising=False)
    monkeypatch.delenv("ANTHROPIC_API_KEY", raising=False)
    monkeypatch.setenv("CLAUDE_CODE_OAUTH_TOKEN", "host-oauth-fixture")
    fallback = MagicMock()
    assert build_auth_env(ModelPreset(bare=False), HarnessConfig(), fallback) == {
        "CLAUDE_CODE_OAUTH_TOKEN": "host-oauth-fixture",
    }
    fallback.assert_not_called()


@pytest.mark.parametrize("bare, env, rejected", [
    (True, {"CLAUDE_CODE_OAUTH_TOKEN": "private-oauth-fixture"}, True),
    (False, {"CLAUDE_CODE_OAUTH_TOKEN": "private-oauth-fixture"}, False),
    (True, {"ANTHROPIC_API_KEY": "api-fixture"}, False),
    (True, {"ANTHROPIC_API_KEY": "api-fixture", "CLAUDE_CODE_OAUTH_TOKEN": ""}, False),
    (True, {}, False),
])
def test_bare_auth_preflight_is_explicit_and_does_not_mutate_options(bare, env, rejected):
    options = ClaudeAgentOptions(env=env.copy(), extra_args={"bare": None} if bare else {})
    if rejected:
        with pytest.raises(ValueError, match="bare=true does not support subscription OAuth") as exc:
            validate_auth_options(options)
        assert "private-oauth-fixture" not in str(exc.value)
        assert "bare=false" in str(exc.value)
    else:
        validate_auth_options(options)
    assert options.env == env
    assert ("bare" in options.extra_args) is bare
