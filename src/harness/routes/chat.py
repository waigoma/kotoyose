"""
/v1/chat/completions ルート。

ヘッダあり (n8n/Discord): X-Conversation-Key 固定キーでセッション取得
ヘッダなし (Open WebUI):  messages ハッシュ由来の lookup_key でセッション取得 (ターンごとキー回転)

どちらのパスも get_or_resume_client(lookup_key, model) に統合されている。
"""

import asyncio
import json
import os
import time
import uuid

import structlog
from fastapi import APIRouter, Depends, Header, Request, Response
from fastapi.responses import JSONResponse, StreamingResponse

from ..auth import require_api_key
from ..config import get_config
from ..conversation_key import (
    derive_lookup_key,
    derive_storage_key,
)
from ..db import upsert_session
from ..interactions import (
    backfill_conversation_key,
    get_interaction,
    get_interaction_for_conversation,
    list_interaction_events,
    record_completed,
    record_event,
    record_failed,
    record_received,
)
from ..models import (
    ChatCompletionChoice,
    ChatCompletionChunk,
    ChatCompletionChunkChoice,
    ChatCompletionChunkDelta,
    ChatCompletionRequest,
    ChatCompletionResponse,
    ChatCompletionUsage,
    ChatMessage,
    ErrorDetail,
    ErrorResponse,
)
from ..runtime.base import (
    RuntimeEvent,
    prompt_audit_text,
    prompt_image_urls,
    prompt_text,
)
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

# 中断を呼び出し側へ伝える sentinel。ai-task-hub は「この文言」と
# 「finish_reason='stop'」の組で中断と判ずる (apps/api/src/harness/client.ts)。
# 片方でも変えると検知が黙って効かなくなるため、両経路でこの定数を使う。
STREAM_INTERRUPTED_SENTINEL = "\n[Error: stream interrupted]"

_EVENT_LIMIT = 5000
_event_writer_tasks: set[asyncio.Task] = set()
# 中断経路から帳簿を終端させる task の保持先 (GC で消えないよう参照を残す)。
_terminal_status_tasks: set[asyncio.Task] = set()


def _record_failed_detached(interaction_id: int | None, message: str) -> None:
    """cancel / GeneratorExit の途中でも interaction を failed で終端させる。

    idle timeout は runtime の `asyncio.timeout` による task cancel として届く。
    `CancelledError` と `GeneratorExit` は `BaseException` 由来なので
    `except Exception` を通り抜け、record_failed に到達しないまま応答生成器が
    終わっていた。結果として interaction は in_progress のまま残り続け、
    「動いているのか死んだのか」を帳簿から判別できなくなる。

    `finally` の中で直に await しないのは、cancel 中の await は自身も即座に
    cancel され書き込みが落ちるためである。呼び出し側の cancel から切り離す。
    """
    if interaction_id is None:
        return
    task = asyncio.create_task(record_failed(interaction_id, message))
    _terminal_status_tasks.add(task)

    def _finished(done: asyncio.Task) -> None:
        _terminal_status_tasks.discard(done)
        if not done.cancelled():
            done.exception()

    task.add_done_callback(_finished)


