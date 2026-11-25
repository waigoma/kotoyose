"""host から child へ 1 turn を送る RuntimeSession。

cwd は文字列のまま渡す。解決も方針も child が行う。secret と MCP の起動定義は送らない。
"""

from __future__ import annotations

import asyncio
import hashlib
import json
from collections.abc import AsyncIterator
from typing import Any, NoReturn

from ..child_projection import child_provider
from ..child_protocol import (
    CHILD_CONNECTION_FIELDS, PROMPT_PREFIX_SKILLS_FEATURE, PROVIDER_DATA_MCP_FEATURE, PROVIDER_DATA_UNRESTRICTED_FEATURE,
    MAX_RECORD, MAX_SKILL_TURN_RECORD, REPOSITORY_SKILLS_FEATURE, SDK_SKILLS_FEATURE, SKILL_FOLDERS_FEATURE, encode_frame,
)
from ..child_registry import child_on_name
from ..child_sdk_skills import (
    MAX_SKILLS_BYTES, MAX_TURN_FILE_BYTES, read_skill_file, validate_legacy_skill_name, validate_skill_names,
    validate_turn_files,
)
from ..provider_data import UNRESTRICTED, UNRESTRICTED_PLATFORM, child_capability, require_unrestricted_alias
from ..child_server import active_child_hub
from ..config import HarnessConfig, ModelPreset, resolve_prompt_texts, resolve_skill_fallback_texts
from ..provider_spec import CODEX_PRESET_OVERRIDES, PROMPT_PREFIX_SKILL_FORMAT, SDK_SKILL_FORMATS
from ..registry import registry
from ..skill_folders import SkillFolder, encode_skill_folders
from .base import (
    RuntimeChatHistory,
    RuntimeEvent,
    RuntimeImageInput,
    RuntimePrompt,
    RuntimeResult,
    RuntimeTextInput,
    RuntimeTurnError,
    SDKConnectionError,
    prompt_text,
)
from .skill_resources import folder_binding, resolve_cli_resources, resolve_cli_skill_texts, resolve_native_folders
from .translation import resolve_cli_prompt_texts, resolve_plugin_skills

_DROP_KEYS = frozenset({
    "secret", "config_dir", "auth_file", "mcp_servers", "plugins", "cwd", *CODEX_PRESET_OVERRIDES,
    "anthropic_auth_token", "anthropic_auth_token_env", "anthropic_auth_token_secret",
})


def require_child_link(name: str, provider: str):
    """接続中の child を取得し、宣言にある hello の capability を照合する。"""
    hub = active_child_hub()
    live = hub.live_for(name) if hub is not None else None
    if live is None:
        _offline(name)
    spec = registry.provider(provider)
    if spec is not None and (feature := spec.child_turn.hello_feature) is not None and feature not in live.features:
        from ..session import SDKConnectionError
        raise SDKConnectionError(f"child {name} does not advertise {spec.display_name} turn support")
    return hub, live


def _offline(name: str) -> NoReturn:
    from ..session import SDKConnectionError
    raise SDKConnectionError(f"child {name} is offline")


def child_cli_binding(
    config: HarnessConfig | None, preset: ModelPreset, cwd: str | None, client_allows_full: bool,
) -> str | None:
    """Bind cached CLI proxies to skill sources, delivered files and any full-access grant."""
    name = child_on_name(preset.on)
    if preset.provider not in ("cli_acp", "print_cli") or name is None:
        return None
    shape = {}
    if preset.provider == "cli_acp" and preset.allow is not None and preset.allow.full:
        shape.update(alias=preset.model_dump(mode="json"), cwd=cwd, client_allow_full=client_allows_full)
    if config is not None and preset.skill_refs:
        shape["skills"] = [
            (ref, config.skill_definitions[ref].model_dump(mode="json")) for ref in preset.skill_refs
        ]
        hub = active_child_hub()
        live = hub.live_for(name) if hub is not None else None
        if live is not None and SKILL_FOLDERS_FEATURE in live.features:
            shape["skill_folders"] = folder_binding(resolve_cli_resources(config, preset).folders)
    return hashlib.sha256(json.dumps(shape, sort_keys=True).encode()).hexdigest() if shape else None


