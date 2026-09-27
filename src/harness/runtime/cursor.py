"""Cursor Python SDK provider adapter."""

from __future__ import annotations

import asyncio
import json
import os
from collections.abc import AsyncIterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from cursor_sdk import (
    AgentDefinition, AgentOptions, AsyncAgent, AsyncClient, HttpMcpServerConfig,
    LocalAgentOptions, SDKImage, SseMcpServerConfig, StdioMcpServerConfig,
    TokenUsage, UserMessage,
)

from ..config import get_config
from ..logging_setup import log
from .base import (
    RuntimeEvent,
    RuntimeImageInput,
    RuntimePrompt,
    RuntimeResult,
    RuntimeTextInput,
    image_data_url_parts,
    prompt_text,
)
from .translation import apply_common_timeout, translate_runtime_config

_DEFAULT_TIMEOUT_SECONDS = 600.0
_SUMMARY_LIMIT = 500
_CURSOR_SETTING_SOURCES = frozenset({"user", "project", "team", "mdm", "plugins", "all"})
_CURSOR_AGENT_TIERS = frozenset({"haiku", "sonnet", "opus"})
_IGNORED_CLI_KEYS = {"command", "args", "output_format", "stream_partial_output", "force", "resume_flag"}
_CURSOR_AUTH_RECOVERY_MARKERS = (
    "try logging out and back in",
    "error_not_logged_in",
)
_MAX_AUTH_RECOVERY_ATTEMPTS = 1
# 共通 effort を Cursor へ転送してよいと見なす値の fallback。正本は model ごとの
# Cursor catalog (model_details.parameters[id="effort"].values) で、これはそれを
# 引けない session 構築時にだけ使う推定値。admin.js の CURSOR_EFFORT_FALLBACK と
# 対で維持すること。
_CURSOR_FALLBACK_EFFORTS = frozenset({"low", "medium", "high", "xhigh"})


