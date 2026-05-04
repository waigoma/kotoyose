"""harness.claude_session_store テーブル DDL と PostgresSessionStore のテスト。

実 Postgres conformance は dev 環境で別途実行する想定:

    import asyncpg
    from claude_agent_sdk.testing import run_session_store_conformance
    from harness.session_store import PostgresSessionStore
    pool = await asyncpg.create_pool("postgresql://...")
    store = PostgresSessionStore(pool=pool)
    await store.create_schema()
    await run_session_store_conformance(lambda: store)
"""

from unittest.mock import AsyncMock, MagicMock, patch

import pytest

from harness import db


@pytest.fixture(autouse=True)
def reset_db_pool():
    """各テスト後に db._pool をリセットしてテスト間の状態漏洩を防ぐ。"""
    yield
    db._pool = None


@pytest.mark.asyncio
async def test_init_db_creates_claude_session_store_table():
    """init_db() の execute で claude_session_store テーブル作成 SQL が含まれる。"""
    fake_conn = AsyncMock()
    fake_pool = MagicMock()
    fake_pool.acquire.return_value.__aenter__ = AsyncMock(return_value=fake_conn)
    fake_pool.acquire.return_value.__aexit__ = AsyncMock(return_value=False)

    with (
        patch("harness.db.DATABASE_URL", "postgresql://fake/url"),
        patch("harness.db.asyncpg.create_pool", new=AsyncMock(return_value=fake_pool)),
    ):
        await db.init_db()

    sql_executed = " ".join(call.args[0] for call in fake_conn.execute.await_args_list)
    # 列・キーワードの存在確認
    assert "harness.claude_session_store" in sql_executed
    assert "project_key" in sql_executed
    assert "session_id" in sql_executed
    assert "subpath" in sql_executed
    assert "entry" in sql_executed
    assert "mtime" in sql_executed
    assert "JSONB" in sql_executed.upper()
    assert "BIGSERIAL" in sql_executed.upper()

    # 構造の不変条件 (空白を正規化してから比較し DDL 体裁の些細な変更には頑健にする)
    normalized = " ".join(sql_executed.split())
    assert "PRIMARY KEY (project_key, session_id, subpath, seq)" in normalized
    assert "subpath TEXT NOT NULL DEFAULT ''" in normalized
    assert "claude_session_store_list_idx" in normalized
    assert "WHERE subpath = ''" in normalized