def _interrupted_tail(chunk_id: str, created: int, model: str) -> list[str]:
    """中断を呼び出し側へ伝える終端 chunk と `[DONE]` を組み立てる。

    正常系と同じ形で stream を閉じることが要点である。閉じないと呼び出し側は
    「まだ来るかもしれない」と解して自分の timeout まで待つ。ai-task-hub の
    既定は 50 分であり、AHS の idle timeout (10 分) との差がそのまま空費になる。
    """
    err_chunk = ChatCompletionChunk(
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
    return [f"data: {err_chunk.model_dump_json()}\n\n", "data: [DONE]\n\n"]


_IMAGE_INPUT_PROVIDERS = {"claude", "codex", "cursor"}


def _start_event_writer(interaction_id: int | None):
    """interaction ごとのイベントを seq 順に fire-and-forget で保存する。"""
    queue: asyncio.Queue[RuntimeEvent | None] = asyncio.Queue()

    async def _write() -> None:
        seq = 0
        truncated = False
        while (event := await queue.get()) is not None:
            if seq < _EVENT_LIMIT - 1:
                await record_event(
                    interaction_id,
                    seq,
                    event.kind,
                    event.tool_name,
                    event.summary,
                    event.payload,
                )
                seq += 1
            elif not truncated:
                truncated = True
                await record_event(
                    interaction_id,
                    seq,
                    "error",
                    None,
                    f"activity event limit reached ({_EVENT_LIMIT})",
                    {"limit": _EVENT_LIMIT},
                )
                seq += 1

    task = asyncio.create_task(_write())
    _event_writer_tasks.add(task)
    def _finished(done: asyncio.Task) -> None:
        _event_writer_tasks.discard(done)
        if not done.cancelled():
            done.exception()

    task.add_done_callback(_finished)
    return queue


def _activity_data(row: dict) -> dict:
    """SSE 公開フィールドだけを JSON 化可能な形へ整える。"""
    ts = row.get("ts")
    return {
        "seq": row["seq"],
        "ts": ts.isoformat() if hasattr(ts, "isoformat") else str(ts),
        "kind": row["kind"],
        "tool_name": row.get("tool_name"),
        "summary": row.get("summary"),
    }


async def _activity_stream(interaction_id: int, after_seq: int, *, live: bool = True):
    """蓄積済みイベントを流し、進行中なら完了まで live tail する。"""
    cursor = after_seq
    terminal_empty_polls = 0
    while True:
        rows = await list_interaction_events(interaction_id, after_seq=cursor)
        for row in rows:
            cursor = max(cursor, row["seq"])
            yield "event: activity\ndata: " + json.dumps(
                _activity_data(row), ensure_ascii=False
            ) + "\n\n"
        if not live:
            return
        interaction = await get_interaction(interaction_id)
        if interaction is None or interaction.get("status") != "in_progress":
            terminal_empty_polls = terminal_empty_polls + 1 if not rows else 0
            if terminal_empty_polls >= 2:
                return
        await asyncio.sleep(0.25)


@router.get("/v1/conversations/{conversation_key}/events/stream")
async def stream_conversation_events(conversation_key: str, after_seq: int = -1):
    """進行中、または最新の interaction activity を SSE で返す。"""
    interaction = await get_interaction_for_conversation(conversation_key)
    if interaction is None:
        return StreamingResponse(iter(()), media_type="text/event-stream")
    return StreamingResponse(
        _activity_stream(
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

    # PM MCP token など、preset が宣言した request header は接続を始める前に検証する。
    # 値そのものはログ・DB・レスポンスへ保存せず、MCP の接続設定解決時だけ使用する。
    missing_headers = [
        name for name in preset.required_request_headers if not request.headers.get(name)
    ]
    if missing_headers:
        return JSONResponse(
            status_code=400,
            content=ErrorResponse(
                error=ErrorDetail(
                    message=f"missing required request header(s): {', '.join(missing_headers)}",
                    type="invalid_request_error",
                    request_id=request_id,
                )
            ).model_dump(),
        )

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

    latest_prompt = user_messages[-1].runtime_prompt()
    latest_text = prompt_text(latest_prompt)
    request_image_urls = [
        url
        for message in req.messages
        for url in prompt_image_urls(message.runtime_prompt())
    ]
    if request_image_urls and provider not in _IMAGE_INPUT_PROVIDERS:
        return JSONResponse(
            status_code=400,
            content=ErrorResponse(
                error=ErrorDetail(
                    message=f"provider '{provider}' does not support image input",
                    type="invalid_request_error",
                    request_id=request_id,
                )
            ).model_dump(),
        )
    if provider == "codex" and any(
        not url.startswith("data:") for url in request_image_urls
    ):
        return JSONResponse(
            status_code=400,
            content=ErrorResponse(
                error=ErrorDetail(
                    message="provider 'codex' requires image_url.url to be a base64 data URL",
                    type="invalid_request_error",
                    request_id=request_id,
                )
            ).model_dump(),
        )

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
        chunk_id = f"chatcmpl-{uuid.uuid4().hex[:12]}"
        created = int(time.time())
        event_queue = _start_event_writer(interaction_id)

        async def _sse_body(state: dict):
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
            runtime_error_emitted = False
            try:
                async for item in stream_claude(client, latest_prompt):
                    if isinstance(item, tuple):
                        _, usage, runtime_session_id = item
                        continue
                    if isinstance(item, RuntimeEvent):
                        runtime_error_emitted = runtime_error_emitted or item.kind == "error"
                        event_queue.put_nowait(item)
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
                if not runtime_error_emitted:
                    event_queue.put_nowait(RuntimeEvent(kind="error", summary=str(e)[:500]))
                await record_failed(interaction_id, str(e))
                state["terminal"] = True
                for piece in _interrupted_tail(chunk_id, created, req.model):
                    yield piece
                return
            finally:
                event_queue.put_nowait(None)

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
            if x_conversation_key and runtime_session_id:
                await _safe_upsert_session(
                    x_conversation_key,
                    runtime_session_id,
                    req.model,
                    provider=provider,
                    runtime_session_id=runtime_session_id,
                    session_identity=requested_session_identity[2],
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
                    session_identity=requested_session_identity,
                )
                state["session_registered"] = True
                if lookup_key is None:
                    await backfill_conversation_key(interaction_id, storage_key)

            log.info("response.completed", answer_length=len(answer), streamed=True)
            state["terminal"] = True

        async def _sse():
            """生成器の終わり方に関わらず、interaction を必ず終端させる薄い覆い。

            `_sse_body` の失敗記録は `except Exception` の中にしかない。client 切断や
            runtime の idle timeout は `CancelledError` / `GeneratorExit` として届き、
            それらは `BaseException` 由来なのでその except を通り抜けてしまう。
            結果、帳簿は in_progress のまま残り、SSE の終端 chunk も送られないため
            呼び出し側は自分の timeout まで待たされる。
            """
            state = {
                "terminal": False,
                "session_registered": lookup_key is not None,
            }
            try:
                async for piece in _sse_body(state):
                    yield piece
            except GeneratorExit:
                # client が去った後。async generator は yield を禁じられているし、
                # そもそも合図を送る相手がいない。帳簿の終端は finally が行う。
                raise
            except BaseException:
                # runtime 側の cancel (idle timeout 等)。client はまだ待っているので、
                # 正常系と同じ形で stream を閉じ、「中断された」と判る合図を送る。
                for piece in _interrupted_tail(chunk_id, created, req.model):
                    yield piece
                raise
            finally:
                if not state["terminal"]:
                    _record_failed_detached(
                        interaction_id,
                        "stream ended without a terminal status "
                        "(client disconnect or runtime cancellation)",
                    )
                if not state["session_registered"]:
                    await _safe_disconnect_client(client)

        return StreamingResponse(
            _sse(),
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
