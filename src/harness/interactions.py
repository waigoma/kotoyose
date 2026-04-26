"""
harness.interactions テーブルへの record / 集計操作。

1 リクエスト = 1 行で chat.py から以下を呼ぶ:
- record_received: 受付時 INSERT (status='in_progress')
- record_completed: 完了時 UPDATE (status='completed')
- record_failed: 失敗時 UPDATE (status='failed')

DATABASE_URL 未設定の環境では全関数が no-op 相当 (record_received は None を返す)。
"""

from __future__ import annotations

from typing import Any

import structlog

from . import db

log = structlog.get_logger()


def _get_pool():
    """db._pool を取得 (テストでパッチしやすくするための間接化)。"""
    return db._pool


async def record_received(
    request_id: str,
    conversation_key: str | None,
    model: str,
    source: str | None,
    prompt: str,
    streamed: bool,
) -> int | None:
    """
    リクエスト受付時に INSERT する。返り値は新規行の id (no-op 時は None)。
    """
    pool = _get_pool()
    if pool is None:
        return None
    try:
        row = await pool.fetchrow(
            """
            INSERT INTO harness.interactions
                (request_id, conversation_key, model, source,
                 prompt, prompt_chars, streamed, status)
            VALUES ($1, $2, $3, $4, $5, $6, $7, 'in_progress')
            RETURNING id
            """,
            request_id,
            conversation_key,
            model,
            source,
            prompt,
            len(prompt),
            streamed,
        )
        return row["id"] if row else None
    except Exception as e:
        log.warning("interactions.record_received.failed", error=str(e))
        return None


async def record_completed(
    interaction_id: int,
    response: str,
    tokens_in: int | None,
    tokens_out: int | None,
    tokens_source: str,
    session_event: str | None,
) -> None:
    """完了時の UPDATE。duration は received_at との差で自動計算。"""
    pool = _get_pool()
    if pool is None or interaction_id is None:
        return
    try:
        await pool.execute(
            """
            UPDATE harness.interactions
            SET status = 'completed',
                response = $2,
                response_chars = $3,
                tokens_in = $4,
                tokens_out = $5,
                tokens_source = $6,
                session_event = $7,
                completed_at = NOW(),
                duration_ms = EXTRACT(EPOCH FROM (NOW() - received_at)) * 1000
            WHERE id = $1
            """,
            interaction_id,
            response,
            len(response),
            tokens_in,
            tokens_out,
            tokens_source,
            session_event,
        )
    except Exception as e:
        log.warning("interactions.record_completed.failed", error=str(e))


async def record_failed(interaction_id: int, error_message: str) -> None:
    """失敗時の UPDATE。"""
    pool = _get_pool()
    if pool is None or interaction_id is None:
        return
    try:
        await pool.execute(
            """
            UPDATE harness.interactions
            SET status = 'failed',
                error_message = $2,
                completed_at = NOW(),
                duration_ms = EXTRACT(EPOCH FROM (NOW() - received_at)) * 1000
            WHERE id = $1
            """,
            interaction_id,
            error_message,
        )
    except Exception as e:
        log.warning("interactions.record_failed.failed", error=str(e))
