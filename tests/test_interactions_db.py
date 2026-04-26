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


@pytest.mark.asyncio
async def test_record_received_returns_id_when_pool_available():
    """record_received は INSERT して id を返す。"""
    fake_pool = MagicMock()
    fake_pool.fetchrow = AsyncMock(return_value={"id": 42})

    from harness import interactions

    with patch("harness.interactions._get_pool", return_value=fake_pool):
        new_id = await interactions.record_received(
            request_id="req_abc",
            conversation_key="key:1",
            model="harness-chat",
            source="discord",
            prompt="ごきげんよう",
            streamed=False,
        )
    assert new_id == 42
    assert fake_pool.fetchrow.await_count == 1
    sql, *args = fake_pool.fetchrow.await_args.args
    assert "INSERT INTO harness.interactions" in sql
    assert "RETURNING id" in sql
    assert "req_abc" in args
    assert "harness-chat" in args


@pytest.mark.asyncio
async def test_record_received_returns_none_when_pool_missing():
    """DB プール無し (DATABASE_URL 未設定) なら None を返す (no-op)。"""
    from harness import interactions

    with patch("harness.interactions._get_pool", return_value=None):
        new_id = await interactions.record_received(
            request_id="req_abc",
            conversation_key=None,
            model="x",
            source=None,
            prompt="hi",
            streamed=False,
        )
    assert new_id is None


@pytest.mark.asyncio
async def test_record_completed_updates_row():
    """record_completed は UPDATE を発行する。"""
    fake_pool = MagicMock()
    fake_pool.execute = AsyncMock(return_value="UPDATE 1")

    from harness import interactions

    with patch("harness.interactions._get_pool", return_value=fake_pool):
        await interactions.record_completed(
            interaction_id=42,
            response="お答え",
            tokens_in=10,
            tokens_out=5,
            tokens_source="sdk",
            session_event="cache_hit",
        )
    sql, *args = fake_pool.execute.await_args.args
    assert "UPDATE harness.interactions" in sql
    assert "status = 'completed'" in sql
    assert 42 in args
    assert "お答え" in args


@pytest.mark.asyncio
async def test_record_failed_updates_row_with_error():
    """record_failed は status='failed' と error_message を埋める。"""
    fake_pool = MagicMock()
    fake_pool.execute = AsyncMock(return_value="UPDATE 1")

    from harness import interactions

    with patch("harness.interactions._get_pool", return_value=fake_pool):
        await interactions.record_failed(
            interaction_id=99,
            error_message="connection refused",
        )
    sql, *args = fake_pool.execute.await_args.args
    assert "UPDATE harness.interactions" in sql
    assert "status = 'failed'" in sql
    assert 99 in args
    assert "connection refused" in args
