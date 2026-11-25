"""Host-side HTTP MCP relay. Upstream credentials and sessions stay on the host."""

from __future__ import annotations

import asyncio
import base64
import hashlib
import hmac
import json
import re
import secrets
from dataclasses import dataclass, field
from fnmatch import fnmatchcase
from urllib.parse import parse_qsl, quote

import httpx

from .child_mcp import (
    FEATURE, MAX_BODY, MAX_CALLS, MAX_CONCURRENT, MAX_PER_LINK, UPSTREAM_TIMEOUT, lost_result, rpc_body, rpc_error,
    validate_request,
)
from .config import _MCP_REQUEST_HEADER_TEMPLATE, _inject_mcp_request_headers, get_config, resolve_mcp_secrets_async

_MAX_ACTIVE = 64
_active = 0


def publication_version(secret: bytes, name: str, definition) -> str:
    data = json.dumps([name, definition.model_dump(mode="json")], sort_keys=True, separators=(",", ":")).encode()
    return hmac.new(secret, b"host-http-mcp/1\0" + data, hashlib.sha256).hexdigest()


def publication_catalog(secret: bytes) -> list[dict]:
    rows = []
    for name, definition in sorted(get_config().mcps.items()):
        if not definition.publish_to_children:
            continue
        enabled = definition.server.get("enabled_tools")
        listed = isinstance(enabled, list)
        rows.append({
            "name": name, "version": publication_version(secret, name, definition),
            "description": definition.description[:500],
            "tools": [tool[:48] for tool in enabled[:12] if isinstance(tool, str)] if listed else [],
            "all_tools": not listed,
        })
    return rows


def select_publications(config, names: list[str], secret: bytes, live) -> dict[str, str]:
    publications = {}
    for name in names:
        if FEATURE not in live.features or not live.package_match:
            raise ValueError(f"host MCP '{name}' requires a compatible Linux child")
        definition = config.mcps.get(name) if config is not None else None
        if definition is None or not definition.publish_to_children:
            raise ValueError(f"host MCP '{name}' is not published")
        version = publication_version(secret, name, definition)
        if live.mcp_approvals.get(name) != version:
            raise ValueError(f"host MCP '{name}' requires child owner approval for the current published version")
        publications[name] = version
    return publications


def _response_message(raw: bytes, request_id: int | str) -> dict | None:
    body = json.loads(raw)
    if (isinstance(body, dict) and body.get("jsonrpc") == "2.0"
            and type(body.get("id")) is type(request_id) and body["id"] == request_id
            and ("result" in body) != ("error" in body)):
        return body
    return None


_SSE_END = re.compile(rb"\r?\n\r?\n")


async def _read_response(response: httpx.Response, request_id: int | str) -> dict:
    content_type = response.headers.get("content-type", "").split(";", 1)[0].strip().lower()
    if content_type not in {"application/json", "text/event-stream"}:
        raise ValueError("Unsupported MCP response type")
    raw = bytearray()
    total = scan = 0
    async for chunk in response.aiter_raw():
        total += len(chunk)
        if total > MAX_BODY:
            raise ValueError("MCP response exceeds size limit")
        raw.extend(chunk)
        if content_type == "text/event-stream":
            while end := _SSE_END.search(raw, scan):
                event = raw[:end.start()]
                del raw[:end.end()]
                scan = 0
                lines = (line[5:].removeprefix(b" ") for line in event.splitlines() if line.startswith(b"data:"))
                if (data := b"\n".join(lines)) and (body := _response_message(data, request_id)) is not None:
                    return body
            scan = max(0, len(raw) - 3)
    if content_type == "application/json" and (body := _response_message(raw, request_id)) is not None:
        return body
    raise ValueError("MCP response has no matching JSON-RPC ID")


def _credential_needles(values: tuple[str, ...]) -> tuple[str, ...]:
    """Raw, percent-encoded, and base64 forms. Values shorter than 8 characters are ignored."""
    needles: list[str] = []
    seen: set[str] = set()

    def add(text: str) -> None:
        if text and text not in seen:
            seen.add(text)
            needles.append(text)

    for value in values:
        if not isinstance(value, str) or len(value) < 8:
            continue
        add(value)
        encoded = quote(value, safe="")
        if encoded != value:
            add(encoded)
            if encoded.lower() != encoded:
                add(encoded.lower())
        raw = value.encode()
        for blob in (base64.b64encode(raw), base64.urlsafe_b64encode(raw)):
            text = blob.decode("ascii")
            add(text)
            add(text.rstrip("="))
    return tuple(needles)


def _contains_material(value: object, credentials: tuple[str, ...]) -> bool:
    if isinstance(value, str):
        return any(credential in value for credential in credentials)
    if isinstance(value, list):
        return any(_contains_material(item, credentials) for item in value)
    if isinstance(value, dict):
        return any(_contains_material(key, credentials) or _contains_material(item, credentials) for key, item in value.items())
    return False


