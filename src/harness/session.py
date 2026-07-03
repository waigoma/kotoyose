"""
セッション管理モジュール。

会話キーに対応する Claude クライアントをインメモリ辞書で管理し、
Postgres にも session_id を永続化する。

v3 改修 (session_store 統合):
  get_or_resume_client — v1/v2 統合エントリ: DB lookup → SDK resume= 注入
  replay_messages 削除 — SDK の session_store が履歴を復元するため不要
  stream_claude        — ストリーミング用の非同期ジェネレータ
"""

import asyncio
import dataclasses
import functools
import time

from claude_agent_sdk import (
    AssistantMessage,
    ClaudeSDKClient,
    TextBlock,
)

from .config import build_options, get_config
from .db import lookup_runtime_session, lookup_session, upsert_session
from .logging_setup import log
from .runtime.antigravity import AntigravityRuntimeSession, build_antigravity_session
from .runtime.base import RuntimeResult
from .runtime.claude import ClaudeRuntimeSession
from .runtime.codex import CodexRuntimeSession, build_codex_session
from .runtime.cursor import CursorRuntimeSession, build_cursor_session
from .runtime.gemini import GeminiRuntimeSession, build_gemini_session

# { 会話キー: 接続済みの RuntimeSession }
sessions: dict[str, object] = {}

# { 会話キー: 最終使用の Unix タイムスタンプ }
session_last_used: dict[str, float] = {}


class SDKConnectionError(Exception):
    """Claude SDK の接続失敗を示す例外。503 を返すために使用する。"""


# ── 共通ヘルパー ───────────────────────────────────────────────────

def _touch(key: str) -> None:
    """session_last_used を現在時刻で更新する。"""
    session_last_used[key] = time.time()


# ── TTL 管理 ───────────────────────────────────────────────────────

async def evict_expired_sessions(ttl_seconds: int) -> None:
    """
    TTL を超えたセッションを切断してメモリから削除する。
    app.py の TTL バックグラウンドタスクから定期的に呼ばれる。
    """
    now = time.time()
    expired = [
        key for key, last in session_last_used.items()
        if now - last > ttl_seconds
    ]
    for key in expired:
        client = sessions.pop(key, None)
        session_last_used.pop(key, None)
        if client:
            try:
                await client.disconnect()
            except Exception as e:
                log.warning(
                    "session.ttl.disconnect.failed",
                    conversation_key=key,
                    error=str(e),
                )
        log.info("session.expired", conversation_key=key)


# ── 統合エントリ (v1 ヘッダパス / v2 ハッシュパス共通) ────────────


