"""
セッション管理モジュール。

会話キーに対応する Claude クライアントをインメモリ辞書で管理し、
Postgres にも session_id を永続化する。

v2 追加:
  session_last_used     — TTL 管理用の最終使用タイムスタンプ
  evict_expired_sessions — TTL 超過セッションを切断して削除
  replay_messages        — 履歴を SDK に再送して文脈を復旧する
  get_or_resume_client   — v2 ハッシュパス用: 検索→replay→新規作成
  stream_claude          — ストリーミング用の非同期ジェネレータ
"""

import dataclasses
import time

from claude_agent_sdk import (
    AssistantMessage,
    ClaudeSDKClient,
    TextBlock,
)

from .config import build_options
from .db import lookup_session, upsert_session
from .logging_setup import log
from .models import ChatMessage

# { 会話キー: 接続済みの ClaudeSDKClient }
sessions: dict[str, ClaudeSDKClient] = {}

# { 会話キー: 最終使用の Unix タイムスタンプ }
session_last_used: dict[str, float] = {}


class SDKConnectionError(Exception):
    """Claude SDK の接続失敗を示す例外。503 を返すために使用する。"""


# ── 共通ヘルパー ───────────────────────────────────────────────────

async def _connect_new_client(model: str = "harness-chat") -> ClaudeSDKClient:
    """新規 ClaudeSDKClient を作成して接続する。失敗時は SDKConnectionError。"""
    client = ClaudeSDKClient(options=build_options(model))
    try:
        await client.connect()
    except Exception as e:
        raise SDKConnectionError(str(e)) from e
    return client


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


# ── v1 ヘッダパス ──────────────────────────────────────────────────

async def get_or_create_client(conversation_key: str, model: str) -> ClaudeSDKClient:
    """
    会話キーに対応する Claude クライアントを返す (v1 ヘッダパス)。

    1. インメモリキャッシュにあればそれを返す (高速パス)
    2. なければ DB を照会して session_id があれば resume を試みる
    3. それもなければ新規セッションを作成
    """
    if conversation_key in sessions:
        _touch(conversation_key)
        log.info("session.cache_hit", conversation_key=conversation_key)
        return sessions[conversation_key]

    existing_session_id = await lookup_session(conversation_key)
    options = build_options(model)

    if existing_session_id:
        # ClaudeAgentOptions は dataclass のため dataclasses.replace を使う
        # (model_copy は Pydantic 専用で dataclass にはない)
        resume_options = dataclasses.replace(options, resume=existing_session_id)
        client = ClaudeSDKClient(options=resume_options)
        log.info(
            "session.resumed",
            conversation_key=conversation_key,
            claude_session_id=existing_session_id,
        )
    else:
        client = ClaudeSDKClient(options=options)
        log.info("session.created", conversation_key=conversation_key)

    try:
        await client.connect()
    except Exception as e:
        raise SDKConnectionError(str(e)) from e

    sessions[conversation_key] = client
    _touch(conversation_key)
    # DB upsert は chat.py のレスポンス取得後に行う (本物の AssistantMessage.session_id を使うため)。
    # ここでは ClaudeSDKClient.session_id 属性が存在しないため、conversation_key を session_id として
    # 書き込むと resume が壊れる (参照: 2026-05-04 のバグ調査)。
    return client


# ── v2 ハッシュパス ────────────────────────────────────────────────

async def replay_messages(client: ClaudeSDKClient, history: list[ChatMessage]) -> None:
    """
    会話履歴の user メッセージを SDK に順番に送り、文脈を再構築する。
    assistant メッセージはスキップ (SDK が新たに生成するため)。
    応答は破棄する (文脈復旧が目的のため)。
    """
    for msg in history:
        if msg.role != "user":
            continue
        await client.query(msg.content)
        async for _ in client.receive_response():
            pass  # discard


async def get_or_resume_client(
    lookup_key: str | None,
    model: str,
    history: list[ChatMessage],
) -> tuple[ClaudeSDKClient, bool]:
    """
    Open WebUI ハッシュパス用セッション取得。(client, was_replayed) を返す。

    lookup_key=None は初回メッセージ → 常に新規セッション。
    lookup_key が DB にあるがメモリにない → replay で文脈復旧。
    """
    # 1. インメモリ高速パス
    if lookup_key and lookup_key in sessions:
        _touch(lookup_key)
        log.info("session.cache_hit", conversation_key=lookup_key)
        return sessions[lookup_key], False

    # 2. DB 照会: 再起動後の復旧判定
    needs_replay = False
    if lookup_key:
        existing = await lookup_session(lookup_key)
        if existing:
            needs_replay = True

    # 3. 新規 SDK セッション作成
    client = await _connect_new_client(model)

    # 4. 必要なら履歴を replay
    if needs_replay and history:
        await replay_messages(client, history)
        log.info(
            "session.replayed",
            conversation_key=lookup_key,
            history_length=len(history),
        )
    elif needs_replay:
        # DB に session_id はあるが history が空 → replay 不可、新規扱い
        log.info("session.resumed_no_history", conversation_key=lookup_key)
    else:
        log.info("session.created", conversation_key=lookup_key or "first")

    # 5. lookup_key が確定している場合のみメモリに登録
    # DB upsert は chat.py のレスポンス取得後に行う (本物の AssistantMessage.session_id を使うため)。
    if lookup_key:
        sessions[lookup_key] = client
        _touch(lookup_key)

    return client, needs_replay


# ── Claude 呼び出し ────────────────────────────────────────────────


async def ask_claude(client: ClaudeSDKClient, prompt: str) -> tuple[str, dict | None, str | None]:
    """Claude に質問して (応答テキスト, usage_dict_or_None, claude_session_id) を返す。"""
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


async def stream_claude(client: ClaudeSDKClient, prompt: str):
    """
    Claude の応答をテキストチャンクとして逐次 yield する非同期ジェネレータ。
    最後に (None, usage_dict_or_None, claude_session_id) のタプルを 1 回だけ yield する。
    """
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