class ChildRuntimeSession:
    """`on: child:<name>` の会話を、既存の mux の新しい stream で実行する。"""

    def __init__(
        self,
        *,
        name: str,
        provider: str,
        alias: str,
        config: HarnessConfig | None,
        preset: ModelPreset,
        conversation_key: str | None,
        cwd: str | None,
        client_allows_full: bool = False,
    ) -> None:
        self.name = name
        self.provider = provider
        self.alias = alias
        self.config = config
        self.preset = preset
        self.conversation_key = conversation_key
        self.cwd = cwd
        self._client_allows_full = client_allows_full
        self._closed = False

    async def disconnect(self) -> None:
        """この host 側の proxy を閉じる。child 側の温かい session は、次のリンクまで残る。"""
        self._closed = True

    async def ask(self, prompt: RuntimePrompt) -> RuntimeResult:
        """stream の最後の結果を返す。途中の失敗は RuntimeTurnError。"""
        result: RuntimeResult | None = None
        async for item in self.stream(prompt):
            if isinstance(item, RuntimeResult):
                result = item
        if result is None:
            raise RuntimeTurnError("child turn ended without a result", partial_result=RuntimeResult(text="", provider=self.provider))
        return result

    def stream(self, prompt: RuntimePrompt) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        """text delta、RuntimeEvent、最後の RuntimeResult を child から受け取る。"""
        return self._stream(prompt)

    async def _stream(self, prompt: RuntimePrompt) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        if self._closed:
            _offline(self.name)
        hub, live = require_child_link(self.name, self.provider)
        try:
            payload = build_turn_payload(
                alias=self.alias, config=self.config, preset=self.preset,
                conversation_key=self.conversation_key, cwd=self.cwd, prompt=prompt, live=live,
                client_allows_full=self._client_allows_full,
            )
        except ValueError as exc:
            raise RuntimeTurnError(
                str(exc), partial_result=RuntimeResult(text="", provider=self.provider), retryable=False,
            ) from exc
        stream = hub.allocate_stream()
        queue = live.mux.queue(stream)
        if not await hub.send_frame(self.name, stream, "turn", payload, link=live):
            _offline(self.name)
        finished = False
        try:
            while True:
                frame = await queue.get()
                if frame is None or frame.kind == "closed":
                    _offline(self.name)
                if frame.kind == "delta":
                    yield str(frame.payload.get("text") or "")
                elif frame.kind == "event":
                    body = frame.payload
                    extra = body.get("payload")
                    yield RuntimeEvent(
                        kind=str(body.get("kind") or "event"),
                        tool_name=body.get("tool_name"),
                        summary=body.get("summary"),
                        payload=extra if isinstance(extra, dict) else None,
                    )
                elif frame.kind == "result":
                    finished = True
                    yield _result_from_payload(frame.payload, self.provider)
                    return
                elif frame.kind == "error":
                    finished = True
                    raise _turn_error(frame.payload, self.provider)
        finally:
            if not finished:
                send = asyncio.create_task(hub.send_frame(self.name, stream, "cancel", {}, link=live))
                current = asyncio.current_task()
                if current is None or not current.cancelling():
                    await send