@dataclass(slots=True)
class CursorRuntimeSession:
    """Cursor SDK の local agent を RuntimeSession 境界へ適合させる。"""

    model: str | None
    cwd: str
    config: dict[str, Any] = field(default_factory=dict)
    model_params: dict[str, str] = field(default_factory=dict)
    session_id: str | None = None
    system_preamble: str | None = None
    mcp_servers: dict[str, Any] = field(default_factory=dict)
    tools: list[str] | None = None
    disallowed_tools: list[str] = field(default_factory=list)
    agents: dict[str, Any] = field(default_factory=dict)
    setting_sources: list[str] | None = None
    sandbox_options: dict[str, Any] | None = None
    mode: str | None = None
    provider: str = "cursor"
    _client: Any = field(default=None, init=False, repr=False)
    _agent: Any = field(default=None, init=False, repr=False)

    async def disconnect(self) -> None:
        """agent と SDK bridge を順に閉じ、ローカル資源を解放する。"""
        agent = self._agent
        client = self._client
        # close 自体が失敗しても、次回 _ensure_agent() が stale object を再利用しない
        # よう参照は先に外す。
        self._agent = None
        self._client = None
        try:
            if agent is not None:
                await agent.close()
        finally:
            if client is not None:
                await client.aclose()

    async def ask(self, prompt: RuntimePrompt) -> RuntimeResult:
        """stream の最終結果を非ストリーミング呼び出しへ集約する。"""
        chunks: list[str] = []
        result: RuntimeResult | None = None
        async for item in self.stream(prompt):
            if isinstance(item, RuntimeResult):
                result = item
            elif isinstance(item, str):
                chunks.append(item)
        assert result is not None
        return RuntimeResult("".join(chunks), result.usage, result.runtime_session_id, self.provider)

    async def stream(
        self, prompt: RuntimePrompt
    ) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        """Cursor SDK の本文と activity を共通 runtime event へ変換して流す。"""
        if self.system_preamble and self.session_id is None:
            if isinstance(prompt, str):
                prompt = f"{self.system_preamble}\n\n{prompt}"
            else:
                prompt = [RuntimeTextInput(self.system_preamble), *prompt]
        timeout = _resolve_timeout(self.config)

        for attempt in range(_MAX_AUTH_RECOVERY_ATTEMPTS + 1):
            agent = None
            chunks: list[str] = []
            turn_emitted = False
            output_emitted = False
            try:
                agent = await self._ensure_agent()
                async with asyncio.timeout(timeout) as timeout_cm:
                    run = await agent.send(_cursor_user_message(prompt))
                    async for event in run.events():
                        timeout_cm.reschedule(asyncio.get_running_loop().time() + timeout)
                        message = getattr(event, "sdk_message", None)
                        message_type = getattr(message, "type", "")

                        # 認証失効は user-visible event を流す前なら bridge を作り直して
                        # 1 回だけ再試行できる。途中出力後は tool の二重実行などを避ける。
                        error = _event_error(event, message)
                        if error:
                            if (
                                attempt < _MAX_AUTH_RECOVERY_ATTEMPTS
                                and not output_emitted
                                and _is_recoverable_auth_error(error)
                            ):
                                raise RuntimeError(error)
                            output_emitted = True
                            yield RuntimeEvent(
                                kind="error",
                                summary=_summarize(error),
                                payload={"error": _truncate(error)},
                            )
                            raise RuntimeError(error)

                        # Cursor は SDKMessage に明示的な turn message を持たない。
                        # structured activity がある run だけ turn を補い、従来の
                        # assistant-text-only stream の item 列は変えない。
                        if not turn_emitted and message_type in {"thinking", "tool_call", "task"}:
                            turn_emitted = True
                            output_emitted = True
                            yield RuntimeEvent(
                                kind="turn",
                                summary="Assistant turn 1",
                                payload={"turn": 1},
                            )

                        activity = _runtime_event_from_message(message)
                        if activity is not None:
                            output_emitted = True
                            yield activity

                        if message_type == "assistant":
                            for block in getattr(getattr(message, "message", None), "content", ()):
                                text = getattr(block, "text", "")
                                if text:
                                    chunks.append(text)
                                    output_emitted = True
                                    yield text
                    usage = _normalize_usage(getattr(run, "usage", None))
            except TimeoutError:
                raise RuntimeError(f"cursor が {timeout:g} 秒間イベントを返しませんでした (idle timeout)") from None
            except Exception as exc:
                if (
                    attempt < _MAX_AUTH_RECOVERY_ATTEMPTS
                    and not output_emitted
                    and _is_recoverable_auth_error(str(exc))
                ):
                    self.session_id = getattr(agent, "agent_id", None) or self.session_id
                    await self._recover_auth_connection(str(exc))
                    continue
                if isinstance(exc, RuntimeError):
                    raise
                raise RuntimeError(f"Cursor SDK error: {exc}") from exc

            self.session_id = getattr(agent, "agent_id", None) or self.session_id
            yield RuntimeResult("".join(chunks), usage, self.session_id, self.provider)
            return

    async def _recover_auth_connection(self, error: str) -> None:
        """stale な local bridge の認証状態を破棄し、次回接続を fresh にする。"""
        log.warning(
            "cursor.auth_recovery",
            session_id=self.session_id,
            error=_summarize(error),
        )
        try:
            await self.disconnect()
        except Exception as exc:
            # disconnect() は先に参照を外すため、close が失敗しても再接続は可能。
            log.warning(
                "cursor.auth_recovery_cleanup_failed",
                error=_summarize(str(exc)),
            )

    async def _ensure_agent(self) -> Any:
        if self._agent is not None:
            return self._agent
        api_key = get_config().resolve_setting("cursor_api_key", "CURSOR_API_KEY")
        if not api_key:
            raise RuntimeError("Cursor SDK の API key が未設定です。Settings 画面または CURSOR_API_KEY で設定してください")
        self._client = await AsyncClient.launch_bridge(workspace=self.cwd)
        model_selection = None
        if self.model:
            model_selection = {"id": self.model}
            if self.model_params:
                model_selection["params"] = [
                    {"id": key, "value": value}
                    for key, value in self.model_params.items()
                ]
        options = AgentOptions(
            model=model_selection,
            api_key=api_key,
            local=LocalAgentOptions(
                cwd=self.cwd,
                setting_sources=self.setting_sources,
                sandbox_options=self.sandbox_options,
            ),
            mcp_servers=self.mcp_servers or None,
            tools=self.tools,
            disallowed_tools=self.disallowed_tools or None,
            agents=self.agents or None,
            mode=self.mode,
        )
        try:
            if self.session_id:
                self._agent = await AsyncAgent.resume(self.session_id, options, client=self._client)
            else:
                self._agent = await AsyncAgent.create(options, client=self._client, api_key=api_key)
        except Exception:
            await self._client.aclose()
            self._client = None
            raise
        return self._agent


