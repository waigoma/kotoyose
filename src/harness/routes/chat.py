"""
/v1/chat/completions ルート。

ヘッダあり (n8n/Discord): X-Conversation-Key 固定キーでセッション取得
ヘッダなし (Open WebUI):  messages ハッシュ由来の lookup_key でセッション取得 (ターンごとキー回転)

どちらのパスも get_or_resume_client(lookup_key, model) に統合されている。
"""

import time
import uuid

import structlog
from fastapi import APIRouter, Depends, Header, Request, Response
from fastapi.responses import JSONResponse, StreamingResponse

from ..activity import start_event_writer, stream_activity
from ..auth import require_api_key
from ..chat_policy import (
    ChatPolicyViolation,
    validate_cwd,
    validate_image_input,
    validate_required_headers,
)
from ..chat_streaming import StreamContext, StreamingPorts, stream_chat_response
from ..config import get_config
from ..conversation_key import (
    derive_lookup_key,
    derive_storage_key,
)
from ..db import upsert_session
from ..interactions import (
    backfill_conversation_key,
    get_interaction_for_conversation,
    record_completed,
    record_failed,
    record_received,
)
from ..models import (
    ChatCompletionChoice,
    ChatCompletionRequest,
    ChatCompletionResponse,
    ChatCompletionUsage,
    ChatMessage,
    ErrorDetail,
    ErrorResponse,
)
from ..runtime.base import prompt_audit_text, prompt_image_urls, prompt_text
from ..session import (
    SDKConnectionError,
    ask_claude,
    get_or_resume_client,
    _cache_identity,
    session_last_used,
    session_cache_identities,
    sessions,
    stream_claude,
)

router = APIRouter(dependencies=[Depends(require_api_key)])
log = structlog.get_logger()

# session_event (cache_hit / resumed / created / first) を応答へ公開する header。
# 既存の鍵を送ったのに created が返ったことを、呼び出し側が「harness 側の文脈が
# 失われた」と判ずるための唯一の signal である。生の was_resumed は正常な
# インメモリ cache hit でも False になるため、この 4 値だけが使える。
SESSION_EVENT_HEADER = "X-Session-Event"

def _invalid_request_error(message: str, request_id: str) -> JSONResponse:
    """Policy 違反を OpenAI 互換の 400 response へ変換する。"""
    return JSONResponse(
        status_code=400,
        content=ErrorResponse(
            error=ErrorDetail(
                message=message,
                type="invalid_request_error",
                request_id=request_id,
            )
        ).model_dump(),
    )
