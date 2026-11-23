"""Login, status and quota commands declared by the package on both ends of the link."""

from __future__ import annotations

from .print_cli_profiles import (
    PrintCliLoginSpec,
    get_print_cli_profile,
    get_print_cli_profile_for_provider,
)
from .print_cli_hooks import LoginFlowKind

CLAUDE_PROVIDERS = frozenset({"claude", "anthropic"})
CLAUDE_QUOTA = ("-p", "/usage", "--output-format", "json")
CODEX_QUOTA = ("app-server", "--listen", "stdio://")
CLAUDE_LOGIN = PrintCliLoginSpec(
    cli_timeout_seconds=600,
    command=("auth", "login", "--claudeai"),
    url_pattern=r"https://[^\s<>\"']+",
    url_hosts=("claude.com", "claude.ai", "platform.claude.com"),
    status_command=("auth", "status", "--json"),
    success_json_field="loggedIn",
    success_json_value=True,
)
CODEX_LOGIN = PrintCliLoginSpec(
    cli_timeout_seconds=600,
    command=("login", "--device-auth"),
    url_pattern=r"https://auth\.openai\.com/[^\s<>\"']+",
    url_hosts=("auth.openai.com",),
    user_code_pattern=r"(?i)\b([a-z0-9]{4}-[a-z0-9]{4,5})\b",
    status_command=("login", "status"),
    success_json_field=None,
)


class PinnedCommandRejected(ValueError):
    """The provider does not declare the requested operation."""


def normalize_child_provider(provider: str) -> str:
    """Return the shared host and child provider name for pinned operations."""
    name = provider.casefold()
    return "claude" if name in CLAUDE_PROVIDERS else name


def adapter_matches_provider(adapter: str, provider: str) -> bool:
    from .agent_spec import driver_manifest

    try:
        return normalize_child_provider(driver_manifest(adapter).provider) == provider
    except KeyError:
        return False


def pinned_profile(provider: str, profile_id: str | None):
    try:
        profile = get_print_cli_profile(profile_id) if profile_id else get_print_cli_profile_for_provider(provider)
    except KeyError as exc:
        raise PinnedCommandRejected("No matching pinned profile") from exc
    if profile is None or profile.provider.casefold() != provider.casefold():
        raise PinnedCommandRejected("No matching pinned profile")
    return profile


def login_spec(provider: str, profile_id: str | None) -> tuple[PrintCliLoginSpec, LoginFlowKind]:
    provider = normalize_child_provider(provider)
    if profile_id is None:
        if provider == "claude":
            return CLAUDE_LOGIN, "paste_code"
        if provider == "codex":
            return CODEX_LOGIN, "device_code"
    profile = pinned_profile(provider, profile_id)
    if profile.login is None or profile.login_flow is None:
        raise PinnedCommandRejected("No pinned login command")
    return profile.login, profile.login_flow


def status_spec(provider: str, profile_id: str | None) -> PrintCliLoginSpec | None:
    provider = normalize_child_provider(provider)
    if profile_id is None and provider in {"claude", "codex"}:
        spec, _ = login_spec(provider, None)
    else:
        profile = pinned_profile(provider, profile_id) if profile_id is not None else get_print_cli_profile_for_provider(provider)
        spec = profile.login if profile is not None else None
    return spec if spec is not None and spec.status_command else None


def quota_command(provider: str, profile_id: str | None) -> tuple[str, ...]:
    provider = normalize_child_provider(provider)
    if profile_id is None:
        if provider == "claude":
            return CLAUDE_QUOTA
        if provider == "codex":
            return CODEX_QUOTA
    profile = pinned_profile(provider, profile_id)
    if profile.quota_rpc is not None:
        return tuple(profile.quota_rpc.command)
    if profile.quota_command and profile.parse_quota:
        return tuple(profile.quota_command)
    raise PinnedCommandRejected("No pinned quota command")
