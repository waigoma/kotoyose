"""Generic print-mode (`-p`) CLI profiles and immutable registry."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass
import hashlib
import json
import math
import os
from pathlib import Path
from types import MappingProxyType
from typing import Any


def _freeze_value(value: Any) -> Any:
    if isinstance(value, Mapping):
        return MappingProxyType({str(k): _freeze_value(v) for k, v in value.items()})
    if isinstance(value, list):
        return tuple(_freeze_value(item) for item in value)
    if isinstance(value, tuple):
        return tuple(_freeze_value(item) for item in value)
    return value


def _thaw_value(value: Any) -> Any:
    if isinstance(value, Mapping):
        return {str(k): _thaw_value(v) for k, v in value.items()}
    if isinstance(value, tuple):
        return [_thaw_value(item) for item in value]
    return value


@dataclass(frozen=True)
class SurfaceCliSpec:
    """Per-surface CLI flags and optional permission settings payload."""

    extra_args: tuple[str, ...] = ()
    settings: Mapping[str, Any] | None = None

    def __post_init__(self) -> None:
        if self.settings is not None:
            object.__setattr__(self, "settings", _freeze_value(self.settings))

    def settings_payload(self) -> dict[str, Any] | None:
        """Return a mutable JSON-serializable copy of permission settings, or None."""
        if not self.settings:
            return None
        return _thaw_value(self.settings)

    def to_canonical_dict(self) -> dict[str, Any]:
        return {
            "extra_args": list(self.extra_args),
            "settings": self.settings_payload(),
        }


@dataclass(frozen=True)
class QuotaErrorPattern:
    """Declarative quota/rate-limit matcher for a print CLI profile."""

    name: str
    statuses: tuple[str, ...] = ()
    http_statuses: tuple[int, ...] = ()
    patterns: tuple[str, ...] = ()
    window: str = "unknown"
    default_retry_seconds: int | None = None

    def to_canonical_dict(self) -> dict[str, Any]:
        return {
            "name": self.name,
            "statuses": list(self.statuses),
            "http_statuses": list(self.http_statuses),
            "patterns": list(self.patterns),
            "window": self.window,
            "default_retry_seconds": self.default_retry_seconds,
        }


@dataclass(frozen=True)
class PrintCliLoginSpec:
    """Declarative interactive PTY login specification for a print-mode CLI profile."""

    command: tuple[str, ...]
    url_pattern: str
    code_prompt_pattern: str
    cli_timeout_seconds: int
    success_exit_code: int = 0
    success_json_field: str | None = "status"
    success_json_value: str | None = "SUCCESS"

    def to_canonical_dict(self) -> dict[str, Any]:
        return {
            "command": list(self.command),
            "url_pattern": self.url_pattern,
            "code_prompt_pattern": self.code_prompt_pattern,
            "cli_timeout_seconds": self.cli_timeout_seconds,
            "success_exit_code": self.success_exit_code,
            "success_json_field": self.success_json_field,
            "success_json_value": self.success_json_value,
        }


@dataclass(frozen=True)
class PrintCliProfile:
    """Declarative specification for a print-mode (`-p`) CLI binary."""

    id: str
    provider: str
    binary: str
    min_version: tuple[int, ...]
    argv_template: tuple[str, ...]
    surfaces: Mapping[str, SurfaceCliSpec]
    settings_flag: str | None
    parser: str
    login_home_env: str
    exit_codes: Mapping[int, str]
    quota_error_patterns: tuple[QuotaErrorPattern, ...]
    auth_error_patterns: tuple[str, ...] = ()
    max_prompt_bytes: int = 120 * 1024
    max_concurrent_per_home: int = 2
    quota_command: tuple[str, ...] = ()
    models_command: tuple[str, ...] = ()
    add_dir_flag: str | None = "--add-dir"
    env_allowlist: tuple[str, ...] = ("PATH", "LANG", "TERM")
    login: PrintCliLoginSpec | None = None
    egress_hosts: tuple[str, ...] = ()
    egress_ports: tuple[int, ...] = (443,)

    def __post_init__(self) -> None:
        object.__setattr__(self, "surfaces", MappingProxyType(dict(self.surfaces)))
        object.__setattr__(self, "exit_codes", MappingProxyType(dict(self.exit_codes)))

    def surface_spec(self, surface: str) -> SurfaceCliSpec:
        """Return the CLI spec for the requested surface ('read' or 'write')."""
        try:
            return self.surfaces[surface]
        except KeyError as exc:
            raise ValueError(f"Unsupported surface {surface!r} for print CLI profile {self.id!r}") from exc

    def classify_exit_code(self, returncode: int | None) -> str | None:
        """Map a known non-zero exit code from the profile table, or None."""
        if returncode is None:
            return None
        return self.exit_codes.get(returncode)

    def format_timeout(self, timeout_seconds: float) -> str:
        """Format a duration string bounded strictly below tiny deadlines too."""
        clamped = max(0.1, float(timeout_seconds))
        if clamped < 1.2:
            return f"{max(100, int(clamped * 850))}ms"
        return f"{max(1, int(math.floor(clamped)))}s"

    def render_argv(
        self,
        *,
        model: str,
        prompt: str,
        timeout_seconds: float,
        surface: str,
        settings_path: Path | str | None = None,
        add_dirs: Sequence[Path | str] = (),
    ) -> list[str]:
        """Render CLI arguments safely without `str.format` interpretation of prompt text."""
        spec = self.surface_spec(surface)
        timeout_str = self.format_timeout(timeout_seconds)
        replacements = {
            "{prompt}": prompt,
            "{model}": model,
            "{timeout}": timeout_str,
        }
        argv: list[str] = []
        for token in self.argv_template:
            if token in replacements:
                argv.append(replacements[token])
                continue
            rendered = token
            for key, value in replacements.items():
                if key in rendered:
                    rendered = rendered.replace(key, value)
            argv.append(rendered)
        argv.extend(spec.extra_args)
        if self.add_dir_flag:
            for directory in add_dirs:
                argv.extend([self.add_dir_flag, str(directory)])
        if settings_path is not None and self.settings_flag:
            argv.extend([self.settings_flag, str(settings_path)])
        return argv

    def write_settings_file(self, surface: str, directory: Path) -> Path | None:
        """Write surface permission settings JSON into `directory`, or return None."""
        spec = self.surface_spec(surface)
        payload = spec.settings_payload()
        if payload is None:
            return None
        path = directory / f"{self.id}-{surface}-settings.json"
        path.write_text(json.dumps(payload, sort_keys=True), encoding="utf-8")
        return path

    def to_canonical_dict(self) -> dict[str, Any]:
        """Serialize every profile field canonically for stable hashing."""
        return {
            "id": self.id,
            "provider": self.provider,
            "binary": self.binary,
            "min_version": list(self.min_version),
            "argv_template": list(self.argv_template),
            "surfaces": {
                key: self.surfaces[key].to_canonical_dict()
                for key in sorted(self.surfaces)
            },
            "settings_flag": self.settings_flag,
            "parser": self.parser,
            "login_home_env": self.login_home_env,
            "exit_codes": {str(k): self.exit_codes[k] for k in sorted(self.exit_codes)},
            "quota_error_patterns": [p.to_canonical_dict() for p in self.quota_error_patterns],
            "auth_error_patterns": list(self.auth_error_patterns),
            "max_prompt_bytes": self.max_prompt_bytes,
            "max_concurrent_per_home": self.max_concurrent_per_home,
            "quota_command": list(self.quota_command),
            "models_command": list(self.models_command),
            "add_dir_flag": self.add_dir_flag,
            "env_allowlist": list(self.env_allowlist),
            "login": self.login.to_canonical_dict() if self.login is not None else None,
            "egress_hosts": list(self.egress_hosts),
            "egress_ports": list(self.egress_ports),
        }

    def profile_digest(self) -> str:
        """Return a stable SHA-256 digest of the canonical profile definition."""
        encoded = json.dumps(
            self.to_canonical_dict(),
            ensure_ascii=False,
            separators=(",", ":"),
            sort_keys=True,
        ).encode("utf-8")
        return hashlib.sha256(encoded).hexdigest()


AGY_PROFILE = PrintCliProfile(
    id="agy",
    provider="antigravity",
    binary="agy",
    min_version=(1, 5, 9),
    argv_template=(
        "-p",
        "{prompt}",
        "--model",
        "{model}",
        "--output-format",
        "stream-json",
        "--print-timeout",
        "{timeout}",
    ),
    surfaces={
        "read": SurfaceCliSpec(
            extra_args=("--mode", "plan"),
            settings=None,
        ),
        "write": SurfaceCliSpec(
            extra_args=("--mode", "accept-edits"),
            settings={
                "permissions": {
                    "allow": [
                        "command(*)",
                        "write_file(*)",
                        "edit_file(*)",
                        "replace_file_content(*)",
                    ]
                }
            },
        ),
    },
    settings_flag="--settings",
    parser="agy_stream_json_v1",
    login_home_env="HOME",
    exit_codes={3: "timeout"},
    quota_error_patterns=(
        QuotaErrorPattern(
            name="rate_limit",
            statuses=("RATE_LIMITED",),
            http_statuses=(429,),
            patterns=(
                r"\brate[_\s-]?limit(?:ed| exceeded)?\b",
                r"\btoo many requests\b",
                r"\bhttp\s*429\b",
                r"\bstatus[=:\s]+429\b",
            ),
            window="rate",
        ),
        QuotaErrorPattern(
            name="quota_exhausted",
            statuses=("RESOURCE_EXHAUSTED", "MODEL_QUOTA_EXHAUSTED", "QUOTA_EXCEEDED"),
            patterns=(
                r"\bresource[_\s-]?exhausted\b",
                r"\bmodel[_\s-]?quota[_\s-]?exhausted\b",
                r"\bquota[_\s-]?(?:exceeded|exhausted|limit)\b",
                r"quota will reset",
            ),
            window="unknown",
        ),
    ),
    auth_error_patterns=(
        "authentication required",
        "visit the url to log in",
        "requires sign-in",
        "requires sign in",
        "must sign in",
        "need to sign in",
        "not logged in",
        "please log in",
        "login required",
        "requires login",
        "logged out",
        "login expired",
        "session expired",
        "re-authenticate",
        "reauthenticate",
        "authentication_failed",
        "unauthenticated",
        "invalid api key",
        "unauthorized",
    ),
    max_prompt_bytes=120 * 1024,
    max_concurrent_per_home=2,
    quota_command=("-p", "/usage", "--output-format", "json"),
    models_command=("models",),
    add_dir_flag="--add-dir",
    env_allowlist=("PATH", "LANG", "TERM"),
    login=PrintCliLoginSpec(
        command=("-p", "/usage", "--output-format", "json"),
        url_pattern=r"https://accounts\.google\.com/[^\s<>\"'\x00-\x1f\x7f]+",
        code_prompt_pattern=r"(?i)paste the authorization code",
        cli_timeout_seconds=60,
        success_exit_code=0,
        success_json_field="status",
        success_json_value="SUCCESS",
    ),
    egress_hosts=(
        "daily-cloudcode-pa.googleapis.com",
        "aicode.googleapis.com",
        "www.googleapis.com",
        "play.googleapis.com",
        "lh3.googleusercontent.com",
        # agy 自身が自分の login token を更新する先 (期限前の refresh)。塞ぐと host と挙動が変わる。
        "oauth2.googleapis.com",
    ),
    egress_ports=(443,),
)


_REGISTRY: dict[str, PrintCliProfile] = {
    AGY_PROFILE.id: AGY_PROFILE,
}
PRINT_CLI_PROFILES: Mapping[str, PrintCliProfile] = MappingProxyType(_REGISTRY)


def get_print_cli_profile(profile_id: str) -> PrintCliProfile:
    """Look up a registered print-CLI profile by id."""
    try:
        return PRINT_CLI_PROFILES[profile_id]
    except KeyError as exc:
        raise KeyError(f"Unknown print CLI profile: {profile_id!r}") from exc


def list_print_cli_profiles() -> tuple[PrintCliProfile, ...]:
    """Return all registered print-CLI profiles in registration order."""
    return tuple(PRINT_CLI_PROFILES.values())


def get_print_cli_profile_for_provider(provider: str) -> PrintCliProfile | None:
    """Return the first registered print-CLI profile matching `provider`, or None."""
    target = provider.strip().lower()
    for profile in PRINT_CLI_PROFILES.values():
        if profile.provider.lower() == target:
            return profile
    return None


def build_print_cli_env(profile: PrintCliProfile, login_home: Path | str) -> dict[str, str]:
    """Build a strictly allowlisted child environment with only the profile login home added."""
    env: dict[str, str] = {}
    for key in profile.env_allowlist:
        value = os.environ.get(key)
        if value is not None:
            env[key] = value
    env[profile.login_home_env] = str(login_home)
    return env
