"""Stream parser registry and shared event/error helpers for print-mode CLIs."""

from __future__ import annotations

import asyncio
from collections.abc import Callable, Mapping
from dataclasses import dataclass, field
import json
import re
from types import MappingProxyType
from typing import TYPE_CHECKING, Any, Protocol

if TYPE_CHECKING:
    from .runtime.base import RuntimeEvent


def _make_runtime_event(
    *,
    kind: str,
    tool_name: str | None = None,
    summary: str | None = None,
    payload: dict[str, Any] | None = None,
) -> RuntimeEvent:
    from .runtime.base import RuntimeEvent

    return RuntimeEvent(kind=kind, tool_name=tool_name, summary=summary, payload=payload)

TERMINAL_FAILURE_STATUSES = frozenset(
    {"ERROR", "FAILED", "CANCELLED", "CANCELED", "TIMEOUT", "MAX_TURNS"}
)
CANONICAL_STATUSES = TERMINAL_FAILURE_STATUSES | frozenset(
    {
        "INVALID_ARGUMENT",
        "DEADLINE_EXCEEDED",
        "NOT_FOUND",
        "ALREADY_EXISTS",
        "PERMISSION_DENIED",
        "RESOURCE_EXHAUSTED",
        "FAILED_PRECONDITION",
        "ABORTED",
        "OUT_OF_RANGE",
        "UNIMPLEMENTED",
        "INTERNAL",
        "UNAVAILABLE",
        "DATA_LOSS",
        "UNAUTHENTICATED",
        "UNKNOWN",
        "RATE_LIMITED",
    }
)
_USAGE_KEYS = frozenset(
    {"input_tokens", "output_tokens", "thinking_tokens", "cache_read_tokens", "total_tokens"}
)
_RESPONSE_STEP_TYPES = frozenset(
    {"", "agent_response", "response", "assistant", "assistant_message", "text"}
)


def parse_json_text(text: str) -> dict[str, Any] | None:
    """Parse a JSON object string, returning None for invalid or non-object payloads."""
    try:
        data = json.loads(text)
    except json.JSONDecodeError:
        return None
    return data if isinstance(data, dict) else None


def extract_session_id(event: dict[str, Any]) -> str | None:
    """Extract a conversation/session identifier from a structured CLI event."""
    for key in (
        "conversation",
        "conversation_id",
        "conversationId",
        "session_id",
        "sessionId",
        "thread_id",
        "run_id",
    ):
        value = event.get(key)
        if isinstance(value, str) and value:
            return value
    for key in ("init", "result", "step_update"):
        nested = event.get(key)
        if isinstance(nested, dict):
            found = extract_session_id(nested)
            if found:
                return found
    return None


def extract_text_delta(event: dict[str, Any]) -> str:
    """Extract response text or text delta from a CLI event object."""
    for key in ("text_delta", "text", "response", "output", "message"):
        value = event.get(key)
        if isinstance(value, str):
            return value
    for key in ("step_update", "result", "content"):
        nested = event.get(key)
        if isinstance(nested, dict):
            found = extract_text_delta(nested)
            if found:
                return found
    return ""


def extract_usage(event: dict[str, Any]) -> dict[str, int] | None:
    """Extract non-negative integer token usage fields from a CLI event."""
    usage = event.get("usage") or event.get("stats")
    if isinstance(usage, dict):
        return {
            key: value
            for key, value in usage.items()
            if key in _USAGE_KEYS
            and isinstance(value, int)
            and not isinstance(value, bool)
            and value >= 0
        } or None
    for key in ("result", "step_update"):
        nested = event.get(key)
        if isinstance(nested, dict):
            found = extract_usage(nested)
            if found:
                return found
    return None


def runtime_event_from_step(step: dict[str, Any]) -> RuntimeEvent | None:
    """Convert an agy tool/checkpoint/subagent step into a sanitized RuntimeEvent."""
    step_type = str(step.get("step_type") or "").lower()
    if step_type not in {"tool", "checkpoint", "subagent"} and not step.get("subagent_info"):
        return None

    tool_info = step.get("tool_info")
    tool_name = step.get("tool_name")
    if not isinstance(tool_name, str) and isinstance(tool_info, dict):
        candidate = tool_info.get("name") or tool_info.get("tool_name") or tool_info.get("toolName")
        tool_name = candidate if isinstance(candidate, str) else None
    if not isinstance(tool_name, str):
        tool_name = None

    state = step.get("state")
    summary_parts = [part for part in (step_type, str(state) if state else None) if part]
    payload: dict[str, Any] = {}
    for key in ("step_index", "state", "duration_seconds"):
        value = step.get(key)
        if value is not None:
            payload[key] = value

    if isinstance(tool_info, dict):
        # Do not persist command lines, arguments, paths, or tool results into the
        # generic activity event: they may contain source code or credentials.
        for key in ("id", "status", "server_name", "serverName"):
            value = tool_info.get(key)
            if isinstance(value, (str, int, float, bool)):
                payload[f"tool_{key}"] = value

    subagent = step.get("subagent_info")
    if isinstance(subagent, dict):
        # Transcript / prompt payloads may contain user code or secrets. Only keep identifiers.
        for key in ("name", "agent_name", "status", "conversation_id"):
            value = subagent.get(key)
            if isinstance(value, (str, int, float, bool)):
                payload[f"subagent_{key}"] = value

    return _make_runtime_event(
        kind="tool" if step_type == "tool" else ("subagent" if subagent else step_type),
        tool_name=tool_name,
        summary=" ".join(summary_parts) or None,
        payload=payload or None,
    )