async def get_or_resume_client(
    lookup_key: str | None,
    model: str,
    cwd_override: str | None = None,
) -> tuple[ClaudeSDKClient, bool]:
    """会話キーに対応する runtime session を返す。

    v1 ヘッダパス (X-Conversation-Key 由来の固定キー) と
    v2 ハッシュパス (messages[:-1] のハッシュ) の両方の入口がこの関数を使う。
    呼び出し側は lookup_key の導出方法だけ責務を持つ。

    Args:
        lookup_key: セッション検索キー。None の場合は v2 ハッシュパスの初回リクエスト。
        model: preset キー。build_options に転送する。
        cwd_override: request body の cwd フィールド。クライアント生成時のみ適用される。
            インメモリキャッシュヒット時は無視される (TaskHub の conversation key は
            run 単位で一意 = "taskhub:task:<id>:run:<id>" なので問題ない)。

    Returns:
        (client, was_resumed):
            was_resumed=True なら DB に既存 runtime session id があり provider の
            resume 相当へ渡された (= chat.py の session_event="resumed")。
            False なら新規セッション (= "created" or "first")。

    フロー:
        1. インメモリキャッシュにあり、provider が一致すればそれを返す (高速パス,
           was_resumed=False)
        2. キャッシュはあるが provider が異なる場合 (preset 切替で同じ会話キーに
           別 provider が飛んできたケース) は、旧セッションを disconnect した上で
           sessions / session_last_used から破棄し、「キャッシュなし」として
           以下の新規生成/resume パスへ合流させる (誤って旧 provider のセッションを
           返す・リークさせるのを防ぐため)
        3. なければ DB を照会して claude_session_id があれば SDK の resume= に渡す
        4. SDK は session_store (Postgres) から履歴を load し、最新発言だけを Claude へ
        5. それもなければ新規セッションを作成

    なお、build_options() で session_store が ClaudeAgentOptions に注入されるため、
    過去の replay_messages による N 倍 Claude API 呼び出しは不要になっている。
    """
    preset = get_config().preset_for(model)
    provider = preset.provider

    if lookup_key and lookup_key in sessions:
        cached = sessions[lookup_key]
        cached_provider = getattr(cached, "provider", "claude")
        if cached_provider != provider:
            log.warning(
                "session.cache_provider_mismatch",
                conversation_key=lookup_key,
                cached_provider=cached_provider,
                requested_provider=provider,
            )
            # 旧 provider のセッションをそのまま上書き/返却すると接続リークや
            # 誤セッション返却につながるため、後始末してから「キャッシュなし」
            # として通常の新規生成/resume パスへ合流させる。
            disconnect = getattr(cached, "disconnect", None)
            if disconnect is not None:
                try:
                    await disconnect()
                except Exception as e:
                    log.warning(
                        "session.mismatch.disconnect.failed",
                        conversation_key=lookup_key,
                        cached_provider=cached_provider,
                        error=str(e),
                    )
            sessions.pop(lookup_key, None)
            session_last_used.pop(lookup_key, None)
        else:
            _touch(lookup_key)
            log.info("session.cache_hit", conversation_key=lookup_key, provider=provider)
            return cached, False

    if provider == "codex":
        existing_session_id: str | None = None
        if lookup_key:
            existing_session_id = await lookup_runtime_session(lookup_key, provider="codex")
        client = build_codex_session(preset, cwd_override, existing_session_id)
        if lookup_key:
            sessions[lookup_key] = client
            _touch(lookup_key)
        log.info(
            "session.codex.created",
            conversation_key=lookup_key or "first",
            resumed=bool(existing_session_id),
        )
        return client, bool(existing_session_id)

    if provider == "cursor":
        existing_session_id = None
        if lookup_key:
            existing_session_id = await lookup_runtime_session(lookup_key, provider="cursor")
        client = build_cursor_session(preset, cwd_override, existing_session_id)
        if lookup_key:
            sessions[lookup_key] = client
            _touch(lookup_key)
        log.info(
            "session.cursor.created",
            conversation_key=lookup_key or "first",
            resumed=bool(existing_session_id),
        )
        return client, bool(existing_session_id)

    if provider == "gemini":
        existing_session_id = None
        if lookup_key:
            existing_session_id = await lookup_runtime_session(lookup_key, provider="gemini")
        client = build_gemini_session(preset, cwd_override, existing_session_id)
        if lookup_key:
            sessions[lookup_key] = client
            _touch(lookup_key)
        log.info(
            "session.gemini.created",
            conversation_key=lookup_key or "first",
            resumed=bool(existing_session_id),
        )
        return client, bool(existing_session_id)

    if provider == "antigravity":
        existing_session_id = None
        if lookup_key:
            existing_session_id = await lookup_runtime_session(lookup_key, provider="antigravity")
        client = build_antigravity_session(preset, cwd_override, existing_session_id)
        if lookup_key:
            sessions[lookup_key] = client
            _touch(lookup_key)
        log.info(
            "session.antigravity.created",
            conversation_key=lookup_key or "first",
            resumed=bool(existing_session_id),
        )
        return client, bool(existing_session_id)

    if provider != "claude":
        raise SDKConnectionError(f"provider '{provider}' はまだ実装されていません")

    existing_session_id: str | None = None
    if lookup_key:
        existing_session_id = await lookup_session(lookup_key)

    # build_options は _build_auth_env 経由で urllib による OAuth refresh を呼ぶため、
    # run_in_executor で worker thread に退避してイベントループのブロックを避ける。
    # 同期 urlopen (timeout=10) がメインスレッドを塞ぐのを防ぐ目的。
    loop = asyncio.get_running_loop()
    options = await loop.run_in_executor(
        None,
        functools.partial(build_options, model, cwd_override=cwd_override),
    )
    if existing_session_id:
        options = dataclasses.replace(options, resume=existing_session_id)
        log.info(
            "session.resumed",
            conversation_key=lookup_key,
            claude_session_id=existing_session_id,
        )
    else:
        log.info("session.created", conversation_key=lookup_key or "first")

    client = ClaudeSDKClient(options=options)
    try:
        await client.connect()
    except Exception as e:
        raise SDKConnectionError(str(e)) from e
    runtime_client = ClaudeRuntimeSession(client=client)

    if lookup_key:
        sessions[lookup_key] = runtime_client
        _touch(lookup_key)
    # DB upsert は chat.py のレスポンス取得後に行う (本物の AssistantMessage.session_id を使うため)。
    # bool() を使うことで空文字列 ("") も False になり、if existing_session_id: 分岐と整合する。
    return runtime_client, bool(existing_session_id)


