"""
/v1/chat/completions ルート。

ヘッダあり (n8n/Discord): v1 パス — get_or_create_client (キー固定)
ヘッダなし (Open WebUI):  v2 パス — get_or_resume_client (ターンごとキー回転)
"""

import time
import uuid

import structlog
from fastapi import APIRouter, Depends, Header, Request
from fastapi.responses import JSONResponse, StreamingResponse

from ..auth import require_api_key
from ..config import get_config
from ..conversation_key import (
    derive_lookup_key,
    derive_storage_key,
)
from ..db import upsert_session
from ..memory_hook import (
    extract_memory_headers,
    post_log_fire_and_forget,
    synthesize_fallback_ctx,
)
from ..models import (
    ChatCompletionChoice,
    ChatCompletionChunk,
    ChatCompletionChunkChoice,
    ChatCompletionChunkDelta,
    ChatCompletionRequest,
    ChatCompletionResponse,
    ChatMessage,
    ErrorDetail,
    ErrorResponse,
)
from ..session import (
    SDKConnectionError,
    ask_claude,
    get_or_create_client,
    get_or_resume_client,
    session_last_used,
    sessions,
    stream_claude,
)

router = APIRouter(dependencies=[Depends(require_api_key)])
log = structlog.get_logger()


@router.post(
    "/v1/chat/completions",
    summary="チャット補完",
    description=(
        "OpenAI 互換のチャットエンドポイント。\n\n"
        "**会話キーの指定方法:**\n"
        "- `X-Conversation-Key` ヘッダ: n8n / Discord / curl から明示指定 "
        "(例: `discord:channel:9876`, `cron:morning-briefing:2026-04-10`)\n"
        "- ヘッダなし: messages 履歴のハッシュで自動生成 (Open WebUI 用)\n\n"
        "**ストリーミング:**\n"
        '`"stream": true` で SSE レスポンスを返します。'
    ),
    response_model=ChatCompletionResponse,
    responses={
        400: {"model": ErrorResponse, "description": "リクエスト不正 (messages 空など)"},
        401: {"description": "認証失敗"},
        500: {"model": ErrorResponse, "description": "Claude SDK 内部エラー"},
        503: {"model": ErrorResponse, "description": "Claude SDK 接続失敗"},
    },
)
async def chat_completions(
    req: ChatCompletionRequest,
    request: Request,
    x_conversation_key: str | None = Header(default=None),
):
    request_id = getattr(request.state, "request_id", "unknown")

    # memory-service hook 用コンテキスト抽出。
    # X-Memory-Source 未指定なら memory_ctx=None で完全 skip される。
    memory_ctx = extract_memory_headers(request)

    # preset 単位の memory ゲート + force 分岐
    preset = get_config().preset_for(req.model)
    if preset.memory_enabled:
        if memory_ctx is None and preset.memory_force:
            memory_ctx = synthesize_fallback_ctx(req.model, request)
        memory_active = memory_ctx is not None
    else:
        memory_active = False

    log.info(
        "request.received",
        model=req.model,
        conversation_key_source="header" if x_conversation_key else "hash",
        msg_length=sum(len(m.content) for m in req.messages),
    )
    log.debug(
        "request.detail",
        msg_count=len(req.messages),
        msg_roles=[m.role for m in req.messages],
        msg_lengths=[len(m.content) for m in req.messages],
        stream=req.stream,
    )

    user_messages = [m for m in req.messages if m.role == "user"]
    if not user_messages:
        return JSONResponse(
            status_code=400,
            content=ErrorResponse(
                error=ErrorDetail(
                    message="no user message found in messages[]",
                    type="invalid_request_error",
                    request_id=request_id,
                )
            ).model_dump(),
        )

    latest_prompt = user_messages[-1].content
    # user メッセージを fire-and-forget で記録 (Claude 呼び出し前)
    if memory_active:
        post_log_fire_and_forget(memory_ctx, "user", latest_prompt, req.model)

    # ── セッション取得 ──────────────────────────────────────────
    try:
        if x_conversation_key:
            # v1 ヘッダパス: キー固定
            client = await get_or_create_client(x_conversation_key, req.model)
            lookup_key = x_conversation_key
            was_replayed = False
        else:
            # v2 ハッシュパス: ターンごとにキー回転
            lookup_key = derive_lookup_key(req.messages)
            log.debug(
                "v2.lookup",
                lookup_key=lookup_key,
                history_count=len(req.messages) - 1 if len(req.messages) > 1 else 0,
                first_msg_preview=req.messages[0].content[:80] if req.messages else "",
            )
            client, was_replayed = await get_or_resume_client(
                lookup_key, req.model, req.messages[:-1]
            )
    except SDKConnectionError as e:
        log.error("sdk.connection_error", error=str(e))
        return JSONResponse(
            status_code=503,
            content=ErrorResponse(
                error=ErrorDetail(
                    message=f"Claude SDK connection failed: {e}",
                    type="service_unavailable",
                    request_id=request_id,
                )
            ).model_dump(),
        )

    conversation_key = x_conversation_key or (lookup_key or "first")
    structlog.contextvars.bind_contextvars(conversation_key=conversation_key)

    # ── ストリーミング ───────────────────────────────────────────
    if req.stream:
        chunk_id = f"chatcmpl-{uuid.uuid4().hex[:12]}"
        created = int(time.time())

        async def _sse():
            # 最初のチャンク: role を宣言
            first = ChatCompletionChunk(
                id=chunk_id,
                created=created,
                model=req.model,
                choices=[
                    ChatCompletionChunkChoice(
                        delta=ChatCompletionChunkDelta(role="assistant")
                    )
                ],
            )
            yield f"data: {first.model_dump_json()}\n\n"

            full: list[str] = []
            try:
                async for text in stream_claude(client, latest_prompt):
                    # stream_claude の最終 yield は (None, usage) タプル — スキップ
                    if isinstance(text, tuple):
                        continue
                    full.append(text)
                    chunk = ChatCompletionChunk(
                        id=chunk_id,
                        created=created,
                        model=req.model,
                        choices=[
                            ChatCompletionChunkChoice(
                                delta=ChatCompletionChunkDelta(content=text)
                            )
                        ],
                    )
                    yield f"data: {chunk.model_dump_json()}\n\n"
            except Exception as e:
                log.error("sdk.error", error=str(e))
                err_chunk = ChatCompletionChunk(
                    id=chunk_id,
                    created=created,
                    model=req.model,
                    choices=[
                        ChatCompletionChunkChoice(
                            delta=ChatCompletionChunkDelta(content="\n[Error: stream interrupted]"),
                            finish_reason="stop",
                        )
                    ],
                )
                yield f"data: {err_chunk.model_dump_json()}\n\n"
                yield "data: [DONE]\n\n"
                return

            # 終端チャンク
            final = ChatCompletionChunk(
                id=chunk_id,
                created=created,
                model=req.model,
                choices=[
                    ChatCompletionChunkChoice(
                        delta=ChatCompletionChunkDelta(),
                        finish_reason="stop",
                    )
                ],
            )
            yield f"data: {final.model_dump_json()}\n\n"
            yield "data: [DONE]\n\n"

            # v2 ハッシュパス: ストリーム完了後にキー回転
            answer = "".join(full)
            # assistant メッセージ記録 (ストリーミング完了後)
            if memory_active:
                post_log_fire_and_forget(memory_ctx, "assistant", answer, req.model)
            if not x_conversation_key:
                await _rotate_hash_key(lookup_key, req.messages, answer, req.model, client)

            log.info("response.completed", answer_length=len(answer), streamed=True)

        return StreamingResponse(_sse(), media_type="text/event-stream")

    # ── 同期レスポンス ──────────────────────────────────────────
    try:
        # ask_claude は (text, usage) を返す。usage は B-Task 4 で record_completed に渡す
        answer, _usage = await ask_claude(client, latest_prompt)
    except Exception as e:
        log.error("sdk.error", error=str(e))
        return JSONResponse(
            status_code=500,
            content=ErrorResponse(
                error=ErrorDetail(
                    message=f"Claude SDK error: {e}",
                    type="internal_error",
                    request_id=request_id,
                )
            ).model_dump(),
        )

    # v2 ハッシュパス: キー回転
    if not x_conversation_key:
        await _rotate_hash_key(lookup_key, req.messages, answer, req.model, client)

    # assistant メッセージ記録 (同期パス)
    if memory_active:
        post_log_fire_and_forget(memory_ctx, "assistant", answer, req.model)
    log.info("response.completed", answer_length=len(answer), streamed=False)

    return ChatCompletionResponse(
        id=f"chatcmpl-{uuid.uuid4().hex[:12]}",
        created=int(time.time()),
        model=req.model,
        choices=[
            ChatCompletionChoice(
                message=ChatMessage(role="assistant", content=answer),
            )
        ],
    )


async def _rotate_hash_key(
    lookup_key: str | None,
    messages: list[ChatMessage],
    answer: str,
    model: str,
    client,
) -> None:
    """
    v2 ハッシュパスのキー回転処理。

    今ターンの応答を含む storage_key を計算し、
    sessions / session_last_used / DB を更新する。
    古い lookup_key エントリはメモリから削除する。
    """
    storage_key = derive_storage_key(messages, answer)
    log.debug(
        "v2.rotate",
        lookup_key=lookup_key,
        storage_key=storage_key,
        answer_length=len(answer),
    )
    sessions[storage_key] = client
    session_last_used[storage_key] = time.time()

    if lookup_key and lookup_key in sessions:
        sessions.pop(lookup_key)
        session_last_used.pop(lookup_key, None)

    session_id = getattr(client, "session_id", None) or storage_key
    await upsert_session(storage_key, session_id, model)