def build_turn_payload(
    *,
    alias: str,
    config: HarnessConfig | None,
    preset: ModelPreset,
    conversation_key: str | None,
    cwd: str | None,
    prompt: RuntimePrompt,
    live=None,
    client_allows_full: bool = False,
) -> dict:
    """child が builder を組むための定義。secret も MCP の起動定義も host の path も入れない。"""
    prompts: list[str] = []
    skills: list[dict[str, str]] = []
    skill_format = None
    skill_folders = None
    route: dict = {}
    connection: dict = {}
    if config is not None and preset.route is not None:
        route_model = config.routes[preset.route]
        route = _scrub(route_model.model_dump(mode="json"))
        connection_model = config.connections[route_model.connection]
        connection = connection_model.model_dump(mode="json", include=CHILD_CONNECTION_FIELDS)
    preset_body = _scrub(preset.model_dump(mode="json"))
    provider = child_provider(route)
    provider_format = provider.turn.skill_format if provider is not None else None
    sdk = provider_format in SDK_SKILL_FORMATS
    prefix_provider = provider_format == PROMPT_PREFIX_SKILL_FORMAT
    features = live.features if live is not None else ()
    if preset.repository_skills is not None and live is not None and REPOSITORY_SKILLS_FEATURE not in features:
        raise ValueError(f"child {live.name} must advertise {REPOSITORY_SKILLS_FEATURE} to use repository_skills")
    if config is not None and preset.route is not None:
        prompt_files = config.resolve_prompt_files(preset)
        folder_feature = SKILL_FOLDERS_FEATURE in features
        try:
            if sdk and SDK_SKILLS_FEATURE in features:
                skill_format = provider_format
                if folder_feature:
                    folders = _sdk_folders(config, preset)
                    if folders:
                        skill_folders = encode_skill_folders(folders)
                else:
                    skills = _read_sdk_skills(config, preset)
                try:
                    prompts = resolve_cli_prompt_texts(config, preset)
                except ValueError:
                    raise ValueError(
                        f"child prompt files are unavailable or invalid (limit {MAX_TURN_FILE_BYTES} bytes)"
                    ) from None
            elif prefix_provider and preset.skill_refs and (folder_feature or PROMPT_PREFIX_SKILLS_FEATURE in features):
                skill_format = PROMPT_PREFIX_SKILL_FORMAT
                if folder_feature:
                    resources = resolve_cli_resources(config, preset)
                    prompts, skills = resources.prompts, resources.skills
                    if resources.folders:
                        skill_folders = encode_skill_folders(resources.folders)
                else:
                    skills = resolve_cli_skill_texts(config, preset)
                    prompts = resolve_cli_prompt_texts(config, preset)
                    validate_turn_files(prompts, skills, native_skills=False)
        except SDKConnectionError as exc:
            raise ValueError(str(exc)) from None
        if skill_format is None:
            prompts = resolve_prompt_texts(prompt_files)
            if sdk:
                validate_skill_names(preset.skill_refs, legacy=True)
                for ref in preset.skill_refs:
                    if definition := config.skill_definitions.get(ref):
                        validate_legacy_skill_name(definition.skill)
            if not prefix_provider:
                skills = [
                    {"name": name, "text": text}
                    for name, text in resolve_skill_fallback_texts(config.skill_definitions, preset.skill_refs)
                ]
        if sdk:
            validate_turn_files(prompts, skills, legacy=skill_format is None)
    if provider is not None:
        provider.turn.project(route, preset_body)
    declaration = None
    profile_id = route.get("profile")
    if isinstance(profile_id, str):
        from ..print_cli_profiles import get_print_cli_profile

        try:
            profile = get_print_cli_profile(profile_id)
        except KeyError:
            profile = None
        if profile is not None:
            declaration = profile.data_declaration
            if live is not None and profile.native_skill_layout is not None:
                if declaration is not None and REPOSITORY_SKILLS_FEATURE not in features:
                    raise ValueError(f"child {live.name} must advertise {REPOSITORY_SKILLS_FEATURE} to use this Grok declaration")
                if preset.repository_skills is not None and getattr(live, "platform", None) != "linux-x64":
                    raise ValueError("Grok repository_skills requires a Linux x64 child")
            if profile.provider == "grok" and live is not None and (
                (getattr(live, "platform", None) or "").startswith("windows-") or PROVIDER_DATA_UNRESTRICTED_FEATURE in live.features
            ):
                raise ValueError("Windows Grok requires an approved unrestricted declaration")
    body = {
        "alias": alias,
        "conversation_key": conversation_key,
        "cwd": cwd,
        "prompt": _prompt_payload(prompt),
        "preset": preset_body,
        "route": route,
        "connection": connection,
        "prompts": prompts,
        "skills": skills,
    }
    if skill_format is not None:
        body["skill_format"] = skill_format
    if skill_folders is not None:
        body["skill_folders"] = skill_folders
    if declaration is not None:
        body["declaration_sha256"] = declaration.sha256
        surface = preset.agent.surface if preset.agent is not None else "read"
        capability = child_capability(surface, has_mcp=bool(preset.mcp_refs))
        if live is not None:
            capability = declared_turn_capability(
                declaration, preset, driver=route.get("driver"), name=live.name, platform=getattr(live, "platform", None),
                features=live.features, providers=getattr(live, "providers", ()),
            )
        if capability == UNRESTRICTED and client_allows_full is not True:
            raise ValueError("unrestricted requires an authenticated client with allow_full")
        body["capability"] = capability
    if skill_format is not None or sdk:
        limit = MAX_SKILL_TURN_RECORD if skill_folders is not None else MAX_RECORD
        if len(encode_frame(1_000_000_000, "turn", body).encode("utf-8")) > limit:
            raise ValueError(f"child turn frame exceeds {limit} bytes")
    return body


def _sdk_folders(config: HarnessConfig, preset: ModelPreset) -> tuple[SkillFolder, ...]:
    plugins, selected = config.resolve_skill_resources(preset)
    if isinstance(selected, list):
        validate_skill_names(selected)
    inline = tuple(resolve_plugin_skills(plugins, selected, keep_source_path=True))
    return resolve_native_folders(config, preset, inline=inline)


