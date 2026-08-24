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
_IGNORED_CLI_KEYS = {"command", "args", "output_format", "stream_partial_output", "force", "resume_flag"}


@dataclass(slots=True)
class CursorRuntimeSession:
    """Cursor SDK の local agent を RuntimeSession 境界へ適合させる。"""

    model: str | None
    cwd: str
    config: dict[str, Any] = field(default_factory=dict)
    session_id: str | None = None
    system_preamble: str | None = None
    mcp_servers: dict[str, Any] = field(default_factory=dict)
    tools: list[str] | None = None
    disallowed_tools: list[str] = field(default_factory=list)
    agents: dict[str, Any] = field(default_factory=dict)
    setting_sources: list[str] | None = None
    mode: str | None = None
    provider: str = "cursor"
    _client: Any = field(default=None, init=False, repr=False)
    _agent: Any = field(default=None, init=False, repr=False)

    async def disconnect(self) -> None:
        """agent と SDK bridge を順に閉じ、ローカル資源を解放する。"""
        try:
            if self._agent is not None:
                await self._agent.close()
        finally:
            self._agent = None
            if self._client is not None:
                await self._client.aclose()
                self._client = None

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
        agent = await self._ensure_agent()
        if self.system_preamble and self.session_id is None:
            if isinstance(prompt, str):
                prompt = f"{self.system_preamble}\n\n{prompt}"
            else:
                prompt = [RuntimeTextInput(self.system_preamble), *prompt]
        timeout = _resolve_timeout(self.config)
        chunks: list[str] = []
        turn_emitted = False
        try:
            async with asyncio.timeout(timeout) as timeout_cm:
                run = await agent.send(_cursor_user_message(prompt))
                async for event in run.events():
                    timeout_cm.reschedule(asyncio.get_running_loop().time() + timeout)
                    message = getattr(event, "sdk_message", None)
                    message_type = getattr(message, "type", "")

                    # Cursor は SDKMessage に明示的な turn message を持たない。
                    # structured activity がある run だけ turn を補い、従来の
                    # assistant-text-only stream の item 列は変えない。
                    if not turn_emitted and message_type in {"thinking", "tool_call", "task"}:
                        turn_emitted = True
                        yield RuntimeEvent(
                            kind="turn",
                            summary="Assistant turn 1",
                            payload={"turn": 1},
                        )

                    activity = _runtime_event_from_message(message)
                    if activity is not None:
                        yield activity

                    if message_type == "assistant":
                        for block in getattr(getattr(message, "message", None), "content", ()):
                            text = getattr(block, "text", "")
                            if text:
                                chunks.append(text)
                                yield text

                    error = _event_error(event, message)
                    if error:
                        yield RuntimeEvent(
                            kind="error",
                            summary=_summarize(error),
                            payload={"error": _truncate(error)},
                        )
                        raise RuntimeError(error)
                usage = _normalize_usage(getattr(run, "usage", None))
        except TimeoutError:
            raise RuntimeError(f"cursor が {timeout:g} 秒間イベントを返しませんでした (idle timeout)") from None
        except RuntimeError:
            raise
        except Exception as exc:
            raise RuntimeError(f"Cursor SDK error: {exc}") from exc
        self.session_id = getattr(agent, "agent_id", None) or self.session_id
        yield RuntimeResult("".join(chunks), usage, self.session_id, self.provider)

    async def _ensure_agent(self) -> Any:
        if self._agent is not None:
            return self._agent
        api_key = get_config().resolve_setting("cursor_api_key", "CURSOR_API_KEY")
        if not api_key:
            raise RuntimeError("Cursor SDK の API key が未設定です。Settings 画面または CURSOR_API_KEY で設定してください")
        self._client = await AsyncClient.launch_bridge(workspace=self.cwd)
        options = AgentOptions(
            model={"id": self.model} if self.model else None,
            api_key=api_key,
            local=LocalAgentOptions(cwd=self.cwd, setting_sources=self.setting_sources),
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
    cursor_agents = _to_sdk_agents(translated.agents)
    setting_sources = _cursor_setting_sources(preset.setting_sources)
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
    for key in _IGNORED_CLI_KEYS & set((preset.cursor or {}).keys()):
        log.debug("cursor.cli_config.ignored", key=key)
    return CursorRuntimeSession(
        model=preset.model,
        cwd=str(Path(cwd).expanduser()),
        config=apply_common_timeout(dict(preset.cursor or {}), translated.timeout_seconds),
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
        mode="plan" if preset.permission_mode == "plan" else None,
    )


def _to_sdk_agents(agents: dict[str, Any]) -> dict[str, AgentDefinition]:
    """共通 agent 定義を Cursor SDK 1.x の inline subagent へ変換する。"""
    resolved: dict[str, AgentDefinition] = {}
    for name, agent in agents.items():
        model = agent.model if agent.model == "inherit" else None
        if agent.model != "inherit":
            log.warning(
                "cursor.agent.model_alias_unsupported",
                agent=name,
                model=agent.model,
            )
        if agent.tools:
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


def _cursor_setting_sources(sources: list[str] | None) -> list[str] | None:
    """共通 setting source のうち Cursor SDK 1.x と共通する値だけを渡す。"""
    if sources is None:
        return None
    supported = [source for source in sources if source in {"user", "project"}]
    unsupported = [source for source in sources if source not in {"user", "project"}]
    if unsupported:
        log.warning("cursor.setting_sources_unsupported", sources=unsupported)
    return supported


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


def _normalize_usage(usage: TokenUsage | Any) -> dict[str, int] | None:
    if usage is None:
        return None
    return {key: int(getattr(usage, key, 0)) for key in ("input_tokens", "output_tokens", "cache_read_tokens", "cache_write_tokens", "total_tokens")}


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