@dataclass
class _UpstreamSession:
    session_id: str | None = None
    protocol: str | None = None
    initializing: bool = False
    ready: bool = False
    endpoint: httpx.URL | None = None
    close_headers: dict[str, str] = field(default_factory=dict)

    async def close(self) -> None:
        """Best-effort session termination. A hung upstream must not block turn cleanup."""
        if not self.session_id or self.endpoint is None:
            return
        headers = dict(self.close_headers)
        headers["Mcp-Session-Id"] = self.session_id
        if self.protocol:
            headers["MCP-Protocol-Version"] = self.protocol
        try:
            async with asyncio.timeout(2):
                async with httpx.AsyncClient(follow_redirects=False, trust_env=False, timeout=2) as client:
                    await client.delete(self.endpoint, headers=headers)
        except Exception:
            return

    async def call(
        self, server: dict, request: dict, client: httpx.AsyncClient, tool_allowed, caller_values: tuple[str, ...],
    ) -> dict | None:
        method = request["method"]
        if method == "initialize":
            if self.initializing or self.protocol is not None:
                return rpc_error(request, "MCP relay already initialized")
            self.initializing = True
        elif not self.ready and (method != "notifications/initialized" or self.protocol is None):
            return rpc_error(request, "MCP relay must be initialized")
        try:
            endpoint = httpx.URL(server["url"])
            headers = httpx.Headers(server.get("headers") or {})
            self.endpoint = endpoint
            self.close_headers = {
                key: value for key, value in headers.items()
                if key.lower() not in {"accept", "content-type", "accept-encoding", "mcp-session-id", "mcp-protocol-version"}
            }
            credentials = [*headers.values(), *caller_values, endpoint.username, endpoint.password]
            credentials.extend(value for _, value in parse_qsl(endpoint.query.decode("ascii")))
            if authorization := headers.get("Authorization"):
                credentials.append(authorization.partition(" ")[2])
            # Only the host constructs the transport and session headers.
            for name in ("content-length", "transfer-encoding", "host", "connection", "mcp-session-id", "mcp-protocol-version"):
                headers.pop(name, None)
            headers.update({
                "Accept": "application/json, text/event-stream", "Content-Type": "application/json",
                "Accept-Encoding": "identity",
            })
            if self.session_id:
                headers["Mcp-Session-Id"] = self.session_id
                credentials.append(self.session_id)
            if self.protocol:
                headers["MCP-Protocol-Version"] = self.protocol
            async with client.stream("POST", endpoint, content=rpc_body(request), headers=headers) as response:
                response.raise_for_status()
                if response.headers.get("content-encoding", "identity").lower() != "identity":
                    raise ValueError("Compressed MCP reply")
                if method == "notifications/initialized":
                    self.ready = True
                    return None
                body = await _read_response(response, request["id"])
                session_id = response.headers.get("Mcp-Session-Id")
                if session_id:
                    credentials.append(session_id)
                if method == "initialize" and isinstance(result := body.get("result"), dict):
                    protocol = result.get("protocolVersion")
                    if not isinstance(protocol, str) or re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", protocol) is None:
                        raise ValueError("Invalid MCP protocol version")
                    self.protocol, self.session_id = protocol, session_id
                if method == "tools/list" and isinstance(result := body.get("result"), dict) and isinstance(result.get("tools"), list):
                    result["tools"] = [
                        tool for tool in result["tools"]
                        if isinstance(tool, dict) and tool_allowed(tool.get("name"))
                    ]
                if _contains_material(body, _credential_needles(tuple(value for value in credentials if isinstance(value, str)))):
                    raise ValueError("MCP response contains host credential material")
                rpc_body(body)
                return body
        finally:
            if method == "initialize":
                self.initializing = False


def _tool_allowed(server: dict, preset, server_name: str, acp: bool, name: object) -> bool:
    if not isinstance(name, str) or not name:
        return False
    enabled = server.get("enabled_tools")
    disabled = server.get("disabled_tools")
    if (enabled is not None and (not isinstance(enabled, list) or name not in enabled)
            or isinstance(disabled, list) and name in disabled):
        return False
    if acp:
        identifiers = {"other", f"{server_name}__{name}"}
        return identifiers.isdisjoint(preset.deny) and (preset.tools is None or not identifiers.isdisjoint(preset.tools))
    prefix = f"mcp__{server_name}"
    return not any(pattern == prefix or fnmatchcase(f"{prefix}__{name}", pattern) for pattern in preset.deny)