def _cursor_user_message(prompt: RuntimePrompt):
    """runtime 共通入力を Cursor SDK の UserMessage へ変換する。"""
    if isinstance(prompt, str):
        return prompt
    images: list[SDKImage] = []
    for part in prompt:
        if not isinstance(part, RuntimeImageInput):
            continue
        data_url = image_data_url_parts(part.url)
        if data_url is None:
            images.append(SDKImage.from_url(part.url))
        else:
            media_type, data = data_url
            images.append(SDKImage.from_data(data, media_type))
    return UserMessage(text=prompt_text(prompt), images=images)


def build_cursor_session(
    preset,
    cwd_override: str | None,
    session_id: str | None,
    request_headers: dict[str, str] | None = None,
) -> CursorRuntimeSession:
    """preset の prompt/MCP resource を Cursor SDK の設定へ変換する。"""
    from ..config import get_config

    cwd = os.path.expanduser(cwd_override) if cwd_override is not None else preset.cwd
    cfg = get_config()
    translated = translate_runtime_config(cfg, preset, request_headers)
    cursor_config = apply_common_timeout(dict(preset.cursor or {}), translated.timeout_seconds)
    agent_models = _cursor_agent_models(cursor_config.get("agent_models"))
    cursor_agents = _to_sdk_agents(translated.agents, agent_models)

    explicit_setting_sources = "setting_sources" in cursor_config
    raw_setting_sources = (
        cursor_config.get("setting_sources")
        if explicit_setting_sources
        else preset.setting_sources
    )
    setting_sources = _cursor_setting_sources(
        raw_setting_sources,
        strict=explicit_setting_sources,
    )
    if preset.require_isolation and setting_sources:
        raise ValueError(
            "cursor provider は require_isolation=True のとき setting_sources を有効化できません"
        )
    sandbox_options = _cursor_sandbox_options(cursor_config.get("sandbox_options"))
    model_params = _cursor_model_params(cursor_config.get("model_params"))
    # Common effort is a portable AHS knob. Cursor exposes the same concept as
    # model parameter id "effort"; an explicit cursor.model_params.effort wins.
    if translated.effort is not None:
        if (
            "effort" not in model_params
            and translated.effort not in _CURSOR_FALLBACK_EFFORTS
        ):
            # catalog を引けない以上 drop は断定が過ぎるため転送はする。ただし
            # 以前は unsupported として黙殺されていた値なので、実行時に Cursor
            # 側が拒否したときに原因を辿れるよう警告だけ残す。
            log.warning(
                "cursor.effort_outside_fallback",
                effort=translated.effort,
                fallback=sorted(_CURSOR_FALLBACK_EFFORTS),
            )
        model_params.setdefault("effort", translated.effort)

    if (
        translated.plugin_paths
        or translated.skills
        or translated.unsupported_fields
    ):
        log.warning(
            "cursor.runtime_resources_unsupported",
            plugins=list(translated.plugin_paths),
            skills=[skill.name for skill in translated.skills],
            fields=list(translated.unsupported_fields),
        )
    for key in _IGNORED_CLI_KEYS & set(cursor_config.keys()):
        log.debug("cursor.cli_config.ignored", key=key)
    return CursorRuntimeSession(
        model=preset.model,
        cwd=str(Path(cwd).expanduser()),
        config=cursor_config,
        model_params=model_params,
        session_id=session_id or None,
        system_preamble=translated.instructions,
        mcp_servers={
            name: mapped
            for name, server in translated.mcp_servers.items()
            if (mapped := _to_sdk_mcp(name, server)) is not None
        },
        tools=preset.tools,
        disallowed_tools=list(preset.deny),
        agents=cursor_agents,
        setting_sources=setting_sources,
        sandbox_options=sandbox_options,
        mode="plan" if preset.permission_mode == "plan" else None,
    )


