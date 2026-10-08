"""ネット隔離 provider から固定 OpenAI endpoint への bounded TLS reverse proxy。"""

import asyncio
import contextlib
import ipaddress
import json
import os
from pathlib import Path
import socket
import ssl
import tempfile

from .codex_request_policy import parse_json, validate_input


_HOST = "api.openai.com"
_MAX_HEADER = 16384
_MAX_BODY = 2 * 1024 * 1024
_METADATA_HEADERS = {"x-client-request-id", "x-codex-turn-metadata", "x-codex-beta-features",
                     "x-codex-window-id", "session-id", "thread-id", "x-openai-internal-codex-responses-lite"}
_HEADERS = {"host", "authorization", "content-length", "content-type", "accept", "user-agent", "connection",
            "originator"} | _METADATA_HEADERS
_FIELDS = {"model", "instructions", "input", "tools", "tool_choice", "parallel_tool_calls", "reasoning",
           "store", "stream", "include", "prompt_cache_key", "text", "max_output_tokens", "service_tier",
           "client_metadata"}


def parse_request(header: bytes) -> tuple[bytes, int]:
    """request target/authority/framing を閉じ、Host と接続設定を固定する。"""
    if len(header) > _MAX_HEADER or not header.endswith(b"\r\n\r\n"):
        raise ValueError("egress_denied")
    lines = header.decode("ascii").split("\r\n")
    method, target, protocol = lines[0].split(" ")
    if (method, target) != ("POST", "/v1/responses") or protocol != "HTTP/1.1":
        raise ValueError("egress_denied")
    values = {}
    for line in lines[1:-2]:
        name, value = line.split(":", 1)
        name = name.lower()
        if (not name or not all(c.isalnum() or c == "-" for c in name)
                or name in values or any(ord(c) < 32 and c != "\t" for c in value)):
            raise ValueError("egress_denied")
        values[name] = value.strip()
    if (set(values) - _HEADERS or values.get("host") != "127.0.0.1:18080"
            or any(name in values for name in {"transfer-encoding", "upgrade", "proxy-authorization",
                                               "proxy-connection", "forwarded", "x-forwarded-host"})
            or values.get("connection", "close").lower() not in {"close", "keep-alive"}):
        raise ValueError("egress_denied")
    length = values.get("content-length", "0")
    if not length.isdecimal() or len(length) > 8 or int(length) > _MAX_BODY:
        raise ValueError("egress_denied")
    if int(length) == 0:
        raise ValueError("egress_denied")
    # 固定 CLI の session/診断 metadata は受理するが upstream には転送しない。
    # 特に internal transport header は endpoint の API 動作を変更させない。
    values = {name: value for name, value in values.items() if name not in _METADATA_HEADERS}
    values.update({"host": _HOST, "connection": "close", "content-length": str(int(length))})
    result = f"{method} {target} HTTP/1.1\r\n" + "".join(f"{k}: {v}\r\n" for k, v in values.items()) + "\r\n"
    return result.encode("ascii"), int(length)


async def connect_endpoint():
    """全 DNS 回答を検査し public IP に直接接続する。環境 proxy は解釈しない。"""
    records = await asyncio.get_running_loop().getaddrinfo(_HOST, 443, type=socket.SOCK_STREAM)
    addresses = list(dict.fromkeys(item[4][0] for item in records))
    if not addresses or any(not public_address(value) for value in addresses):
        raise ValueError("egress_denied")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_verify_locations(cafile="/etc/ssl/certs/ca-certificates.crt")
    # IP を固定して DNS の再解決を避け、certificate/SNI は固定 endpoint を使う。
    return await asyncio.open_connection(addresses[0], 443, ssl=context, server_hostname=_HOST,
                                         ssl_handshake_timeout=5)


def public_address(value):
    address = ipaddress.ip_address(value)
    return (address.is_global and not address.is_multicast and not address.is_unspecified
            and not address.is_reserved and not address.is_link_local and not address.is_loopback
            and not (isinstance(address, ipaddress.IPv6Address) and (address.ipv4_mapped or address.is_site_local)))


