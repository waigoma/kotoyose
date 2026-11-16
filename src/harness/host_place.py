"""Host-side Place runner boundary for chat and non-container execution."""

from __future__ import annotations

from collections.abc import Iterable, Mapping
from dataclasses import replace
import os
from typing import TYPE_CHECKING

from . import process_env
from .place_conformance import can_claim_host_place

if TYPE_CHECKING:
    from claude_agent_sdk import ClaudeAgentOptions


class HostPlace:
    """Host-backed Place enforcing adapter conformance, scrubbed env, and tool opt-out."""

    @staticmethod
    def validate_driver(driver: str, *, allow_host_tools: bool = False) -> None:
        """Reject adapters that cannot guarantee host built-in tool disablement."""
        if not allow_host_tools and not can_claim_host_place(driver):
            raise ValueError(
                f"Driver {driver!r} cannot enforce host tool disablement; use place='jail'"
            )

    @staticmethod
    def constrain_claude_options(
        options: ClaudeAgentOptions,
        *,
        allow_host_tools: bool = False,
    ) -> ClaudeAgentOptions:
        """Apply host confinement invariants to resolved Claude SDK options.

        Any secret variable moved into ``process_env`` that still exists in
        ``os.environ`` (for example in test fixtures) is masked out unless
        explicitly provided in ``options.env``. When built-in host tools are
        disabled (``allow_host_tools=False``), both ``tools`` and
        ``setting_sources`` are forced empty so workspace config files cannot
        re-enable hooks or tools.
        """
        cleaned_env = dict(options.env)
        for secret_name in process_env.names():
            if secret_name in os.environ and secret_name not in cleaned_env:
                cleaned_env[secret_name] = ""

        if not allow_host_tools:
            return replace(
                options,
                env=cleaned_env,
                tools=[],
                setting_sources=[],
            )
        if cleaned_env != options.env:
            return replace(options, env=cleaned_env)
        return options

    @staticmethod
    def build_subprocess_env(
        extra_keys: Iterable[str] = (),
        *,
        overrides: Mapping[str, str] | None = None,
    ) -> dict[str, str]:
        """Build an allowlisted subprocess env stripped of scrubbed AHS secrets."""
        return process_env.build_minimal_env(extra_keys, overrides=overrides)