def _read_sdk_skills(config: HarnessConfig, preset: ModelPreset) -> list[dict[str, str]]:
    plugins, selected = config.resolve_skill_resources(preset)
    if isinstance(selected, list):
        validate_skill_names(selected)
    sources = resolve_plugin_skills(plugins, selected)
    validate_skill_names([skill.name for skill in sources])
    skills = []
    remaining = MAX_SKILLS_BYTES
    for source in sources:
        text = read_skill_file(source.name, source.path, remaining)
        remaining -= len(text.encode("utf-8"))
        skills.append({"name": source.name, "text": text})
    return skills


def declared_turn_capability(declaration, preset, *, driver, name, platform, features, providers) -> str:
    surface = preset.agent.surface if preset.agent is not None else "read"
    if declaration.supports(UNRESTRICTED):
        if platform == UNRESTRICTED_PLATFORM or (
            platform is None and PROVIDER_DATA_UNRESTRICTED_FEATURE in features
        ):
            if PROVIDER_DATA_UNRESTRICTED_FEATURE not in features:
                raise ValueError(f"Child '{name}' does not advertise {PROVIDER_DATA_UNRESTRICTED_FEATURE}.")
            require_unrestricted_alias(
                preset.on, surface, preset.allow is not None and preset.allow.full, driver, tools=preset.tools, deny=preset.deny,
            )
            if child_on_name(preset.on) != name:
                raise ValueError(f"Unrestricted alias must target child '{name}'.")
            if not any(
                row["sha256"] == declaration.sha256 and row["provider"] == declaration.id
                and row["profile"] == declaration.profile_id and row["driver"] == driver
                and row["contract_version"] == declaration.contract_version and row["capability"] == UNRESTRICTED
                for row in providers
            ):
                raise ValueError(f"Child '{name}' has not advertised unrestricted approval for the current '{declaration.id}' declaration.")
            return UNRESTRICTED
        if platform is None:
            raise ValueError(f"Child '{name}' has not advertised its platform for '{declaration.id}'.")
        if declaration.platform(platform) is None:
            raise ValueError(f"Child '{name}' has no '{declaration.id}' artifact for {platform}.")
    capability = child_capability(surface, has_mcp=bool(preset.mcp_refs))
    if capability == "mcp" and PROVIDER_DATA_MCP_FEATURE not in features:
        raise ValueError(f"Child '{name}' does not advertise data provider MCP turn support ({PROVIDER_DATA_MCP_FEATURE}).")
    return capability


def _prompt_payload(prompt: RuntimePrompt) -> dict:
    if isinstance(prompt, (str, RuntimeChatHistory)):
        return {"text": prompt_text(prompt)}
    parts: list[dict[str, Any]] = []
    for part in prompt:
        if isinstance(part, RuntimeImageInput):
            item: dict[str, Any] = {"type": "image", "url": part.url}
            if part.detail is not None:
                item["detail"] = part.detail
            parts.append(item)
        elif isinstance(part, RuntimeTextInput):
            parts.append({"type": "text", "text": part.text})
    return {"parts": parts}


def _scrub(value: Any) -> Any:
    """送ってはいけない鍵を、入れ子も含めて落とす。"""
    if isinstance(value, dict):
        return {str(key): _scrub(item) for key, item in value.items() if str(key) not in _DROP_KEYS}
    if isinstance(value, list):
        return [_scrub(item) for item in value]
    return value


def _result_from_payload(payload: dict, provider: str) -> RuntimeResult:
    usage = payload.get("usage")
    return RuntimeResult(
        text=str(payload.get("text") or ""),
        usage=usage if isinstance(usage, dict) else None,
        runtime_session_id=payload.get("runtime_session_id"),
        provider=str(payload.get("provider") or provider),
        structured_output=payload.get("structured_output"),
    )


def _turn_error(payload: dict, provider: str) -> RuntimeTurnError:
    partial = payload.get("partial_result") if isinstance(payload.get("partial_result"), dict) else {}
    diagnostics: dict[str, str | int | bool] = {}
    raw = payload.get("diagnostics")
    if isinstance(raw, dict):
        for key, value in raw.items():
            if isinstance(value, (str, int, bool)):
                diagnostics[str(key)] = value
    retryable = payload.get("retryable")
    return RuntimeTurnError(
        str(payload.get("message") or "child turn failed"),
        partial_result=_result_from_payload(partial, provider),
        diagnostics=diagnostics,
        retryable=retryable if isinstance(retryable, bool) else None,
    )