class CodexEgress:
    """専用 UNIX socket だけを公開する。停止時は全 upstream connection の収束を確認する。"""

    def __init__(self, timeout: float, byte_limit: int, model: str, credential: str, tool_schema: dict | None):
        self.timeout = timeout
        self.byte_limit = byte_limit
        self.model = model
        self.credential = credential
        self.tool_schema = tool_schema
        self.bytes = 0
        self.tasks = set()
        self.writers = set()
        self.connections = 0
        self.directory = tempfile.TemporaryDirectory(prefix="ahs-codex-egress-")
        self.path = Path(self.directory.name) / "egress.sock"
        self.server = None
        self.closed = False

    async def start(self):
        self.server = await asyncio.start_unix_server(self.handle, path=str(self.path), limit=_MAX_HEADER)
        os.chmod(self.path, 0o600)
        return self.path

    def consume(self, count):
        self.bytes += count
        if self.bytes > self.byte_limit:
            raise ValueError("egress_limit_exceeded")

    def validate_request(self, request, body):
        lines = request.decode("ascii").split("\r\n")
        headers = dict(line.split(": ", 1) for line in lines[1:] if line)
        if headers.get("authorization") != f"Bearer {self.credential}":
            raise ValueError("egress_denied")
        value = parse_json(body)
        if (not isinstance(value, dict) or set(value) - _FIELDS or value.get("model") != self.model
                or value.get("stream") is not True or value.get("store") is not False
                or value.get("service_tier") not in {None, "auto"}):
            raise ValueError("egress_denied")
        tools = value.get("tools", [])
        if not isinstance(tools, list) or len(tools) != (1 if self.tool_schema is not None else 0):
            raise ValueError("egress_denied")
        for tool in tools:
            if (not isinstance(tool, dict) or tool.get("type") != "function"
                    or tool.get("name") != "sandbox_exec" or tool.get("parameters") != self.tool_schema
                    or set(tool) - {"type", "name", "description", "parameters", "strict"}):
                raise ValueError("egress_denied")
        if value.get("tool_choice", "auto") not in {"auto", "none"}:
            raise ValueError("egress_denied")
        validate_input(value.get("input", []), self.tool_schema is not None)
        metadata = value.pop("client_metadata", None)
        if metadata is not None and (not isinstance(metadata, dict) or len(metadata) > 32
                or any(not isinstance(key, str) or not isinstance(item, str)
                       or len(key) > 128 or len(item) > 16384 for key, item in metadata.items())):
            raise ValueError("egress_denied")
        # metadata の routing hints/credit hints は固定 endpoint へ転送しない。
        return json.dumps(value, separators=(",", ":"), allow_nan=False).encode()

    async def handle(self, reader, writer):
        task = asyncio.current_task()
        self.tasks.add(task)
        self.writers.add(writer)
        self.connections += 1
        upstream = None
        try:
            if self.closed or self.connections > 32 or len(self.tasks) > 4:
                raise ValueError("egress_denied")
            async with asyncio.timeout(self.timeout):
                raw = await reader.readuntil(b"\r\n\r\n")
                request, length = parse_request(raw)
                self.consume(len(raw) + length)
                body = await reader.readexactly(length)
                body = self.validate_request(request, body)
                request = b"\r\n".join(b"content-length: " + str(len(body)).encode()
                    if line.startswith(b"content-length:") else line for line in request.split(b"\r\n"))
                remote, upstream = await connect_endpoint()
                self.writers.add(upstream)
                upstream.write(request + body)
                await upstream.drain()
                while chunk := await remote.read(16384):
                    self.consume(len(chunk))
                    writer.write(chunk)
                    await writer.drain()
        except Exception:
            # 例外、headers、TLS 本文、credential はログに残さない。
            with contextlib.suppress(Exception):
                writer.write(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                await writer.drain()
        finally:
            for item in (writer, upstream):
                if item is not None:
                    item.close()
                    with contextlib.suppress(Exception, asyncio.CancelledError):
                        await item.wait_closed()
                    self.writers.discard(item)
            self.tasks.discard(task)

    async def close(self, grace):
        self.closed = True
        if self.server is not None:
            self.server.close()
            await self.server.wait_closed()
        for writer in tuple(self.writers):
            writer.close()
        for task in tuple(self.tasks):
            task.cancel()
        pending = set()
        if self.tasks:
            _, pending = await asyncio.wait(tuple(self.tasks), timeout=max(.1, grace))
        if not pending:
            self.directory.cleanup()
        return "unconfirmed" if pending else "confirmed"
