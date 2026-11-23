"""子機 turn が参照する組み込みプロバイダー宣言。SDK には依存しない。"""

from __future__ import annotations

from dataclasses import dataclass
from enum import Enum
import re
from typing import Literal

_Scalar = str | bool | int | float
_ENV_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


@dataclass(frozen=True, slots=True)
class ChildLoginHome:
    """OS ユーザーの CLI ログイン先。CLI が自ら読む場合は config_dir を設定しない。"""

    env: str
    default_subdir: str
    inject_config_dir: bool = False

    def __post_init__(self) -> None:
        if not _ENV_NAME.fullmatch(self.env) or (
            self.default_subdir in ("", ".", "..") or any(char in self.default_subdir for char in "/\\:\x00")
        ):
            raise ValueError("invalid child login home declaration")


class ChildLaunch(Enum):
    """既存 builder に渡す、子機ローカルの起動方式。"""

    CLAUDE_AGENT_SDK_PATH = "cli_path"
    CODEX_EFFECTIVE_CONFIG_CHECK = "child_launch"


@dataclass(frozen=True, slots=True)
class ChildSandboxCap:
    """sandbox の権限順、要求の同義語、子機所有者が指定する上限。"""

    order: tuple[str, ...]
    aliases: tuple[tuple[str, str], ...]
    request_default: str
    policy_key: str
    policy_default: str

    def __post_init__(self) -> None:
        if len(self.order) != len(set(self.order)) or any(
            value not in self.order for value in (self.request_default, self.policy_default, *(mode for _, mode in self.aliases))
        ):
            raise ValueError("invalid child sandbox declaration")


@dataclass(frozen=True, slots=True)
class ChildOptions:
    """wire に残す preset のオプション。sandbox と強制値は受信時だけ適用する。"""

    field: str
    allowed: tuple[tuple[str, tuple[type, ...]], ...]
    sandbox: ChildSandboxCap | None = None
    force: tuple[tuple[str, _Scalar], ...] = ()

    def wire(self, value: object) -> dict[str, _Scalar]:
        """指定した型そのものに一致する値だけをコピーする。"""
        if not isinstance(value, dict):
            return {}
        allowed = dict(self.allowed)
        return {key: item for key, item in value.items() if type(item) in allowed.get(key, ())}

    def local(self, options: dict[str, _Scalar], *, sandbox_max: str | None, display_name: str) -> dict[str, _Scalar]:
        """wire の投影に子機の sandbox 上限と強制値を適用する。"""
        values = dict(options)
        if cap := self.sandbox:
            requested = options.get("sandbox", cap.request_default)
            requested = dict(cap.aliases).get(requested, requested)
            if requested not in cap.order:
                raise ValueError(f"invalid {display_name} sandbox mode")
            ceiling = cap.policy_default if sandbox_max is None else sandbox_max
            values["sandbox"] = min(requested, ceiling, key=cap.order.index)
        values.update(self.force)
        return values


@dataclass(frozen=True, slots=True)
class ChildTurnSpec:
    """子機で許可する接続と host の値を投影する規則。MCP の定義は常に子機方針から得る。"""

    connection_kind: Literal["subscription"] = "subscription"
    login_home: ChildLoginHome | None = None
    launch: ChildLaunch | None = None
    strip_route: tuple[str, ...] = ()
    strip_preset: tuple[str, ...] = ()
    options: ChildOptions | None = None
    skill_format: Literal["claude_plugin", "none"] = "claude_plugin"
    hello_feature: str | None = None
    output_guard_env: tuple[str, ...] = ()

    def __post_init__(self) -> None:
        if self.connection_kind != "subscription" or self.skill_format not in ("claude_plugin", "none"):
            raise ValueError("unsupported child turn declaration")
        if self.launch is not None and not isinstance(self.launch, ChildLaunch):
            raise ValueError("unsupported child launch operation")
        if any(not _ENV_NAME.fullmatch(name) for name in self.output_guard_env):
            raise ValueError("invalid child output guard environment name")

    def project(self, route: dict, preset: dict) -> None:
        """送信時と受信時の両方で、許可した route/preset の値だけを残す。"""
        for key in self.strip_route:
            route.pop(key, None)
        for key in self.strip_preset:
            preset.pop(key, None)
        if options := self.options:
            preset[options.field] = options.wire(preset.get(options.field))


@dataclass(frozen=True, slots=True)
class ProviderSpec:
    """SDK 製品の識別情報と子機 turn。実行時は driver の provider で builder を引く。"""

    id: str
    display_name: str
    drivers: tuple[str, ...]
    child_turn: ChildTurnSpec
    aliases: tuple[str, ...] = ()


CLAUDE_PRESET_OVERRIDES = ("anthropic_base_url", "anthropic_auth_token_env", "anthropic_auth_token_secret")
CODEX_PRESET_OVERRIDES = ("codex_home",)
CODEX_CHILD_DRIVER = "codex.app-server"
CODEX_TURNS_FEATURE = "codex-turns"

CODEX_SANDBOX_CAP = ChildSandboxCap(
    order=("read-only", "workspace-write", "danger-full-access"),
    aliases=(("full-access", "danger-full-access"),),
    request_default="read-only",
    policy_key="codex_sandbox_max",
    policy_default="workspace-write",
)
_WIRE_SCALARS = (str, bool, int, float)
CODEX_CHILD_OPTIONS = ChildOptions(
    field="codex",
    allowed=(("timeout", _WIRE_SCALARS), ("sandbox", _WIRE_SCALARS)),
    sandbox=CODEX_SANDBOX_CAP,
    force=(("approval_mode", "deny_all"),),
)

BUILTIN_PROVIDERS = (
    ProviderSpec(
        id="claude", display_name="Claude", drivers=("claude.agent-sdk",), aliases=("anthropic",),
        child_turn=ChildTurnSpec(
            login_home=ChildLoginHome("CLAUDE_CONFIG_DIR", ".claude", inject_config_dir=True),
            launch=ChildLaunch.CLAUDE_AGENT_SDK_PATH,
            strip_preset=CLAUDE_PRESET_OVERRIDES,
            output_guard_env=("CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"),
        ),
    ),
    ProviderSpec(
        id="codex", display_name="Codex", drivers=(CODEX_CHILD_DRIVER,),
        child_turn=ChildTurnSpec(
            login_home=ChildLoginHome("CODEX_HOME", ".codex"),
            launch=ChildLaunch.CODEX_EFFECTIVE_CONFIG_CHECK,
            strip_route=("model_provider",),
            strip_preset=CODEX_PRESET_OVERRIDES,
            options=CODEX_CHILD_OPTIONS,
            hello_feature=CODEX_TURNS_FEATURE,
            output_guard_env=("OPENAI_API_KEY",),
        ),
    ),
)
