"""
Postgres セッション永続化モジュール。

harness.sessions テーブルへの CRUD を担当する。
DATABASE_URL が未設定の場合は全操作が no-op になり、
インメモリセッションのみで動作する。

テーブル定義 (初回起動時に自動作成):
    CREATE SCHEMA IF NOT EXISTS harness;
    CREATE TABLE IF NOT EXISTS harness.sessions (
        conversation_key  TEXT PRIMARY KEY,
        claude_session_id TEXT NOT NULL,
        model             TEXT NOT NULL,
        created_at        TIMESTAMPTZ DEFAULT NOW(),
        last_used_at      TIMESTAMPTZ DEFAULT NOW(),
        metadata          JSONB DEFAULT '{}'::jsonb
    );
"""

from __future__ import annotations

import asyncpg

from .config import DATABASE_URL
from .logging_setup import log

_pool: asyncpg.Pool | None = None


async def init_db() -> None:
    """接続プールを作成してテーブルを初期化する。起動時に1回呼ぶ。"""
    global _pool
    if DATABASE_URL is None:
        log.warning("db.skipped", reason="DATABASE_URL not set — in-memory only")
        return

    _pool = await asyncpg.create_pool(DATABASE_URL, min_size=1, max_size=5)
    async with _pool.acquire() as conn:
        await conn.execute("""
            CREATE SCHEMA IF NOT EXISTS harness;
            CREATE TABLE IF NOT EXISTS harness.sessions (
                conversation_key  TEXT PRIMARY KEY,
                claude_session_id TEXT NOT NULL,
                model             TEXT NOT NULL,
                created_at        TIMESTAMPTZ DEFAULT NOW(),
                last_used_at      TIMESTAMPTZ DEFAULT NOW(),
                metadata          JSONB DEFAULT '{}'::jsonb
            );
            CREATE INDEX IF NOT EXISTS sessions_last_used
                ON harness.sessions (last_used_at DESC);

            CREATE TABLE IF NOT EXISTS harness.interactions (
                id                BIGSERIAL PRIMARY KEY,
                request_id        TEXT NOT NULL UNIQUE,
                conversation_key  TEXT,
                claude_session_id TEXT,
                model             TEXT NOT NULL,
                source            TEXT,
                received_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                completed_at      TIMESTAMPTZ,
                duration_ms       INTEGER,
                prompt            TEXT NOT NULL,
                response          TEXT,
                prompt_chars      INTEGER NOT NULL,
                response_chars    INTEGER,
                tokens_in         INTEGER,
                tokens_out        INTEGER,
                tokens_source     TEXT,
                streamed          BOOLEAN NOT NULL DEFAULT FALSE,
                session_event     TEXT,
                status            TEXT NOT NULL CHECK (status IN ('completed', 'failed', 'in_progress')),
                error_message     TEXT,
                metadata          JSONB NOT NULL DEFAULT '{}'::jsonb
            );
            CREATE INDEX IF NOT EXISTS idx_interactions_received_at
                ON harness.interactions (received_at DESC);
            CREATE INDEX IF NOT EXISTS idx_interactions_conv_key
                ON harness.interactions (conversation_key, received_at DESC);
            CREATE INDEX IF NOT EXISTS idx_interactions_model
                ON harness.interactions (model, received_at DESC);
            CREATE INDEX IF NOT EXISTS idx_interactions_source
                ON harness.interactions (source, received_at DESC);

            -- NOTE: must stay in sync with src/harness/session_store.py PostgresSessionStore.create_schema
            CREATE TABLE IF NOT EXISTS harness.claude_session_store (
                project_key  TEXT NOT NULL,
                session_id   TEXT NOT NULL,
                subpath      TEXT NOT NULL DEFAULT '',
                seq          BIGSERIAL,
                entry        JSONB NOT NULL,
                mtime        BIGINT NOT NULL,
                PRIMARY KEY (project_key, session_id, subpath, seq)
            );
            CREATE INDEX IF NOT EXISTS claude_session_store_list_idx
                ON harness.claude_session_store (project_key, session_id)
                WHERE subpath = '';
        """)
        # 既存 DB への migration: claude_session_id が無い場合に追加
        await conn.execute("""
            ALTER TABLE harness.interactions
            ADD COLUMN IF NOT EXISTS claude_session_id TEXT
        """)
        # soft-delete 用 deleted_at + 部分インデックス
        await conn.execute("""
            ALTER TABLE harness.interactions
            ADD COLUMN IF NOT EXISTS deleted_at TIMESTAMPTZ
        """)
        await conn.execute("""
            CREATE INDEX IF NOT EXISTS idx_interactions_visible_session
                ON harness.interactions (conversation_key, claude_session_id, received_at DESC)
                WHERE deleted_at IS NULL
        """)
    log.info("db.ready")


async def close_db() -> None:
    """接続プールを閉じる。シャットダウン時に呼ぶ。"""
    global _pool
    if _pool is not None:
        await _pool.close()
        _pool = None


async def upsert_session(
    conversation_key: str,
    claude_session_id: str,
    model: str,
) -> None:
    """セッション情報を upsert する。DB 未設定時は no-op。"""
    if _pool is None:
        return
    await _pool.execute(
        """
        INSERT INTO harness.sessions
            (conversation_key, claude_session_id, model, last_used_at)
        VALUES ($1, $2, $3, NOW())
        ON CONFLICT (conversation_key)
        DO UPDATE SET
            claude_session_id = EXCLUDED.claude_session_id,
            model             = EXCLUDED.model,
            last_used_at      = NOW()
        """,
        conversation_key,
        claude_session_id,
        model,
    )


async def delete_session(conversation_key: str) -> bool:
    """harness.sessions の 1 行を削除する。

    削除に成功したら True、対象行が存在しなければ False を返す。
    DB 未設定時は no-op で False。
    """
    if _pool is None:
        return False
    result = await _pool.execute(
        "DELETE FROM harness.sessions WHERE conversation_key = $1",
        conversation_key,
    )
    return result.endswith(" 1")  # asyncpg は "DELETE 1" / "DELETE 0" を返す


async def lookup_session(conversation_key: str) -> str | None:
    """conversation_key から claude_session_id を引く。無ければ None。

    UPDATE ... RETURNING で lookup と last_used_at 更新を1クエリに統合し、
    TOCTOU (time-of-check/time-of-use) の競合を回避する。
    """
    if _pool is None:
        return None
    row = await _pool.fetchrow(
        """
        UPDATE harness.sessions
        SET last_used_at = NOW()
        WHERE conversation_key = $1
        RETURNING claude_session_id
        """,
        conversation_key,
    )
    return row["claude_session_id"] if row else None