def _cursor_agent_models(value: object) -> dict[str, str]:
    """共通 subagent tier を Cursor model ID へ変換する明示マップを検証する。"""
    if value is None:
        return {}
    if not isinstance(value, dict):
        raise ValueError("cursor.agent_models は object で指定してください")
    if not all(isinstance(tier, str) for tier in value):
        raise ValueError("cursor.agent_models の tier 名は文字列で指定してください")
    unsupported = [tier for tier in value if tier not in _CURSOR_AGENT_TIERS]
    if unsupported:
        raise ValueError(
            "cursor.agent_models に未対応の tier があります: "
            + ", ".join(sorted(unsupported))
        )
    resolved: dict[str, str] = {}
    for tier, model in value.items():
        if not isinstance(model, str) or not model.strip():
            raise ValueError(
                f"cursor.agent_models.{tier} は空でない文字列の model ID で指定してください"
            )
        resolved[tier] = model.strip()
    return resolved


def _to_sdk_agents(
    agents: dict[str, Any],
    model_overrides: dict[str, str] | None = None,
) -> dict[str, AgentDefinition]:
    """共通 agent 定義を Cursor SDK 1.x の inline subagent へ変換する。"""
    resolved: dict[str, AgentDefinition] = {}
    model_overrides = model_overrides or {}
    for name, agent in agents.items():
        if agent.model == "inherit":
            model: str | None = "inherit"
        else:
            model = model_overrides.get(agent.model)
            if model is None:
                log.warning(
                    "cursor.agent.model_alias_unsupported",
                    agent=name,
                    model=agent.model,
                )
        if agent.tools:
            # Cursor SDK 1.0.27 の AgentDefinition には top-level AgentOptions と
            # 同型の built-in tool allowlist がないため、ここは偽装せず可視化する。
            log.warning(
                "cursor.agent.tools_unsupported",
                agent=name,
                tools=agent.tools,
            )
        resolved[name] = AgentDefinition(
            description=agent.description,
            prompt=agent.prompt,
            model=model,
        )
    return resolved


def _cursor_model_params(value: object) -> dict[str, str]:
    """Cursor ModelSelection.params 用の key/value を検証・文字列化する。"""
    if value is None:
        return {}
    if not isinstance(value, dict):
        raise ValueError("cursor.model_params は object で指定してください")
    resolved: dict[str, str] = {}
    for raw_key, raw_value in value.items():
        if not isinstance(raw_key, str) or not raw_key.strip():
            raise ValueError("cursor.model_params の key は空でない文字列で指定してください")
        key = raw_key.strip()
        if isinstance(raw_value, bool):
            text = "true" if raw_value else "false"
        elif isinstance(raw_value, (str, int, float)):
            text = str(raw_value)
        else:
            raise ValueError(
                f"cursor.model_params.{key} は string / number / boolean で指定してください"
            )
        resolved[key] = text
    return resolved


def _cursor_setting_sources(
    sources: object,
    *,
    strict: bool = False,
) -> list[str] | None:
    """Cursor local agent が読める ambient setting layer を正規化する。

    共通 ModelPreset.setting_sources 由来では Claude 専用の ``local`` を従来どおり
    warning + drop する。``cursor.setting_sources`` を明示した場合は Cursor native
    語彙として扱い、typo を silent ignore せず fail-fast する。
    """
    if sources is None:
        return None
    if not isinstance(sources, list) or not all(isinstance(source, str) for source in sources):
        raise ValueError("cursor setting_sources は文字列リストで指定してください")
    supported = [source for source in sources if source in _CURSOR_SETTING_SOURCES]
    unsupported = [source for source in sources if source not in _CURSOR_SETTING_SOURCES]
    if unsupported and strict:
        raise ValueError(
            "cursor.setting_sources に未対応の値があります: " + ", ".join(unsupported)
        )
    if unsupported:
        log.warning("cursor.setting_sources_unsupported", sources=unsupported)
    return supported


def _cursor_sandbox_options(value: object) -> dict[str, Any] | None:
    """Cursor SDK の local.sandbox_options を provider config から安全に受け取る。"""
    if value is None:
        return None
    if not isinstance(value, dict):
        raise ValueError("cursor.sandbox_options は object で指定してください")
    enabled = value.get("enabled")
    if enabled is not None and not isinstance(enabled, bool):
        raise ValueError("cursor.sandbox_options.enabled は boolean で指定してください")
    return dict(value)