@router.get("/v1/conversations/{conversation_key}/events/stream")
async def stream_conversation_events(conversation_key: str, after_seq: int = -1):
    """進行中、または最新の interaction activity を SSE で返す。"""
    interaction = await get_interaction_for_conversation(conversation_key)
    if interaction is None:
        return StreamingResponse(iter(()), media_type="text/event-stream")
    return StreamingResponse(
        stream_activity(
            interaction["id"],
            after_seq,
            live=interaction.get("status") == "in_progress",
        ),
        media_type="text/event-stream",
        headers={"Cache-Control": "no-cache", "X-Accel-Buffering": "no"},
    )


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
        '`"stream": true` で SSE レスポンスを返します。\n\n'
        "**画像入力:**\n"
        "OpenAI 互換の `content` parts (`text` / `image_url`) を受理します。"
        "Claude / Codex / Cursor provider で利用でき、Codex は base64 data URL "
        "のみ対応します。runtime へ送るのは最新の user message です。\n\n"
        "**応答ヘッダ:**\n"
        "`X-Session-Event` にセッションの解決結果 "
        "(`cache_hit` / `resumed` / `created` / `first`) を返します。"
        "既存の `X-Conversation-Key` を送ったのに `created` が返った場合、"
        "harness 側の会話履歴が失われています。"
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
    response: Response,
    x_conversation_key: str | None = Header(default=None),
):
    request_id = getattr(request.state, "request_id", "unknown")

    preset = get_config().preset_for(req.model)
    provider = preset.provider

    # Provider 接続前に受付 policy を適用し、設定ミスを silent ignore しない。
    try:
        validate_required_headers(preset, request.headers)
        validate_cwd(preset, req.model, req.cwd)
    except ChatPolicyViolation as exc:
        return _invalid_request_error(str(exc), request_id)

    # fixed_conversation_key: ヘッダ未指定時のみ preset 由来の固定キーを採用し、
    # v1 ヘッダパスに合流させる (airi など X-Conversation-Key を送れないクライアント用)
    if not x_conversation_key and preset.fixed_conversation_key:
        x_conversation_key = preset.fixed_conversation_key

    log.info(
        "request.received",
        model=req.model,
        provider=provider,
        conversation_key_source="header" if x_conversation_key else "hash",
        msg_length=sum(len(m.text_content()) for m in req.messages),
    )
    log.debug(
        "request.detail",
        msg_count=len(req.messages),
        msg_roles=[m.role for m in req.messages],
        msg_lengths=[len(m.text_content()) for m in req.messages],
        stream=req.stream,
    )

    user_messages = [m for m in req.messages if m.role == "user"]
    if not user_messages:
        return _invalid_request_error("no user message found in messages[]", request_id)

    latest_prompt = user_messages[-1].runtime_prompt()
    latest_text = prompt_text(latest_prompt)
    request_image_urls = [
        url
        for message in req.messages
        for url in prompt_image_urls(message.runtime_prompt())
    ]
    try:
        validate_image_input(provider, request_image_urls)
    except ChatPolicyViolation as exc:
        return _invalid_request_error(str(exc), request_id)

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
        first_msg_preview=req.messages[0].text_content()[:80] if req.messages else "",
    )
    requested_session_identity = _cache_identity(
        provider,
        req.model,
        preset.model,
        preset.required_request_headers,
        dict(request.headers),
    )
    cached_client = sessions.get(lookup_key) if lookup_key else None
    cache_hit = (
        cached_client is not None
        and session_cache_identities.get(lookup_key) == requested_session_identity
        and getattr(cached_client, "invalidated", False) is not True
    )

    # interactions 記録: 受付時 INSERT
    interaction_id = await record_received(
        request_id=request_id,
        conversation_key=effective_conv_key,
        provider=provider,
        model=req.model,
        source=request.headers.get("x-memory-source"),
        prompt=prompt_audit_text(latest_prompt),
        streamed=req.stream,
    )

    # ── セッション取得 ──────────────────────────────────────────
    try:
        client_kwargs: dict[str, object] = {"cwd_override": req.cwd}
        # 既存 preset の session 生成 API は変えず、MCP request header を宣言した
        # preset だけに接続設定の解決値を渡す。
        if preset.required_request_headers:
            client_kwargs["request_headers"] = dict(request.headers)
        client, was_resumed = await get_or_resume_client(lookup_key, req.model, **client_kwargs)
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

    # 注入された response の header が効くのは pydantic を返す同期成功パスだけ。
    # Response を直接返す streaming / エラーパスには個別に headers= を渡す。
    response.headers[SESSION_EVENT_HEADER] = session_event

    # ── ストリーミング ───────────────────────────────────────────
    if req.stream:
        return StreamingResponse(
            stream_chat_response(
                StreamContext(
                    client=client,
                    prompt=latest_prompt,
                    latest_text=latest_text,
                    messages=req.messages,
                    model=req.model,
                    provider=provider,
                    interaction_id=interaction_id,
                    session_event=session_event,
                    conversation_key=x_conversation_key,
                    lookup_key=lookup_key,
                    session_identity=requested_session_identity,
                ),
                StreamingPorts(
                    stream_runtime=stream_claude,
                    start_event_writer=start_event_writer,
                    record_completed=record_completed,
                    record_failed=record_failed,
                    backfill_conversation_key=backfill_conversation_key,
                    rotate_hash_key=_rotate_hash_key,
                    upsert_session=_safe_upsert_session,
                    disconnect_client=_safe_disconnect_client,
                    extract_tokens=_extract_tokens,
                ),
            ),
            media_type="text/event-stream",
            headers={SESSION_EVENT_HEADER: session_event},
        )

    # ── 同期レスポンス ──────────────────────────────────────────
    runtime_session_id: str | None = None
    try:
        answer, usage, runtime_session_id = await ask_claude(client, latest_prompt)
    except Exception as e:
        log.error("sdk.error", error=str(e))
        await record_failed(interaction_id, str(e))
        if lookup_key is None:
            await _safe_disconnect_client(client)
        return JSONResponse(
            status_code=500,
            content=ErrorResponse(
                error=ErrorDetail(
                    message=f"Claude SDK error: {e}",
                    type="internal_error",
                    request_id=request_id,
                )
            ).model_dump(),
            headers={SESSION_EVENT_HEADER: session_event},
        )

    tokens_in, tokens_out, tokens_source = _extract_tokens(usage, latest_text, answer)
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
            session_identity=requested_session_identity[2],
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
            session_identity=requested_session_identity,
        )
        if lookup_key is None:
            await backfill_conversation_key(interaction_id, storage_key)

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
        usage=_build_response_usage(usage, tokens_in, tokens_out),
    )


