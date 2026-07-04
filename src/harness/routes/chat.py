"""
/v1/chat/completions ルート。

ヘッダあり (n8n/Discord): X-Conversation-Key 固定キーでセッション取得
ヘッダなし (Open WebUI):  messages ハッシュ由来の lookup_key でセッション取得 (ターンごとキー回転)

どちらのパスも get_or_resume_client(lookup_key, model) に統合されている。
"""

import os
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
from ..interactions import backfill_conversation_key, record_completed, record_failed, record_received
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
    provider = preset.provider

    # ── per-request cwd バリデーション ───────────────────────────────
    # preset が allow_cwd_override=False の場合、cwd を含むリクエストを 400 で即時拒否する。
    # silent ignore は禁止 (belt-and-suspenders: 呼び出し元の設定ミスを loud に検知する)。
    if req.cwd is not None and not preset.allow_cwd_override:
        return JSONResponse(
            status_code=400,
            content=ErrorResponse(
                error=ErrorDetail(
                    message=(
                        f"preset '{req.model}' は allow_cwd_override=False のため"
                        " cwd の上書きを許可していません"
                    ),
                    type="invalid_request_error",
                    request_id=request_id,
                )
            ).model_dump(),
        )
    # cwd が指定されている場合は展開後に存在確認する (worktree 未作成の検知)。
    if req.cwd is not None:
        from pathlib import Path
        expanded_cwd = os.path.expanduser(req.cwd)
        if not os.path.isdir(expanded_cwd):
            return JSONResponse(
                status_code=400,
                content=ErrorResponse(
                    error=ErrorDetail(
                        message=f"cwd does not exist or is not a directory: {expanded_cwd}",
                        type="invalid_request_error",
                        request_id=request_id,
                    )
                ).model_dump(),
            )

        # cwd_allowed_roots による許可ルート検証 (fail-closed)。
        # allow_cwd_override=True の場合は、必ず cwd_allowed_roots で検証する。
        # None や [] は is_allowed=False になり拒否される (fail-closed 設計)。
        # resolve() でシンボリックリンクと .. による迂回を潰す (実パスへ正規化)。
        if preset.allow_cwd_override:
            resolved_cwd = Path(expanded_cwd).resolve()
            # cwd_allowed_roots が None の場合は [] として扱う (必ず拒否される)
            allowed_roots = [
                Path(os.path.expanduser(root)).resolve()
                for root in (preset.cwd_allowed_roots or [])
            ]
            # resolved_cwd がいずれかの allowed root の配下にあるか確認
            is_allowed = any(
                resolved_cwd.is_relative_to(root) for root in allowed_roots
            )
            if not is_allowed:
                return JSONResponse(
                    status_code=400,
                    content=ErrorResponse(
                        error=ErrorDetail(
                            message=(
                                f"cwd {resolved_cwd} は許可ルート外です。"
                                f" 許可ルート: {', '.join(str(r) for r in allowed_roots)}"
                            ),
                            type="invalid_request_error",
                            request_id=request_id,
                        )
                    ).model_dump(),
                )

    # fixed_conversation_key: ヘッダ未指定時のみ preset 由来の固定キーを採用し、
    # v1 ヘッダパスに合流させる (airi など X-Conversation-Key を送れないクライアント用)
    if not x_conversation_key and preset.fixed_conversation_key:
        x_conversation_key = preset.fixed_conversation_key

    if preset.memory_enabled:
        if memory_ctx is None and preset.memory_force:
            memory_ctx = synthesize_fallback_ctx(
                req.model,
                request,
                memory_source=preset.memory_source,
                memory_channel=preset.memory_channel,
                memory_sender=preset.memory_sender,
            )
        memory_active = memory_ctx is not None
    else:
        memory_active = False

    log.info(
        "request.received",
        model=req.model,
        provider=provider,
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

    # lookup_key は record_received より前に計算する。
    # OW (x_conversation_key=None) でも 2 ターン目以降は hash key が record_received に渡る。
    # cache_hit 判定はセッション取得 *前* に行う必要がある
    # (get_or_resume_client が常に sessions に追加するため)
    if x_conversation_key:
        lookup_key: str | None = x_conversation_key
    else:
        lookup_key = derive_lookup_key(req.messages)

    effective_conv_key = x_conversation_key or lookup_key  # OW 1 ターン目のみ None

    log.debug(
        "session.lookup",
        lookup_key=lookup_key,
        source="header" if x_conversation_key else "hash",
        history_count=len(req.messages) - 1 if len(req.messages) > 1 else 0,
        first_msg_preview=req.messages[0].content[:80] if req.messages else "",
    )
    cache_hit = bool(lookup_key) and lookup_key in sessions

    # interactions 記録: 受付時 INSERT
    interaction_id = await record_received(
        request_id=request_id,
        conversation_key=effective_conv_key,
        provider=provider,
        model=req.model,
        source=memory_ctx.source if memory_ctx else None,
        prompt=latest_prompt,
        streamed=req.stream,
    )

    # ── セッション取得 ──────────────────────────────────────────
    try:
        client, was_resumed = await get_or_resume_client(lookup_key, req.model, cwd_override=req.cwd)
    except SDKConnectionError as e:
        log.error("sdk.connection_error", error=str(e))
        await record_failed(interaction_id, str(e))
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

    # session_event の 4 値: cache_hit / resumed / created / first
    # session_store 導入で "replayed" は廃止 (replay_messages を削除したため)
    if cache_hit:
        session_event = "cache_hit"
    elif lookup_key is None:
        session_event = "first"
    else:
        # was_resumed は get_or_resume_client が DB から claude_session_id を
        # 引けたかを示す。lookup_session を 2 度呼ぶ TOCTOU を避けるため、
        # 戻り値の bool を信用する。
        session_event = "resumed" if was_resumed else "created"

    # ── ストリーミング ───────────────────────────────────────────
    if req.stream:
        chunk_id = f"chatcmpl-{uuid.uuid4().hex[:12]}"
        created = int(time.time())

        async def _sse():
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
            usage: dict | None = None
            runtime_session_id: str | None = None
            try:
                async for item in stream_claude(client, latest_prompt):
                    if isinstance(item, tuple):
                        _, usage, runtime_session_id = item
                        continue
                    text = item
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
                await record_failed(interaction_id, str(e))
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

            answer = "".join(full)
            tokens_in, tokens_out, tokens_source = _extract_tokens(usage, latest_prompt, answer)
            claude_session_id = runtime_session_id if provider == "claude" else None
            await record_completed(
                interaction_id=interaction_id,
                response=answer,
                tokens_in=tokens_in,
                tokens_out=tokens_out,
                tokens_source=tokens_source,
                session_event=session_event,
                claude_session_id=claude_session_id,
                provider=provider,
                runtime_session_id=runtime_session_id,
            )
            if memory_active:
                post_log_fire_and_forget(memory_ctx, "assistant", answer, req.model)
            if x_conversation_key and runtime_session_id:
                await _safe_upsert_session(
                    x_conversation_key,
                    runtime_session_id,
                    req.model,
                    provider=provider,
                    runtime_session_id=runtime_session_id,
                )
            if not x_conversation_key:
                storage_key = await _rotate_hash_key(
                    lookup_key,
                    req.messages,
                    answer,
                    req.model,
                    runtime_session_id,
                    client,
                    provider=provider,
                )
                if lookup_key is None:
                    await backfill_conversation_key(interaction_id, storage_key)

            log.info("response.completed", answer_length=len(answer), streamed=True)

        return StreamingResponse(_sse(), media_type="text/event-stream")

    # ── 同期レスポンス ──────────────────────────────────────────
    runtime_session_id: str | None = None
    try:
        answer, usage, runtime_session_id = await ask_claude(client, latest_prompt)
    except Exception as e:
        log.error("sdk.error", error=str(e))
        await record_failed(interaction_id, str(e))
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

    tokens_in, tokens_out, tokens_source = _extract_tokens(usage, latest_prompt, answer)
    claude_session_id = runtime_session_id if provider == "claude" else None
    await record_completed(
        interaction_id=interaction_id,
        response=answer,
        tokens_in=tokens_in,
        tokens_out=tokens_out,
        tokens_source=tokens_source,
        session_event=session_event,
        claude_session_id=claude_session_id,
        provider=provider,
        runtime_session_id=runtime_session_id,
    )

    # v1: セッション DB を provider 固有 session id で更新
    if x_conversation_key and runtime_session_id:
        await _safe_upsert_session(
            x_conversation_key,
            runtime_session_id,
            req.model,
            provider=provider,
            runtime_session_id=runtime_session_id,
        )

    # v2 ハッシュパス: キー回転
    if not x_conversation_key:
        storage_key = await _rotate_hash_key(
            lookup_key,
            req.messages,
            answer,
            req.model,
            runtime_session_id,
            client,
            provider=provider,
        )
        if lookup_key is None:
            await backfill_conversation_key(interaction_id, storage_key)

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
    runtime_session_id: str | None,
    client=None,
    provider: str = "claude",
) -> str:
    """
    v2 ハッシュパスのキー回転処理。

    今ターンの応答を含む storage_key を計算し、
    sessions / session_last_used / DB を更新する。
    古い lookup_key エントリはメモリから削除する。
    storage_key を返す (1 ターン目の backfill に使用)。
    """
    storage_key = derive_storage_key(messages, answer)
    log.debug(
        "v2.rotate",
        lookup_key=lookup_key,
        storage_key=storage_key,
        answer_length=len(answer),
    )
    if client is None and lookup_key:
        client = sessions.get(lookup_key)
    if client:
        sessions[storage_key] = client
    session_last_used[storage_key] = time.time()

    if lookup_key and lookup_key != storage_key and lookup_key in sessions:
        sessions.pop(lookup_key)
        session_last_used.pop(lookup_key, None)

    session_id = runtime_session_id or storage_key
    await _safe_upsert_session(
        storage_key,
        session_id,
        model,
        provider=provider,
        runtime_session_id=session_id,
    )
    return storage_key


async def _safe_upsert_session(
    conversation_key: str,
    claude_session_id: str,
    model: str,
    provider: str = "claude",
    runtime_session_id: str | None = None,
) -> None:
    """session 永続化の失敗を response 成否から切り離す。"""
    try:
        await upsert_session(
            conversation_key,
            claude_session_id,
            model,
            provider=provider,
            runtime_session_id=runtime_session_id,
        )
    except Exception as e:
        log.warning(
            "session.upsert.failed",
            conversation_key=conversation_key,
            provider=provider,
            model=model,
            error=str(e),
        )


def _extract_tokens(
    usage: dict | None,
    prompt: str,
    response: str,
) -> tuple[int, int, str]:
    """SDK usage があればそこから、なければ文字数 ÷ 4 で近似する。"""
    if usage and ("input_tokens" in usage or "output_tokens" in usage):
        return (
            int(usage.get("input_tokens", 0) or 0),
            int(usage.get("output_tokens", 0) or 0),
            "sdk",
        )
    return (
        max(1, len(prompt) // 4),
        max(1, len(response) // 4),
        "estimated",
    )
