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
    CHILD_CONNECTION_FIELDS, PROVIDER_DATA_MCP_FEATURE, PROVIDER_DATA_UNRESTRICTED_FEATURE,
)
from ..child_registry import child_on_name
from ..provider_data import UNRESTRICTED, UNRESTRICTED_PLATFORM, child_capability, require_unrestricted_alias
from ..child_server import active_child_hub
from ..config import HarnessConfig, ModelPreset, resolve_prompt_texts, resolve_skill_fallback_texts
from ..provider_spec import CODEX_PRESET_OVERRIDES
from ..registry import registry
from .base import (
    RuntimeChatHistory,
    RuntimeEvent,
    RuntimeImageInput,
    RuntimePrompt,
    RuntimeResult,
    RuntimeTextInput,
    RuntimeTurnError,
    prompt_text,
)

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


def child_acp_binding(preset: ModelPreset, cwd: str | None, client_allows_full: bool) -> str | None:
    """Keep cached full-access proxies tied to the current alias and client grant."""
    if preset.provider != "cli_acp" or child_on_name(preset.on) is None or preset.allow is None or not preset.allow.full:
        return None
    alias = preset.model_dump(mode="json")
    shape = {"alias": alias, "cwd": cwd, "client_allow_full": client_allows_full}
    return hashlib.sha256(json.dumps(shape, sort_keys=True).encode()).hexdigest()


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
    route: dict = {}
    connection: dict = {}
    if config is not None and preset.route is not None:
        prompts = resolve_prompt_texts(config.resolve_prompt_files(preset))
        skills = [
            {"name": name, "text": text}
            for name, text in resolve_skill_fallback_texts(config.skill_definitions, list(preset.skill_refs))
        ]
        route_model = config.routes[preset.route]
        route = _scrub(route_model.model_dump(mode="json"))
        connection_model = config.connections[route_model.connection]
        connection = connection_model.model_dump(mode="json", include=CHILD_CONNECTION_FIELDS)
    preset_body = _scrub(preset.model_dump(mode="json"))
    if provider := child_provider(route):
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
    return body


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
