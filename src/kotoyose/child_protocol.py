"""child と host が共有するフレーム、登録コード、拒否理由。

stream 0 は制御です。turn はそのほかの stream を使います。data stream は上限付きの
queue に置き、満杯の frame は捨てます。制御フレームの取り出しは待ちません。
"""

from __future__ import annotations

import asyncio
import base64
import json
from dataclasses import dataclass
from importlib.metadata import PackageNotFoundError, version

PROTOCOL_VERSION = 1
CONTROL_STREAM = 0
# data stream の frame の上限。溢れたら黙って捨てず、その stream を失敗にする (本文が欠けるため)。
STREAM_QUEUE_LIMIT = 4096


class ChildRejected(Exception):
    """host が child の要求を拒んだ。retryable でなければ run は終了する。"""

    def __init__(self, reason: str, *, retryable: bool = False):
        super().__init__(reason)
        self.reason = reason
        self.retryable = retryable


class HostFingerprintMismatch(ChildRejected):
    """TLS の相手が、登録コードに書いた host fingerprint ではない。"""

    def __init__(self, reason: str = "host certificate fingerprint mismatch"):
        super().__init__(reason, retryable=False)


def rejection(reason: str) -> ChildRejected:
    """版の不一致と revoke は繋ぎ直しても同じなので、run を止める。"""
    permanent = (
        "revoked" in reason
        or "version mismatch" in reason
        or "protocol mismatch" in reason
        or "unknown child" in reason
        or "not enrolled" in reason
        or "certificate required" in reason
    )
    return ChildRejected(reason, retryable=not permanent)


def current_package_version() -> str:
    """インストールされている kotoyose の版。hello はこれの完全一致を求める。"""
    try:
        return version("kotoyose")
    except PackageNotFoundError:
        return "0"


@dataclass(frozen=True, slots=True)
class Frame:
    stream: int
    kind: str
    payload: dict


def encode_frame(stream: int, kind: str, payload: dict | None = None) -> str:
    body = {"stream": stream, "kind": kind, "payload": {} if payload is None else payload}
    return json.dumps(body, separators=(",", ":"), sort_keys=True)


def decode_frame(raw: str | bytes) -> Frame:
    if isinstance(raw, bytes):
        raw = raw.decode("utf-8")
    try:
        body = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise ValueError("frame is not json") from exc
    if not isinstance(body, dict):
        raise ValueError("frame is not an object")
    stream = body.get("stream")
    kind = body.get("kind")
    payload = body.get("payload", {})
    if isinstance(stream, bool) or not isinstance(stream, int) or stream < 0:
        raise ValueError("frame stream is invalid")
    if not isinstance(kind, str) or not kind:
        raise ValueError("frame kind is invalid")
    if not isinstance(payload, dict):
        raise ValueError("frame payload is invalid")
    return Frame(stream=stream, kind=kind, payload=payload)


class StreamMux:
    """stream ごとの queue。制御 stream は上限を持たず、データ stream が塞いでも進む。"""

    def __init__(self, max_queue: int = STREAM_QUEUE_LIMIT):
        self.max_queue = max_queue
        self.control: asyncio.Queue[Frame | None] = asyncio.Queue()
        self._streams: dict[int, asyncio.Queue[Frame]] = {}
        self._overflowed: set[int] = set()

    def queue(self, stream: int) -> asyncio.Queue[Frame]:
        existing = self._streams.get(stream)
        if existing is None:
            existing = asyncio.Queue(maxsize=self.max_queue)
            self._streams[stream] = existing
        return existing

    def dispatch(self, frame: Frame) -> None:
        if frame.stream == CONTROL_STREAM:
            self.control.put_nowait(frame)
            return
        if frame.stream in self._overflowed:
            return
        queue = self.queue(frame.stream)
        if queue.qsize() >= self.max_queue - 1:
            # 最後の 1 枠に失敗の frame を入れ、以後のこの stream の frame は捨てる。読む側は error として終わる。
            self._overflowed.add(frame.stream)
            queue.put_nowait(Frame(stream=frame.stream, kind="error", payload={
                "message": "child stream overflowed", "diagnostics": {"terminal_reason": "stream_overflow"},
                "retryable": False,
            }))
            return
        queue.put_nowait(frame)

    def close(self) -> None:
        self.control.put_nowait(None)
        # 待っている turn を、制御 stream を塞がずに起こす。
        for queue in self._streams.values():
            if queue.full():
                try:
                    queue.get_nowait()
                except asyncio.QueueEmpty:
                    pass
            try:
                queue.put_nowait(Frame(stream=0, kind="closed", payload={}))
            except asyncio.QueueFull:
                pass


def _b64encode(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).decode("ascii").rstrip("=")


def _b64decode(text: str) -> bytes:
    pad = "=" * (-len(text) % 4)
    return base64.urlsafe_b64decode(text + pad)


def enrollment_parts(code: str) -> tuple[dict, bytes, bytes]:
    """登録コードの claims と、署名の対象バイトと署名。署名の正しさは見ない。"""
    pieces = code.split(".")
    if len(pieces) != 3 or pieces[0] != "kyc1" or not pieces[1] or not pieces[2]:
        raise ChildRejected("enrollment code rejected")
    try:
        body = _b64decode(pieces[1])
        signature = _b64decode(pieces[2])
        payload = json.loads(body)
    except (ValueError, json.JSONDecodeError):
        raise ChildRejected("enrollment code rejected") from None
    if not isinstance(payload, dict):
        raise ChildRejected("enrollment code rejected")
    fingerprint = payload.get("fp")
    host = payload.get("host")
    if (
        not isinstance(fingerprint, str)
        or len(fingerprint) != 64
        or any(char not in "0123456789abcdef" for char in fingerprint)
    ):
        raise ChildRejected("enrollment code rejected")
    if not isinstance(host, str) or ":" not in host:
        raise ChildRejected("enrollment code rejected")
    return payload, body, signature


def pack_enrollment_code(body: bytes, signature: bytes) -> str:
    return "kyc1." + _b64encode(body) + "." + _b64encode(signature)
