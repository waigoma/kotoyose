"""provider 共通の ModelPreset を runtime 向け中間表現へ解決する。"""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
from typing import Any

from ..config import (
    AgentPreset,
    HarnessConfig,
    ModelPreset,
    _inject_mcp_request_headers,
    resolve_prompt_texts,
    resolve_skill_fallback_texts,
)
from ..logging_setup import log

# Skill を runtime へ native 注入できる provider。ここに無い provider では
# skill_refs の本文を system prompt へ前置する (skill fallback)。
# 黙って捨てると config は規範が効いているように読めてしまうため、既定で有効。
_SKILL_CAPABLE_PROVIDERS = frozenset({"claude", "codex"})


@dataclass(frozen=True, slots=True)
class RuntimeSkill:
    """runtime へ明示注入できる 1 Skill。path は SKILL.md の絶対パス。"""

    name: str
    path: str


@dataclass(frozen=True, slots=True)
class TranslatedRuntimeConfig:
    """provider 固有 SDK へ渡す前の、解決済み共通設定。"""

    instructions: str | None
    plugin_paths: tuple[str, ...]
    mcp_servers: dict[str, dict]
    skills: tuple[RuntimeSkill, ...]
    agents: dict[str, AgentPreset]
    effort: str | None
    timeout_seconds: float | None
    unsupported_fields: tuple[str, ...]


def translate_runtime_config(
    config: HarnessConfig,
    preset: ModelPreset,
    request_headers: dict[str, str] | None = None,
) -> TranslatedRuntimeConfig:
    """参照・inline・request header を provider 非依存の規則で 1 回だけ解決する。"""
    plugin_paths, skill_filter, mcp_servers = config.resolve_resources(preset)
    texts = resolve_prompt_texts(config.resolve_prompt_files(preset))
    skills = tuple(_resolve_skills(plugin_paths, skill_filter))

    if preset.provider not in _SKILL_CAPABLE_PROVIDERS and preset.skill_refs:
        fallbacks = resolve_skill_fallback_texts(
            config.skill_definitions, preset.skill_refs
        )
        if fallbacks:
            texts.extend(text for _, text in fallbacks)
            log.info(
                "runtime.skill_fallback_injected",
                provider=preset.provider,
                skills=[name for name, _ in fallbacks],
                chars=sum(len(text) for _, text in fallbacks),
            )
        handled = {name for name, _ in fallbacks}
        unhandled = [name for name in preset.skill_refs if name not in handled]
        if unhandled:
            # 本文を解決できなかった skill。ここで黙ると、注入もされず warning にも
            # 出ない skill が生まれる。
            log.warning(
                "runtime.skill_fallback_unresolved",
                provider=preset.provider,
                skills=unhandled,
            )

        # 本文を前置した skill は「落とした」ではなく「別経路で渡した」ので、
        # 未対応リソースの warning から外す。plugin path も用済みになる。
        # ただし 1 つの plugin は複数 skill を束ねるため、同じ plugin を指す
        # skill_ref が 1 つでも未解決なら path は残す — 消すと、その skill が
        # 注入もされず warning にも現れないまま失われる (inline plugins も残す)。
        def _plugin_of(name: str) -> str | None:
            definition = config.skill_definitions.get(name)
            return definition.plugin if definition else None

        skills = tuple(skill for skill in skills if skill.name not in handled)
        # 値で filter すると、skill 由来と inline が同じ path のとき片方だけ
        # 残せない。resolve_resources と同じ順序 (skill_refs 順 → inline) で
        # 組み直す — 前置できなかった skill のぶんだけ残し、inline は必ず残す。
        plugin_paths = [
            plugin
            for name in preset.skill_refs
            if name not in handled and (plugin := _plugin_of(name))
        ] + list(preset.plugins)

    return TranslatedRuntimeConfig(
        instructions="\n".join(texts) or None,
        plugin_paths=tuple(plugin_paths),
        mcp_servers=_inject_mcp_request_headers(mcp_servers, request_headers or {}),
        skills=skills,
        agents=config.resolve_agents(preset),
        effort=preset.effort,
        timeout_seconds=preset.timeout_seconds,
        unsupported_fields=_unsupported_fields(preset),
    )


def apply_common_timeout(
    provider_config: dict[str, Any], timeout_seconds: float | None
) -> dict[str, Any]:
    """provider 固有 timeout を優先し、未指定時だけ共通 timeout を補う。"""
    resolved = dict(provider_config)
    if timeout_seconds is not None and "timeout" not in resolved:
        resolved["timeout"] = timeout_seconds
    return resolved


def _resolve_skills(
    plugin_paths: list[str], skill_filter: list[str] | str | None
) -> list[RuntimeSkill]:
    """Claude plugin bundle 内の Skill を Codex 等でも使える明示参照へ変換する。"""
    discovered: dict[str, Path] = {}
    for plugin_path in plugin_paths:
        skills_dir = Path(plugin_path) / "skills"
        if not skills_dir.is_dir():
            continue
        for skill_file in sorted(skills_dir.glob("*/SKILL.md")):
            discovered.setdefault(skill_file.parent.name, skill_file.resolve())

    if skill_filter == []:
        return []
    selected = list(discovered) if skill_filter in (None, "all") else list(skill_filter)
    missing = [name for name in selected if name not in discovered]
    if missing:
        raise ValueError(
            "選択された Skill の SKILL.md が plugin bundle にありません: "
            + ", ".join(missing)
        )
    return [RuntimeSkill(name=name, path=str(discovered[name])) for name in selected]


def _unsupported_fields(preset: ModelPreset) -> tuple[str, ...]:
    """選択 provider で等価に強制できない明示設定を列挙する。"""
    if preset.provider == "claude":
        return ()

    unsupported: list[str] = []
    if preset.tools is not None and preset.provider != "cursor":
        unsupported.append("tools")
    if (
        preset.deny
        and preset.provider != "cursor"
        and (
            preset.provider != "codex"
            or any(
                not item.startswith("mcp__")
                or "__" not in item.removeprefix("mcp__")
                for item in preset.deny
            )
        )
    ):
        unsupported.append("deny")
    if preset.thinking is not None or preset.thinking_budget_tokens is not None:
        unsupported.append("thinking")
    if preset.effort is not None and preset.provider not in ("codex", "cursor"):
        unsupported.append("effort")
    if (
        "permission_mode" in preset.model_fields_set
        and not (preset.provider == "cursor" and preset.permission_mode == "plan")
    ):
        unsupported.append("permission_mode")
    if "bare" in preset.model_fields_set and preset.provider != "codex":
        unsupported.append("bare")
    if preset.codex_home is not None and preset.provider != "codex":
        unsupported.append("codex_home")
    if preset.setting_sources is not None and preset.provider not in ("codex", "cursor"):
        unsupported.append("setting_sources")
    if preset.require_isolation and preset.provider not in ("codex", "cursor"):
        unsupported.append("require_isolation")
    return tuple(unsupported)