async def read_stderr_tail(reader: asyncio.StreamReader, *, max_bytes: int = 32768) -> str:
    """Bound retained diagnostics even when the child emits large stderr output."""
    tail = bytearray()
    while chunk := await reader.read(65536):
        tail.extend(chunk)
        if len(tail) > max_bytes:
            del tail[:-max_bytes]
    return tail.decode("utf-8", errors="replace")


def structured_error_fields(payload: dict[str, Any]) -> dict[str, str | int | bool]:
    """Allow typed classification fields, never error messages or arbitrary data."""
    result: dict[str, str | int | bool] = {}
    status = (
        payload.get("status")
        or payload.get("canonical_status")
        or payload.get("canonicalStatus")
    )
    if isinstance(status, str) and status.upper() in CANONICAL_STATUSES:
        result["status"] = status.upper()
    code = payload.get("code")
    if isinstance(code, int) and not isinstance(code, bool) and 0 <= code <= 599:
        result["api_error_status"] = code
    retryable = payload.get("retryable")
    if isinstance(retryable, bool):
        result["retryable"] = retryable
    error_id = payload.get("error_id") or payload.get("errorId")
    if isinstance(error_id, str) and re.fullmatch(r"[0-9a-fA-F-]{8,64}", error_id):
        result["error_id"] = error_id
    return result


def parse_agy_error(stderr: str) -> dict[str, str | int | bool]:
    """Extract structured AGY_ERROR metadata from stderr tail."""
    for line in reversed(stderr.splitlines()):
        if line.startswith("AGY_ERROR:"):
            value = parse_json_text(line.removeprefix("AGY_ERROR:").strip())
            if value is not None:
                return structured_error_fields(value)
    return {}


@dataclass
class PrintCliStreamOutcome:
    """Normalized final state accumulated from a print-CLI stdout stream."""

    saw_init: bool = False
    saw_result: bool = False
    session_id: str | None = None
    result_status: str | None = None
    content: str = ""
    usage: dict[str, Any] = field(
        default_factory=lambda: {
            "source": "unknown",
            "cost": None,
            "input_tokens": None,
            "output_tokens": None,
        }
    )
    turns: int | None = None
    malformed_lines: int = 0
    diagnostics: dict[str, Any] = field(default_factory=dict)
    raw_error_texts: list[str] = field(default_factory=list)


class PrintCliStreamParser(Protocol):
    """Stateful line-by-line parser for a print-CLI stdout protocol."""

    def feed_line(self, line: str) -> list[RuntimeEvent]:
        """Consume one stdout line and return zero or more sanitized progress events."""
        ...

    def finalize(self) -> PrintCliStreamOutcome:
        """Return the accumulated outcome once stdout reaches EOF."""
        ...


