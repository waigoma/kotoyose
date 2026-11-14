"""Claude runtime の OAuth token と process 認証環境を解決する adapter。"""

from __future__ import annotations

import json
import os
from collections.abc import Callable, Mapping
from pathlib import Path
from typing import TYPE_CHECKING, Protocol

from ..secret_store import resolve_secret_sync

if TYPE_CHECKING:
    from claude_agent_sdk import ClaudeAgentOptions

    from ..config import HarnessConfig, ModelPreset


_OAUTH_TOKEN_URL = "https://platform.claude.com/v1/oauth/token"
_OAUTH_CLIENT_ID = "9d1c250a-e61b-44d9-88ed-5944d1962f5e"
_EXPIRY_BUFFER_MS = 60_000


class _Logger(Protocol):
    def warning(self, event: str, **kwargs: str) -> object:
        """Warning event を記録する。"""
        ...


def get_oauth_token(
    credentials_path: Path,
    *,
    request_factory: Callable[..., object],
    urlopen: Callable[..., object],
    now_ms: Callable[[], float],
    logger: _Logger,
) -> str | None:
    """Credentials file から有効な OAuth token を取得または refresh する。

    Args:
        credentials_path: Claude credentials JSON の path。
        request_factory: Refresh request を生成する callable。
        urlopen: Refresh request を送信する callable。
        now_ms: 現在時刻を Unix milliseconds で返す callable。
        logger: Refresh 失敗を記録する logger。

    Returns:
        使用可能な access token。Credentials 不在または取得失敗時は None。
    """
    if not credentials_path.exists():
        return None
    try:
        data = json.loads(credentials_path.read_text())
        oauth = data.get("claudeAiOauth", {})
        access_token: str = oauth.get("accessToken", "")
        expires_at: int = oauth.get("expiresAt", 0)

        if expires_at > now_ms() + _EXPIRY_BUFFER_MS:
            return access_token

        refresh_token: str = oauth.get("refreshToken", "")
        if not refresh_token:
            return access_token
        payload = json.dumps({
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
            "client_id": _OAUTH_CLIENT_ID,
        }).encode()
        request = request_factory(
            _OAUTH_TOKEN_URL,
            data=payload,
            headers={"Content-Type": "application/json"},
        )
        with urlopen(request, timeout=10) as response:  # type: ignore[attr-defined]
            body = json.loads(response.read())
        return body["access_token"]
    except Exception as exc:
        logger.warning("oauth.token_refresh_failed", error=str(exc))
        return None


def build_auth_env(
    preset: ModelPreset | None,
    config: HarnessConfig,
    oauth_token_provider: Callable[[], str | None],
    *,
    resolved_secrets: Mapping[str, str] | None = None,
) -> dict[str, str]:
    """Claude process へ渡す endpoint と認証 token を優先順位どおり解決する。

    Args:
        preset: 適用する Claude preset。Model discovery では None。
        config: Settings の正本となる現在の HarnessConfig。
        oauth_token_provider: 最終 fallback の OAuth token resolver。

    Returns:
        Claude Agent SDK の process へ渡す環境変数。

    Raises:
        ValueError: Preset 指定の token 環境変数が未定義の場合。

    OAuth は CLAUDE_CODE_OAUTH_TOKEN へ渡す。bare mode の OAuth 非対応を
    回避するための設定変更や API key への変換は行わない。
    """
    # SDK は options.env にない host env も継承するため、管理対象外 endpoint を除く。
    os.environ.pop("ANTHROPIC_BASE_URL", None)
    env: dict[str, str] = {}

    base_url = (
        preset.anthropic_base_url
        if preset is not None and preset.anthropic_base_url is not None
        else config.settings.anthropic_base_url
    )
    if base_url:
        env["ANTHROPIC_BASE_URL"] = base_url

    secret_name = getattr(preset, "anthropic_auth_token_secret", None) if preset is not None else None
    if secret_name is not None:
        token = (
            resolved_secrets[secret_name]
            if resolved_secrets is not None and secret_name in resolved_secrets
            else resolve_secret_sync(secret_name)
        )
    elif preset is not None and preset.anthropic_auth_token_env is not None:
        token = os.environ.get(preset.anthropic_auth_token_env)
        if token is None:
            raise ValueError(
                "anthropic_auth_token_env が参照する環境変数 "
                f"'{preset.anthropic_auth_token_env}' は未定義です"
            )
    else:
        token = (
            config.resolve_setting(
                "anthropic_auth_token",
                "ANTHROPIC_AUTH_TOKEN",
                resolved_secrets=resolved_secrets,
            )
            or os.environ.get("ANTHROPIC_API_KEY")
        )
    if token:
        env["ANTHROPIC_API_KEY"] = token
        # 明示 API 認証へ host の OAuth が混入するのを防ぐ。
        if os.environ.get("CLAUDE_CODE_OAUTH_TOKEN"):
            env["CLAUDE_CODE_OAUTH_TOKEN"] = ""
    else:
        oauth_token = os.environ.get("CLAUDE_CODE_OAUTH_TOKEN") or oauth_token_provider()
        if oauth_token:
            # CLI 2.1.286 以降は API key と OAuth を区別する。bare mode は
            # OAuth 非対応なので、API key に偽装せず CLI の認証拒否を維持する。
            env["CLAUDE_CODE_OAUTH_TOKEN"] = oauth_token
    return env


def validate_auth_options(options: ClaudeAgentOptions) -> None:
    """Reject resolved OAuth-only bare mode before starting a Claude subprocess.

    Args:
        options: Resolved options, including the authentication environment.

    Raises:
        ValueError: Bare mode is selected with OAuth and without an API key.

    No authentication or isolation setting is changed by this check.
    """
    if (
        "bare" in options.extra_args
        and options.env.get("CLAUDE_CODE_OAUTH_TOKEN")
        and not options.env.get("ANTHROPIC_API_KEY")
    ):
        raise ValueError(
            "Claude bare=true does not support subscription OAuth. "
            "An administrator must explicitly select bare=false with reviewed "
            "isolation/resource settings, or configure an existing API key for bare mode. "
            "See docs/features/claude-terminal-contracts.md."
        )
