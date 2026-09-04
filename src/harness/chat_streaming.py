"""Chat streaming の wire 出力と完了状態を統括する application service。"""

from __future__ import annotations

import asyncio
import time
import uuid
from collections.abc import AsyncIterator, Awaitable, Callable
from dataclasses import dataclass

import structlog

from .models import (
    ChatCompletionChunk,
    ChatCompletionChunkChoice,
    ChatCompletionChunkDelta,
    ChatMessage,
)
from .runtime.base import RuntimeEvent, RuntimePrompt, RuntimeSession


log = structlog.get_logger()

STREAM_INTERRUPTED_SENTINEL = "\n[Error: stream interrupted]"
_terminal_status_tasks: set[asyncio.Future] = set()

RuntimeStreamItem = str | RuntimeEvent | tuple[None, dict | None, str | None]


@dataclass(frozen=True, slots=True)
class StreamContext:
    """1 回の streaming chat 実行に必要な解決済み context。"""

    client: RuntimeSession
    prompt: RuntimePrompt
    latest_text: str
    messages: list[ChatMessage]
    model: str
    provider: str
    interaction_id: int | None
    session_event: str
    conversation_key: str | None
    lookup_key: str | None
    session_identity: tuple[str, str, str]


@dataclass(frozen=True, slots=True)
class StreamingPorts:
    """Streaming use case が外部状態へアクセスするための port 集合。"""

    stream_runtime: Callable[
        [RuntimeSession, RuntimePrompt], AsyncIterator[RuntimeStreamItem]
    ]
    start_event_writer: Callable[
        [int | None], asyncio.Queue[RuntimeEvent | None]
    ]
    record_completed: Callable[..., Awaitable[object]]
    record_failed: Callable[[int | None, str], Awaitable[object]]
    backfill_conversation_key: Callable[[int | None, str], Awaitable[object]]
    rotate_hash_key: Callable[..., Awaitable[str]]
    upsert_session: Callable[..., Awaitable[object]]
    disconnect_client: Callable[[RuntimeSession], Awaitable[object]]
    extract_tokens: Callable[
        [dict | None, str, str], tuple[int, int, str]
    ]


@dataclass(slots=True)
class _StreamState:
    """Generator 終了時に帳簿と session cleanup の要否を判定する状態。"""

    terminal: bool = False
    session_registered: bool = False


def _interrupted_tail(chunk_id: str, created: int, model: str) -> list[str]:
    """中断 sentinel、stop reason、DONE を含む終端 SSE を返す。"""
    error_chunk = ChatCompletionChunk(
        id=chunk_id,
        created=created,
        model=model,
        choices=[
            ChatCompletionChunkChoice(
                delta=ChatCompletionChunkDelta(content=STREAM_INTERRUPTED_SENTINEL),
                finish_reason="stop",
            )
        ],
    )
    return [f"data: {error_chunk.model_dump_json()}\n\n", "data: [DONE]\n\n"]


def _record_failed_detached(
    ports: StreamingPorts,
    interaction_id: int | None,
    message: str,
) -> None:
    """Caller の cancellation から切り離して interaction を failed にする。"""
    if interaction_id is None:
        return
    task = asyncio.ensure_future(ports.record_failed(interaction_id, message))
    _terminal_status_tasks.add(task)

    def release_task(done: asyncio.Future) -> None:
        _terminal_status_tasks.discard(done)
        if not done.cancelled():
            done.exception()

    task.add_done_callback(release_task)