def _to_sdk_mcp(name: str, server: dict[str, Any]) -> Any:
    stype = server.get("type") or ("stdio" if "command" in server else None)
    if stype == "stdio":
        return StdioMcpServerConfig(**{key: server[key] for key in ("command", "args", "env", "cwd") if key in server})
    if stype == "http":
        return HttpMcpServerConfig(**{key: server[key] for key in ("type", "url", "headers") if key in server})
    if stype == "sse":
        return SseMcpServerConfig(**{key: server[key] for key in ("type", "url", "headers") if key in server})
    log.warning("cursor.mcp_unsupported", name=name, type=stype)
    return None


def _resolve_timeout(config: dict[str, Any]) -> float:
    timeout = config.get("timeout")
    return float(timeout) if isinstance(timeout, (int, float)) and timeout > 0 else _DEFAULT_TIMEOUT_SECONDS


def _normalize_usage(usage: TokenUsage | Any) -> dict[str, int | None] | None:
    if usage is None:
        return None
    return {key: int(value) if (value := getattr(usage, key, None)) is not None else None
            for key in ("input_tokens", "output_tokens", "cache_read_tokens", "cache_write_tokens", "total_tokens")}


def _runtime_event_from_message(message: Any) -> RuntimeEvent | None:
    """Cursor SDKMessage を AHS 共通の activity event へ防御的に変換する。"""
    if message is None:
        return None
    message_type = getattr(message, "type", "")
    if message_type == "tool_call":
        status = str(getattr(message, "status", "")).lower()
        tool_name = str(getattr(message, "name", "") or "tool")
        call_id = getattr(message, "call_id", None)
        truncated = bool(getattr(message, "truncated", False))
        if status == "running":
            args = getattr(message, "args", None)
            return RuntimeEvent(
                kind="tool_use",
                tool_name=tool_name,
                summary=_summarize(_json_text(args)),
                payload={
                    "tool_use_id": call_id,
                    "input": _truncate_value(args),
                    "truncated": truncated,
                },
            )
        if status in {"completed", "error", "failed"}:
            result = getattr(message, "result", None)
            is_error = status in {"error", "failed"}
            return RuntimeEvent(
                kind="tool_result",
                tool_name=tool_name,
                summary=_summarize(f"{'error' if is_error else 'ok'}: {_json_text(result)}"),
                payload={
                    "tool_use_id": call_id,
                    "is_error": is_error,
                    "output": _truncate_value(result),
                    "truncated": truncated,
                },
            )
    if message_type == "thinking":
        text = str(getattr(message, "text", "") or "")
        return RuntimeEvent(
            kind="thinking",
            summary=_summarize(text),
            payload={"text": _truncate(text)},
        )
    if message_type == "task":
        status = str(getattr(message, "status", "") or "")
        text = str(getattr(message, "text", "") or "")
        return RuntimeEvent(
            kind="task",
            summary=_summarize(f"{status}: {text}" if status else text),
            payload={"status": status, "text": _truncate(text)},
        )
    return None


def _event_error(event: Any, message: Any) -> str | None:
    result = getattr(event, "result", None)
    if isinstance(result, dict) and str(result.get("status", "")).lower() in {"error", "failed"}:
        return str(result.get("error") or result.get("message") or result)
    if getattr(message, "type", "") == "status" and str(getattr(message, "status", "")).lower() in {"error", "failed"}:
        return getattr(message, "message", "Cursor SDK error")
    return None


def _is_recoverable_auth_error(error: str) -> bool:
    """Cursor local bridge の既知の stale-auth 症状だけを recovery 対象にする。"""
    normalized = " ".join(error.lower().split())
    return any(marker in normalized for marker in _CURSOR_AUTH_RECOVERY_MARKERS)


def _truncate(value: str) -> str:
    return value[:_SUMMARY_LIMIT]


def _summarize(value: str) -> str:
    return _truncate(" ".join(value.split()))


def _json_text(value: object) -> str:
    if value is None:
        return ""
    if isinstance(value, str):
        return value
    return json.dumps(value, ensure_ascii=False, default=str)


def _truncate_value(value: object) -> object:
    if isinstance(value, str):
        return _truncate(value)
    return _truncate(_json_text(value))