class AgyStreamJsonParser:
    """Parser for `agy --output-format stream-json` (`agy_stream_json_v1`) NDJSON."""

    def __init__(self) -> None:
        self._saw_init = False
        self._saw_result = False
        self._session_id: str | None = None
        self._result_status: str | None = None
        self._text_parts: list[str] = []
        self._final_response: str | None = None
        self._usage_tokens: dict[str, int] = {}
        self._turns: int | None = None
        self._malformed_lines = 0
        self._diagnostics: dict[str, Any] = {}
        self._raw_error_texts: list[str] = []

    def feed_line(self, line: str) -> list[RuntimeEvent]:
        stripped = line.strip()
        if not stripped:
            return []
        payload = parse_json_text(stripped)
        if payload is None:
            self._malformed_lines += 1
            return []

        session_id = extract_session_id(payload)
        if session_id and self._session_id is None:
            self._session_id = session_id

        event_type = payload.get("event")
        if not isinstance(event_type, str):
            event_type = payload.get("type") if isinstance(payload.get("type"), str) else ""

        if event_type == "init":
            self._saw_init = True
            init_obj = payload.get("init") if isinstance(payload.get("init"), dict) else {}
            sanitized_payload: dict[str, Any] = {}
            for key in ("model", "permission_mode"):
                value = init_obj.get(key)
                if isinstance(value, str) and value:
                    sanitized_payload[key] = value
            return [_make_runtime_event(kind="init", summary="init", payload=sanitized_payload or None)]

        if event_type == "step_update":
            step = payload.get("step_update")
            step_dict = step if isinstance(step, dict) else payload
            usage = extract_usage(payload)
            if usage:
                self._usage_tokens.update(usage)

            step_event = runtime_event_from_step(step_dict)
            if step_event is not None:
                return [step_event]

            step_type = str(step_dict.get("step_type") or "").lower()
            state = step_dict.get("state")
            if step_type in _RESPONSE_STEP_TYPES:
                delta = extract_text_delta(step_dict)
                if delta:
                    self._text_parts.append(delta)
            elif step_type == "error":
                self._collect_error_metadata(step_dict)

            progress_payload: dict[str, Any] = {}
            for key in ("step_index", "state", "duration_seconds"):
                value = step_dict.get(key)
                if isinstance(value, (str, int, float, bool)):
                    progress_payload[key] = value
            if step_type:
                progress_payload["step_type"] = step_type
            summary = " ".join(part for part in (step_type or "step_update", str(state) if state else "") if part)
            return [
                _make_runtime_event(
                    kind="step_update",
                    summary=summary or None,
                    payload=progress_payload or None,
                )
            ]

        if event_type == "result":
            self._saw_result = True
            result_obj = payload.get("result")
            result_dict = result_obj if isinstance(result_obj, dict) else payload
            status = result_dict.get("status") or payload.get("status")
            if isinstance(status, str) and status.strip():
                self._result_status = status.strip().upper()
            response = result_dict.get("response")
            if isinstance(response, str):
                self._final_response = response
            num_turns = result_dict.get("num_turns")
            if not isinstance(num_turns, int) or isinstance(num_turns, bool):
                num_turns = result_dict.get("turns")
            if isinstance(num_turns, int) and not isinstance(num_turns, bool) and num_turns >= 0:
                self._turns = num_turns
            usage = extract_usage(payload)
            if usage:
                self._usage_tokens.update(usage)
            self._collect_error_metadata(payload)
            if result_dict is not payload:
                self._collect_error_metadata(result_dict)

            result_payload: dict[str, Any] = {}
            if self._result_status:
                result_payload["status"] = self._result_status
            if self._turns is not None:
                result_payload["num_turns"] = self._turns
            duration = result_dict.get("duration_seconds")
            if isinstance(duration, (int, float)) and not isinstance(duration, bool):
                result_payload["duration_seconds"] = duration
            return [
                _make_runtime_event(
                    kind="result",
                    summary=(self._result_status or "result").lower(),
                    payload=result_payload or None,
                )
            ]

        if event_type == "error":
            self._collect_error_metadata(payload)
        return []

    def _collect_error_metadata(self, obj: dict[str, Any]) -> None:
        self._diagnostics.update(structured_error_fields(obj))
        err = obj.get("error")
        if isinstance(err, dict):
            self._diagnostics.update(structured_error_fields(err))
            for key in ("message", "detail", "reason", "status", "code"):
                val = err.get(key)
                if isinstance(val, str) and val.strip():
                    self._raw_error_texts.append(val.strip())
        elif isinstance(err, str) and err.strip():
            self._raw_error_texts.append(err.strip())
        for key in ("error_message", "message", "detail", "reason"):
            val = obj.get(key)
            if isinstance(val, str) and val.strip():
                self._raw_error_texts.append(val.strip())

    def finalize(self) -> PrintCliStreamOutcome:
        content = self._final_response if self._final_response is not None else "".join(self._text_parts)
        input_tokens = self._usage_tokens.get("input_tokens")
        output_tokens = self._usage_tokens.get("output_tokens")
        has_usage = input_tokens is not None or output_tokens is not None
        usage: dict[str, Any] = {
            "source": "reported" if has_usage else "unknown",
            "cost": None,
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
        }
        return PrintCliStreamOutcome(
            saw_init=self._saw_init,
            saw_result=self._saw_result,
            session_id=self._session_id,
            result_status=self._result_status,
            content=content,
            usage=usage,
            turns=self._turns,
            malformed_lines=self._malformed_lines,
            diagnostics=dict(self._diagnostics),
            raw_error_texts=list(self._raw_error_texts),
        )


PRINT_CLI_PARSERS: Mapping[str, Callable[[], PrintCliStreamParser]] = MappingProxyType(
    {
        "agy_stream_json_v1": AgyStreamJsonParser,
    }
)


def create_print_cli_parser(kind: str) -> PrintCliStreamParser:
    """Instantiate a stream parser registered under `kind`."""
    try:
        factory = PRINT_CLI_PARSERS[kind]
    except KeyError as exc:
        raise KeyError(f"Unknown print CLI parser kind: {kind!r}") from exc
    return factory()