async def _rotate_hash_key(
    lookup_key: str | None,
    messages: list[ChatMessage],
    answer: str,
    model: str,
    runtime_session_id: str | None,
    client=None,
    provider: str = "claude",
    session_identity: tuple[str, str, str] | None = None,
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
        if session_identity is not None:
            session_cache_identities[storage_key] = session_identity
        elif lookup_key and lookup_key in session_cache_identities:
            session_cache_identities[storage_key] = session_cache_identities[lookup_key]
    session_last_used[storage_key] = time.time()

    if lookup_key and lookup_key != storage_key and lookup_key in sessions:
        sessions.pop(lookup_key)
        session_last_used.pop(lookup_key, None)
        session_cache_identities.pop(lookup_key, None)

    session_id = runtime_session_id or storage_key
    await _safe_upsert_session(
        storage_key,
        session_id,
        model,
        provider=provider,
        runtime_session_id=session_id,
        session_identity=session_identity[2] if session_identity is not None else None,
    )
    return storage_key


async def _safe_upsert_session(
    conversation_key: str,
    claude_session_id: str,
    model: str,
    provider: str = "claude",
    runtime_session_id: str | None = None,
    session_identity: str | None = None,
) -> None:
    """session 永続化の失敗を response 成否から切り離す。"""
    try:
        await upsert_session(
            conversation_key,
            claude_session_id,
            model,
            provider=provider,
            runtime_session_id=runtime_session_id,
            session_identity=session_identity,
        )
    except Exception as e:
        log.warning(
            "session.upsert.failed",
            conversation_key=conversation_key,
            provider=provider,
            model=model,
            error=str(e),
        )


async def _safe_disconnect_client(client) -> None:
    """cache 登録前の client を、元のエラーを隠さずに解放する。"""
    disconnect = getattr(client, "disconnect", None)
    if not callable(disconnect):
        return
    try:
        await disconnect()
    except Exception as exc:
        log.warning("session.uncached_disconnect_failed", error=str(exc))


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


def _build_response_usage(
    usage: dict | None,
    tokens_in: int,
    tokens_out: int,
) -> ChatCompletionUsage:
    """provider ごとの差を OpenAI 互換 usage フィールドへ正規化する。"""
    usage = usage or {}

    def integer(*keys: str) -> int | None:
        for key in keys:
            value = usage.get(key)
            if isinstance(value, (int, float)) and not isinstance(value, bool):
                return max(0, int(value))
        return None

    cost = usage.get("cost_usd")
    cost_usd = float(cost) if isinstance(cost, (int, float)) and not isinstance(cost, bool) else None
    prompt_tokens = integer("prompt_tokens", "input_tokens")
    completion_tokens = integer("completion_tokens", "output_tokens")
    return ChatCompletionUsage(
        prompt_tokens=tokens_in if prompt_tokens is None else prompt_tokens,
        completion_tokens=tokens_out if completion_tokens is None else completion_tokens,
        cache_read_tokens=integer("cache_read_tokens", "cache_read_input_tokens") or 0,
        cache_write_tokens=integer("cache_write_tokens", "cache_creation_input_tokens") or 0,
        cost_usd=cost_usd,
    )