# ── Claude 呼び出し ────────────────────────────────────────────────


async def ask_claude(client, prompt: str) -> tuple[str, dict | None, str | None]:
    """runtime に質問して (応答テキスト, usage_dict_or_None, session_id) を返す。"""
    if isinstance(client, (AntigravityRuntimeSession, CodexRuntimeSession, CursorRuntimeSession, GeminiRuntimeSession)):
        result = await client.ask(prompt)
        return result.text, result.usage, result.runtime_session_id

    log.debug("sdk.query.start", prompt_length=len(prompt))
    await client.query(prompt)

    parts: list[str] = []
    usage: dict | None = None
    claude_session_id: str | None = None
    async for message in client.receive_response():
        if isinstance(message, AssistantMessage):
            if claude_session_id is None:
                claude_session_id = getattr(message, "session_id", None)
            for block in message.content:
                if isinstance(block, TextBlock):
                    parts.append(block.text)
        elif _is_result_message(message):
            usage = _extract_usage(message)
    return "".join(parts), usage, claude_session_id


async def stream_claude(client, prompt: str):
    """
    runtime の応答をテキストチャンクとして逐次 yield する非同期ジェネレータ。
    最後に (None, usage_dict_or_None, session_id) のタプルを 1 回だけ yield する。
    """
    if isinstance(client, (AntigravityRuntimeSession, CodexRuntimeSession, CursorRuntimeSession, GeminiRuntimeSession)):
        log.debug("runtime.query.start", provider=client.provider, prompt_length=len(prompt))
        async for item in client.stream(prompt):
            if isinstance(item, RuntimeResult):
                yield (None, item.usage, item.runtime_session_id)
            else:
                yield item
        return

    log.debug("sdk.query.start", prompt_length=len(prompt))
    await client.query(prompt)
    usage: dict | None = None
    claude_session_id: str | None = None
    async for message in client.receive_response():
        if isinstance(message, AssistantMessage):
            if claude_session_id is None:
                claude_session_id = getattr(message, "session_id", None)
            for block in message.content:
                if isinstance(block, TextBlock):
                    yield block.text
        elif _is_result_message(message):
            usage = _extract_usage(message)
    yield (None, usage, claude_session_id)


def _is_result_message(message) -> bool:
    """ResultMessage 判定 (SDK バージョンに依存しすぎないよう duck typing)。"""
    return hasattr(message, "usage") and not isinstance(message, AssistantMessage)


def _extract_usage(message) -> dict | None:
    """ResultMessage.usage を dict 化する (None / dict / オブジェクトに対応)。"""
    u = getattr(message, "usage", None)
    if u is None:
        return None
    if isinstance(u, dict):
        return u
    if hasattr(u, "model_dump"):
        return u.model_dump()
    if hasattr(u, "__dict__"):
        return dict(u.__dict__)
    return None
