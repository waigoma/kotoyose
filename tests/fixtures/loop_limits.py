"""隔離 PostgreSQL と実行しない service を観測契約の試験に提供する。"""

from contextlib import asynccontextmanager
from urllib.parse import urlparse
from uuid import uuid4

import asyncpg
from fastapi import FastAPI

from harness.app import execution_exception_handler
from harness.execution_resources import ExecutionError
from harness.execution_service import ExecutionService
from harness.execution_store import ExecutionStore
from harness.routes.executions import router


class FakeConfig:
    def authenticate(self, authorization):
        return authorization.removeprefix('Bearer '), None


@asynccontextmanager
async def isolated_limits(database_url):
    """注入された接続先で自分の DB だけを作成し、終了時に削除する。"""
    if not database_url:
        raise RuntimeError('Isolated test database connection is required')
    admin = await asyncpg.connect(database_url)
    name = 'ahs_execution_test_limits_' + uuid4().hex
    pool = None
    created = False
    try:
        await admin.execute(f'CREATE DATABASE "{name}"')
        created = True
        pool = await asyncpg.create_pool(urlparse(database_url)._replace(path='/' + name).geturl())
        await pool.execute('CREATE SCHEMA harness')
        store = ExecutionStore(pool)
        await store.initialize()
        service = ExecutionService.__new__(ExecutionService)
        service.store = store
        service.config = FakeConfig()
        app = FastAPI()
        app.state.execution_service = service
        app.add_exception_handler(ExecutionError, execution_exception_handler)
        app.include_router(router)
        yield store, service, app
    finally:
        if pool is not None:
            await pool.close()
        if created:
            await admin.execute(f'DROP DATABASE "{name}"')
        await admin.close()
