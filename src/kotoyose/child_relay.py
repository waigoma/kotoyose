"""Host-side streams for child login and quota."""

from __future__ import annotations

import asyncio

from websockets.exceptions import ConnectionClosed

from .child_pinned import PinnedCommandRejected, quota_command
from .child_protocol import encode_frame
from .child_server import active_child_hub


class ChildStreamError(RuntimeError):
    """A child operation ended without its expected response."""


class ChildStream:
    def __init__(self, child: str):
        hub = active_child_hub()
        live = hub.live_for(child) if hub is not None else None
        if live is None:
            raise ChildStreamError(f"child {child} is offline")
        self._live = live
        self._stream = hub.allocate_stream()
        self._queue = live.mux.queue(self._stream)
        self.finished = False

    async def send(self, kind: str, payload: dict) -> None:
        try:
            async with self._live.lock:
                await self._live.ws.send(encode_frame(self._stream, kind, payload))
        except ConnectionClosed as exc:
            raise ChildStreamError("child link closed") from exc

    async def receive(self, *expected: str):
        frame = await self._queue.get()
        if frame.kind in {"login_error", "quota_error"}:
            self.finished = True
            raise ChildStreamError(frame.payload["message"])
        if frame.kind == "closed":
            self.finished = True
            raise ChildStreamError("child link closed")
        if frame.kind not in expected:
            raise ChildStreamError("unexpected child response")
        if frame.kind in {"login_exit", "quota_result"}:
            self.finished = True
        return frame

    async def close(self, cancel_kind: str) -> None:
        self._live.mux.discard(self._stream)
        if not self.finished:
            self.finished = True
            try:
                async with asyncio.timeout(1):
                    await self.send(cancel_kind, {})
            except (ChildStreamError, TimeoutError):
                pass


async def fetch_child_quota(child: str, provider: str, profile: str | None, timeout: float) -> dict:
    try:
        command = quota_command(provider, profile)
    except PinnedCommandRejected as exc:
        raise ChildStreamError("child quota is unavailable for this provider") from exc
    stream = ChildStream(child)
    try:
        async with asyncio.timeout(timeout):
            await stream.send("quota", {"provider": provider, "profile": profile, "command": list(command)})
            return (await stream.receive("quota_result")).payload
    finally:
        await stream.close("quota_cancel")