def stream_chat_response(
    context: StreamContext,
    ports: StreamingPorts,
) -> AsyncIterator[str]:
    """Runtime stream を OpenAI 互換 SSE に変換し、帳簿と session を終端する。

    Args:
        context: Route で解決済みの request / session context。
        ports: Runtime、interaction、session 永続化への port。

    Returns:
        StreamingResponse の body に渡す SSE async iterator。
    """
    chunk_id = f"chatcmpl-{uuid.uuid4().hex[:12]}"
    created = int(time.time())
    event_queue = ports.start_event_writer(context.interaction_id)

    async def body(state: _StreamState) -> AsyncIterator[str]:
        first = ChatCompletionChunk(
            id=chunk_id,
            created=created,
            model=context.model,
            choices=[
                ChatCompletionChunkChoice(
                    delta=ChatCompletionChunkDelta(role="assistant")
                )
            ],
        )
        yield f"data: {first.model_dump_json()}\n\n"

        full: list[str] = []
        usage: dict | None = None
        runtime_session_id: str | None = None
        runtime_error_emitted = False
        try:
            async for item in ports.stream_runtime(context.client, context.prompt):
                if isinstance(item, tuple):
                    _, usage, runtime_session_id = item
                    continue
                if isinstance(item, RuntimeEvent):
                    runtime_error_emitted = (
                        runtime_error_emitted or item.kind == "error"
                    )
                    event_queue.put_nowait(item)
                    continue
                full.append(item)
                chunk = ChatCompletionChunk(
                    id=chunk_id,
                    created=created,
                    model=context.model,
                    choices=[
                        ChatCompletionChunkChoice(
                            delta=ChatCompletionChunkDelta(content=item)
                        )
                    ],
                )
                yield f"data: {chunk.model_dump_json()}\n\n"
        except Exception as exc:
            log.error("sdk.error", error=str(exc))
            if not runtime_error_emitted:
                event_queue.put_nowait(
                    RuntimeEvent(kind="error", summary=str(exc)[:500])
                )
            await ports.record_failed(context.interaction_id, str(exc))
            state.terminal = True
            for piece in _interrupted_tail(chunk_id, created, context.model):
                yield piece
            return
        finally:
            event_queue.put_nowait(None)

        final = ChatCompletionChunk(
            id=chunk_id,
            created=created,
            model=context.model,
            choices=[
                ChatCompletionChunkChoice(
                    delta=ChatCompletionChunkDelta(),
                    finish_reason="stop",
                )
            ],
        )
        yield f"data: {final.model_dump_json()}\n\n"
        yield "data: [DONE]\n\n"

        answer = "".join(full)
        tokens_in, tokens_out, tokens_source = ports.extract_tokens(
            usage,
            context.latest_text,
            answer,
        )
        await ports.record_completed(
            interaction_id=context.interaction_id,
            response=answer,
            tokens_in=tokens_in,
            tokens_out=tokens_out,
            tokens_source=tokens_source,
            session_event=context.session_event,
            claude_session_id=(
                runtime_session_id if context.provider == "claude" else None
            ),
            provider=context.provider,
            runtime_session_id=runtime_session_id,
        )
        if context.conversation_key and runtime_session_id:
            await ports.upsert_session(
                context.conversation_key,
                runtime_session_id,
                context.model,
                provider=context.provider,
                runtime_session_id=runtime_session_id,
                session_identity=context.session_identity[2],
            )
        if not context.conversation_key:
            storage_key = await ports.rotate_hash_key(
                context.lookup_key,
                context.messages,
                answer,
                context.model,
                runtime_session_id,
                context.client,
                provider=context.provider,
                session_identity=context.session_identity,
            )
            state.session_registered = True
            if context.lookup_key is None:
                await ports.backfill_conversation_key(
                    context.interaction_id,
                    storage_key,
                )

        log.info("response.completed", answer_length=len(answer), streamed=True)
        state.terminal = True

    async def guarded_body() -> AsyncIterator[str]:
        state = _StreamState(session_registered=context.lookup_key is not None)
        try:
            async for piece in body(state):
                yield piece
        except GeneratorExit:
            # Client が去った後は wire へ追加 yield できない。
            raise
        except BaseException:
            # Runtime cancellation では caller が待ち続けないよう終端 SSE を試みる。
            for piece in _interrupted_tail(chunk_id, created, context.model):
                yield piece
            raise
        finally:
            if not state.terminal:
                _record_failed_detached(
                    ports,
                    context.interaction_id,
                    "stream ended without a terminal status "
                    "(client disconnect or runtime cancellation)",
                )
            if not state.session_registered:
                await ports.disconnect_client(context.client)

    return guarded_body()