class HostMcpTurn:
    def __init__(
        self, hub, live, stream: int, alias: str, publications: dict[str, str],
        headers: dict[str, str], timeout: float,
    ):
        self.hub, self.live, self.stream, self.alias = hub, live, stream, alias
        self.publications = publications
        self.headers = {key.lower(): value for key, value in headers.items()}
        self.deadline = asyncio.get_running_loop().time() + timeout
        self.grant = secrets.token_hex(32)
        self.busy_reply: asyncio.Task | None = None
        self.sessions: dict[str, _UpstreamSession] = {}
        self.tasks: set[asyncio.Task] = set()
        self.seen: set[int] = set()
        self.sent_tool_call = False
        self.closed = False

    def _definition(self, name: str, version: str):
        cfg = get_config()
        preset = cfg.models.get(self.alias)
        definition = cfg.mcps.get(name)
        if (asyncio.get_running_loop().time() >= self.deadline or self.hub.live_for(self.live.name) is not self.live
                or preset is None or preset.on != f"child:{self.live.name}"
                or f"host:{name}" not in preset.mcp_refs or self.publications.get(name) != version
                or self.live.mcp_approvals.get(name) != version or definition is None or not definition.publish_to_children
                or publication_version(self.hub.identity.secret, name, definition) != version):
            raise ValueError("MCP relay authorization is unavailable or changed")
        route = cfg.routes.get(preset.route)
        return definition, preset, route is not None and route.driver == "cli.acp"

    def accept(self, payload: dict) -> None:
        global _active
        call_id, name, version = (payload.get(key) for key in ("call", "name", "version"))
        if (self.closed or type(call_id) is not int or not 1 <= call_id <= MAX_CALLS or call_id in self.seen
                or not isinstance(name, str) or not isinstance(version, str) or payload.get("grant") != self.grant):
            return
        self.seen.add(call_id)
        if len(self.tasks) >= MAX_CONCURRENT or self.live.mcp_active >= MAX_PER_LINK or _active >= _MAX_ACTIVE:
            if self.busy_reply is None or self.busy_reply.done():
                body = rpc_error(payload.get("request"), "MCP relay concurrency limit reached")
                self.busy_reply = asyncio.create_task(self._reply(call_id, body))
            return
        self.live.mcp_active += 1
        _active += 1
        task = asyncio.create_task(self._serve(call_id, name, version, payload.get("request")))
        self.tasks.add(task)
        task.add_done_callback(self._finished)

    def _finished(self, task: asyncio.Task) -> None:
        global _active
        self.tasks.discard(task)
        self.live.mcp_active -= 1
        _active -= 1

    async def _serve(self, call_id: int, name: str, version: str, raw: object) -> None:
        request = None
        may_have_run = False
        deadline = min(self.deadline, asyncio.get_running_loop().time() + UPSTREAM_TIMEOUT)
        try:
            async with asyncio.timeout_at(deadline):
                request = validate_request(raw)
                definition, _, _ = self._definition(name, version)
                method = request["method"]
                tool = (request.get("params") or {}).get("name")
                servers = await resolve_mcp_secrets_async({name: definition.server})
                template_headers = servers[name].get("headers") or {}
                caller_values = tuple(
                    self.headers[header.lower()] for value in template_headers.values()
                    for header in _MCP_REQUEST_HEADER_TEMPLATE.findall(value) if header.lower() in self.headers
                )
                server = _inject_mcp_request_headers(servers, self.headers)[name]
                definition, preset, acp = self._definition(name, version)

                def tool_allowed(tool_name: object) -> bool:
                    return _tool_allowed(definition.server, preset, name, acp, tool_name)

                if method == "tools/call" and not tool_allowed(tool):
                    raise ValueError("MCP tool is outside the published configuration")
                session = self.sessions.setdefault(name, _UpstreamSession())
                async with httpx.AsyncClient(follow_redirects=False, trust_env=False, timeout=UPSTREAM_TIMEOUT) as http:
                    if method == "tools/call" and session.ready:
                        may_have_run = self.sent_tool_call = True
                    body = await session.call(server, request, http, tool_allowed, caller_values)
                if self._definition(name, version) != (definition, preset, acp):
                    raise ValueError("MCP relay alias changed during the request")
        except Exception:
            message = lost_result(request) if may_have_run else "MCP relay request refused or upstream unavailable"
            body = rpc_error(raw, message)
        await self._reply(call_id, body)

    async def _reply(self, call_id: int, body: dict | None) -> bool:
        try:
            async with asyncio.timeout(2):
                return await self.hub.send_frame(
                    self.live.name, self.stream, "mcp_response", {"call": call_id, "response": body}, link=self.live,
                )
        except TimeoutError:
            return False

    def cancel(self) -> None:
        self.closed = True
        for task in self.tasks:
            task.cancel()
        if self.busy_reply is not None:
            self.busy_reply.cancel()

    async def close(self) -> None:
        self.cancel()
        tasks = list(self.tasks)
        if self.busy_reply is not None:
            tasks.append(self.busy_reply)
        await asyncio.gather(*tasks, return_exceptions=True)
        await asyncio.gather(*(session.close() for session in self.sessions.values()), return_exceptions=True)
