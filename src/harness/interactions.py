"""
harness.interactions テーブルへの record / 集計操作。

1 リクエスト = 1 行で chat.py から以下を呼ぶ:
- record_received: 受付時 INSERT (status='in_progress')
- record_completed: 完了時 UPDATE (status='completed')
- record_failed: 失敗時 UPDATE (status='failed')

DATABASE_URL 未設定の環境では全関数が no-op 相当 (record_received は None を返す)。
"""

from __future__ import annotations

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
    interaction_id: int | None,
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


async def record_failed(interaction_id: int | None, error_message: str) -> None:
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


# ── クエリ系 (admin API 用) ─────────────────────────────────────


_LIST_BASE_COLS = """
    id, request_id, conversation_key, model, source,
    received_at, completed_at, duration_ms,
    prompt_chars, response_chars,
    tokens_in, tokens_out, tokens_source,
    streamed, session_event, status, error_message,
    LEFT(prompt, 200) AS prompt_preview,
    LEFT(COALESCE(response, ''), 200) AS response_preview
"""


async def list_interactions(
    *,
    limit: int = 50,
    offset: int = 0,
    model: str | None = None,
    source: str | None = None,
    status: str | None = None,
    conversation_key: str | None = None,
    since: str | None = None,
    until: str | None = None,
) -> dict:
    """フィルタ付き一覧。{items, total, limit, offset}。"""
    pool = _get_pool()
    if pool is None:
        return {"items": [], "total": 0, "limit": limit, "offset": offset}

    where_parts: list[str] = []
    params: list = []
    if model:
        params.append(model); where_parts.append(f"model = ${len(params)}")
    if source:
        params.append(source); where_parts.append(f"source = ${len(params)}")
    if status:
        params.append(status); where_parts.append(f"status = ${len(params)}")
    if conversation_key:
        params.append(conversation_key); where_parts.append(f"conversation_key = ${len(params)}")
    if since:
        params.append(since); where_parts.append(f"received_at >= ${len(params)}::timestamptz")
    if until:
        params.append(until); where_parts.append(f"received_at <= ${len(params)}::timestamptz")

    where_sql = ("WHERE " + " AND ".join(where_parts)) if where_parts else ""

    list_sql = f"""
        SELECT {_LIST_BASE_COLS}
        FROM harness.interactions
        {where_sql}
        ORDER BY received_at DESC
        LIMIT {int(limit)} OFFSET {int(offset)}
    """
    count_sql = f"SELECT COUNT(*) FROM harness.interactions {where_sql}"

    rows = await pool.fetch(list_sql, *params)
    total = await pool.fetchval(count_sql, *params)

    return {
        "items": [dict(r) for r in rows],
        "total": total or 0,
        "limit": limit,
        "offset": offset,
    }


async def get_interaction(interaction_id: int) -> dict | None:
    """1 件詳細。本文を含む全フィールド。"""
    pool = _get_pool()
    if pool is None:
        return None
    row = await pool.fetchrow(
        """
        SELECT *
        FROM harness.interactions
        WHERE id = $1
        """,
        interaction_id,
    )
    return dict(row) if row else None


async def list_sessions(*, limit: int = 50, offset: int = 0) -> dict:
    """conversation_key グルーピングで集計。"""
    pool = _get_pool()
    if pool is None:
        return {"items": [], "total": 0, "limit": limit, "offset": offset}

    rows = await pool.fetch(
        f"""
        SELECT
            conversation_key,
            (ARRAY_AGG(model ORDER BY received_at DESC))[1] AS model,
            MIN(received_at) AS first_seen_at,
            MAX(received_at) AS last_seen_at,
            COUNT(*) AS turn_count,
            COALESCE(SUM(tokens_in), 0) AS total_tokens_in,
            COALESCE(SUM(tokens_out), 0) AS total_tokens_out,
            ARRAY(SELECT DISTINCT source FROM harness.interactions i2
                  WHERE i2.conversation_key = harness.interactions.conversation_key
                    AND i2.source IS NOT NULL) AS sources
        FROM harness.interactions
        WHERE conversation_key IS NOT NULL
        GROUP BY conversation_key
        ORDER BY last_seen_at DESC
        LIMIT {int(limit)} OFFSET {int(offset)}
        """,
    )
    total = await pool.fetchval(
        "SELECT COUNT(DISTINCT conversation_key) FROM harness.interactions WHERE conversation_key IS NOT NULL"
    )
    return {
        "items": [dict(r) for r in rows],
        "total": total or 0,
        "limit": limit,
        "offset": offset,
    }


async def get_session_turns(conversation_key: str) -> list[dict]:
    """1 セッションの全ターンを時系列昇順で。"""
    pool = _get_pool()
    if pool is None:
        return []
    rows = await pool.fetch(
        """
        SELECT *
        FROM harness.interactions
        WHERE conversation_key = $1
        ORDER BY received_at ASC
        """,
        conversation_key,
    )
    return [dict(r) for r in rows]


async def compute_stats() -> dict:
    """past 24h / 7d の集計。"""
    pool = _get_pool()
    if pool is None:
        return {"past_24h": _empty_stats(), "past_7d": _empty_stats()}

    async def _bucket(hours: int) -> dict:
        agg = await pool.fetchrow(
            f"""
            SELECT
                COUNT(*) AS total,
                COUNT(*) FILTER (WHERE status = 'completed') AS completed,
                COUNT(*) FILTER (WHERE status = 'failed') AS failed,
                COALESCE(SUM(tokens_in), 0) AS tokens_in,
                COALESCE(SUM(tokens_out), 0) AS tokens_out,
                AVG(duration_ms) AS avg_duration_ms
            FROM harness.interactions
            WHERE received_at >= NOW() - INTERVAL '{hours} hours'
            """,
        )
        by_model = await pool.fetch(
            f"""
            SELECT model, COUNT(*) AS n FROM harness.interactions
            WHERE received_at >= NOW() - INTERVAL '{hours} hours'
            GROUP BY model
            """
        )
        by_source = await pool.fetch(
            f"""
            SELECT COALESCE(source, '(none)') AS source, COUNT(*) AS n
            FROM harness.interactions
            WHERE received_at >= NOW() - INTERVAL '{hours} hours'
            GROUP BY source
            """
        )
        return {
            "total_requests": agg["total"] or 0,
            "successful": agg["completed"] or 0,
            "failed": agg["failed"] or 0,
            "total_tokens_in": agg["tokens_in"] or 0,
            "total_tokens_out": agg["tokens_out"] or 0,
            "avg_duration_ms": int(agg["avg_duration_ms"] or 0),
            "by_model": {r["model"]: r["n"] for r in by_model},
            "by_source": {r["source"]: r["n"] for r in by_source},
        }

    return {"past_24h": await _bucket(24), "past_7d": await _bucket(168)}


def _empty_stats() -> dict:
    return {
        "total_requests": 0,
        "successful": 0,
        "failed": 0,
        "total_tokens_in": 0,
        "total_tokens_out": 0,
        "avg_duration_ms": 0,
        "by_model": {},
        "by_source": {},
    }
