"""harness.interactions テーブル DDL とテーブル操作のテスト。"""

from unittest.mock import AsyncMock, MagicMock, patch

import pytest

from harness import db


@pytest.fixture(autouse=True)
def reset_db_pool():
    """各テスト後に db._pool をリセットしてテスト間の状態漏洩を防ぐ。"""
    yield
    db._pool = None


@pytest.mark.asyncio
async def test_init_db_creates_interactions_table():
    """init_db() の execute で interactions テーブル作成 SQL が含まれる。"""
    fake_conn = AsyncMock()
    fake_pool = MagicMock()
    fake_pool.acquire.return_value.__aenter__ = AsyncMock(return_value=fake_conn)
    fake_pool.acquire.return_value.__aexit__ = AsyncMock(return_value=False)

    with (
        patch("harness.db.DATABASE_URL", "postgresql://fake/url"),
        patch("harness.db.asyncpg.create_pool", new=AsyncMock(return_value=fake_pool)),
    ):
        await db.init_db()

    assert fake_conn.execute.await_count >= 1
    sql_executed = " ".join(call.args[0] for call in fake_conn.execute.await_args_list)
    assert "harness.interactions" in sql_executed
    assert "request_id" in sql_executed
    assert "prompt" in sql_executed
    assert "response" in sql_executed
    assert "tokens_in" in sql_executed
    assert "status" in sql_executed
    # インデックス DDL も実行されること
    assert "idx_interactions_received_at" in sql_executed
