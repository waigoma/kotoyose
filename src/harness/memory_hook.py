"""
memory-service への fire-and-forget 記録 hook (M2.5)。

X-Memory-Source ヘッダが付いたリクエストに限り、
/v1/chat/completions 通過時に user / assistant メッセージを
memory-service (MEMORY_SERVICE_URL) に POST する。

失敗は warning ログのみで本線レスポンスには影響させない。
"""

from __future__ import annotations

import asyncio
from dataclasses import dataclass
from datetime import datetime, timezone, timedelta
from typing import Literal

import httpx
import structlog
from fastapi import Request

from . import config

log = structlog.get_logger()

JST = timezone(timedelta(hours=9))

_background_tasks: set[asyncio.Task] = set()

Role = Literal["user", "assistant"]


@dataclass
class MemoryContext:
    """リクエストから抽出した記録用コンテキスト。"""

    source: str
    channel: str
    sender: str
    conversation_key: str | None


def extract_memory_headers(request: Request) -> MemoryContext | None:
    """
    X-Memory-* ヘッダから記録コンテキストを取り出す。

    X-Memory-Source が欠けていれば None を返す (hook 自体を起動しない)。
    Channel / Sender が欠けていれば 'unknown' で補完 (記録は試みる)。
    """
    source = request.headers.get("x-memory-source")
    if not source:
        return None
    return MemoryContext(
        source=source,
        channel=request.headers.get("x-memory-channel", "unknown"),
        sender=request.headers.get("x-memory-sender", "unknown"),
        conversation_key=request.headers.get("x-conversation-key"),
    )


def synthesize_fallback_ctx(
    model: str,
    request: Request,
    memory_source: str | None = None,
    memory_channel: str | None = None,
    memory_sender: str | None = None,
) -> MemoryContext:
    """
    memory_force=True かつ X-Memory-Source ヘッダなしの時に使う fallback context。

    優先順位: ヘッダ → preset 設定 → ハードコード fallback。

    - source: preset.memory_source → "manual"
    - channel: preset.memory_channel → f"preset:{model}"
    - sender: preset.memory_sender → "default"

    X-Conversation-Key はあれば取り込む (memory ヘッダとは独立に送られることが多い)。
    """
    return MemoryContext(
        source=memory_source or "manual",
        channel=memory_channel or f"preset:{model}",
        sender=memory_sender or "default",
        conversation_key=request.headers.get("x-conversation-key"),
    )


async def _post_log(
    ctx: MemoryContext,
    role: Role,
    content: str,
    model: str,
) -> None:
    """memory-service へ 1 件 POST する内部実装。例外は warn ログに変換。"""
    if not config.MEMORY_SERVICE_URL:
        return
    if not content:
        return

    payload = {
        "source": ctx.source,
        "channel": ctx.channel,
        "sender": ctx.sender,
        "role": role,
        "content": content,
        "datetime": datetime.now(JST).isoformat(),
        "conversation_key": ctx.conversation_key,
        "metadata": {"model_used": model},
    }
    headers = {}
    if config.MEMORY_SERVICE_TOKEN:
        headers["Authorization"] = f"Bearer {config.MEMORY_SERVICE_TOKEN}"

    try:
        async with httpx.AsyncClient(timeout=5.0) as client:
            resp = await client.post(
                f"{config.MEMORY_SERVICE_URL}/memory/log",
                json=payload,
                headers=headers,
            )
            if resp.status_code >= 400:
                log.warning(
                    "memory.hook.post_failed",
                    status=resp.status_code,
                    role=role,
                    source=ctx.source,
                    body_preview=resp.text[:200],
                )
            else:
                log.info(
                    "memory.hook.posted",
                    role=role,
                    source=ctx.source,
                    channel=ctx.channel,
                    bytes=len(content),
                )
    except Exception as e:
        log.warning(
            "memory.hook.post_failed",
            role=role,
            source=ctx.source,
            error=str(e),
        )


def post_log_fire_and_forget(
    ctx: MemoryContext | None,
    role: Role,
    content: str,
    model: str,
) -> None:
    """
    記録を fire-and-forget で起動する。

    ctx が None (ヘッダ未指定) または MEMORY_SERVICE_URL 未設定なら no-op。
    """
    if ctx is None:
        return
    if not config.MEMORY_SERVICE_URL:
        return
    if not content:
        return
    task = asyncio.create_task(_post_log(ctx, role, content, model))
    _background_tasks.add(task)
    task.add_done_callback(_background_tasks.discard)
