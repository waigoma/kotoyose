"""TaskHub safe resume adapter と実 HTTP / Postgres を接続する loopback 専用 fixture。"""

import os
import shutil
import tempfile
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Literal
from urllib.parse import unquote, urlparse
from uuid import uuid4

import asyncpg
from fastapi import FastAPI

from harness.app import execution_exception_handler
from harness.execution_resources import ExecutionError, content_digest
from harness.execution_store import ExecutionStore
from harness.runtime.resume import ResumeSupport
from harness.routes.executions import router
from tests.test_execution_agent import _resources, _service_for_admission


os.environ['AHS_AGENT_CALLER_TOKEN'] = 'client-transport-fixture'


class _FixtureResumeAdapter:
    """provider を起動せずに、adapter が申告する再開経路だけを固定する。"""

    def __init__(self, modes: tuple[str, ...]):
        self.modes = modes

    def resume_support(self):
        return ResumeSupport(self.modes, 'provider_session_state_not_retained')

    def resume_session_ref(self, session_id):
        return session_id if 'native' in self.modes else None


@asynccontextmanager
async def lifespan(app):
    """専用 DB と repository 内の一時 workspace だけを初期化する。"""
    database_url = os.environ['HARNESS_SAFE_RESUME_TEST_DATABASE_URL']
    name = unquote(urlparse(database_url).path.lstrip('/'))
    if not name.startswith('ahs_execution_test_agent_safe_resume'):
        raise ValueError('Dedicated safe resume DB required')
    runtime_root = Path(__file__).resolve().parents[2] / '.harness' / 'runtime'
    runtime_root.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix='safe-resume-', dir=runtime_root))
    app.state.fixture_root = root
    pool = await asyncpg.create_pool(database_url)
    if await pool.fetchval('SELECT current_database()') != name:
        raise ValueError('Test DB identity differs')
    await pool.execute('DROP SCHEMA IF EXISTS harness CASCADE; CREATE SCHEMA harness')
    store = ExecutionStore(pool)
    await store.initialize()
    service, _ = await _service_for_admission(store, root)
    service._schedule = lambda attempt: None
    app.state.execution_service = service
    try:
        yield
    finally:
        await pool.close()
        shutil.rmtree(root)


app = FastAPI(lifespan=lifespan)
app.include_router(router)
app.add_exception_handler(ExecutionError, execution_exception_handler)


def _taskhub_execution(execution: dict) -> dict:
    """TaskHub の RuntimeResumeRequest が native wire に変換する execution shape を返す。"""
    requirements = execution['requirements']
    result = {
        'schemaVersion': execution['schema_version'],
        'kind': execution['kind'],
        'idempotencyKey': execution['idempotency_key'],
        'callerRunRef': execution['caller_run_ref'],
        'workspaceRef': execution['workspace_ref'],
        'executionGrantRef': execution['execution_grant_ref'],
        'budgetsRef': execution['budgets_ref'],
        'requirements': {
            'isolation': requirements['isolation'],
            'capabilities': requirements['capabilities'],
        },
        'agentDefinitionRef': execution['agent_definition_ref'],
        'runtimeProfile': execution['runtime_profile'],
        'inputs': [{
            'kind': item['kind'], 'provenance': item['provenance'], 'contentRef': item['content_ref'],
        } for item in execution['inputs']],
        'toolRefs': execution['tool_refs'],
        'skillRefs': execution['skill_refs'],
        'mcpRefs': execution['mcp_refs'],
    }
    if execution.get('artifact_spec_ref') is not None:
        result['artifactSpecRef'] = execution['artifact_spec_ref']
    if requirements.get('worker_requirements') is not None:
        worker = requirements['worker_requirements']
        result['requirements']['workerRequirements'] = {
            'os': worker['os'], 'applications': worker['applications'], 'gpu': worker['gpu'],
            'workspaceLocality': worker['workspace_locality'], 'native': worker['native'],
        }
    if execution.get('client_key') is not None:
        result['clientKey'] = execution['client_key']
    if execution.get('approval_bindings'):
        result['approvalBindings'] = [{
            'approvalId': item['approval_id'], 'subjectDigest': item['subject_digest'],
            'waitSeconds': item['wait_seconds'], 'mode': item['mode'],
        } for item in execution['approval_bindings']]
    return result


@app.post('/safe-resume-fixture')
async def safe_resume_fixture(mode: Literal['native', 'durable_state'], cross_run: bool = False) -> dict:
    """停止・副作用解決済み predecessor と TaskHub 用の ResumeRequest を作る。"""
    service = app.state.execution_service
    # 前回の fixture round で resume した Attempt は provider を持たず dispatched のまま残り、
    # Caller の同時実行枠を占有して次の admission を 409 にする。round ごとに閉じる。
    dangling = await service.store.pool.fetch(
        "SELECT id FROM harness.execution_attempts WHERE principal=$1 AND finished_at IS NULL",
        'caller-a',
    )
    for row in dangling:
        await service.store.finish(row['id'], 'cancelled', 'fixture', 'confirmed', 0, {})
    root = app.state.fixture_root / str(uuid4())
    modes = ('native', 'durable_state') if mode == 'native' else ('durable_state',)
    service.agent_executor.runtime = _FixtureResumeAdapter(modes)
    policy = service.config.callers['caller-a']
    execution, _, _ = await _resources(service, policy, root, tool_refs=[])
    predecessor_snapshot = await service.admission.resolve('caller-a', policy, execution)
    predecessor, _ = await service.store.admit(
        'caller-a', execution.model_dump(mode='json'), predecessor_snapshot, policy.max_concurrent,
    )
    session_ref = service.agent_executor.runtime.resume_session_ref(
        'provider-session:' + predecessor['id'],
    )
    await service.store.finish(
        predecessor['id'], 'succeeded', 'fixture', 'confirmed', 0, {},
        provider_session_ref=session_ref,
    )
    current = await service.describe('caller-a', predecessor['id'])
    grant = await service.store.resource('caller-a', execution.execution_grant_ref)
    caller_run_ref = 'run:recovery:' + str(uuid4()) if cross_run else execution.caller_run_ref
    grant_ref = await service.store.put_resource('caller-a', grant.model_copy(update={
        'version': grant.version + 1, 'workspace_ref': current['workspace_ref'],
        **({'caller_run_ref': caller_run_ref, 'resume_predecessor_ref': predecessor['id']} if cross_run else {}),
    }))
    resume_execution = execution.model_copy(update={
        'idempotency_key': str(uuid4()),
        'workspace_ref': current['workspace_ref'],
        'execution_grant_ref': grant_ref,
        'caller_run_ref': caller_run_ref,
    }).model_dump(mode='json')
    return {
        'predecessorAttemptId': predecessor['id'],
        'request': {
            'schemaVersion': '1',
            'execution': _taskhub_execution(resume_execution),
            'predecessorSnapshotDigest': content_digest(predecessor_snapshot),
            'checkpointRef': None,
            'checkpointDigest': None,
        },
    }
