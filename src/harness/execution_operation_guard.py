"""実操作直前の Grant・Attempt・workspace writer の共通照合。"""

import json
import asyncpg

from .execution_resources import ExecutionError


async def authorize_operation(conn: asyncpg.Connection, attempt_id: str, principal: str | None = None):
    """Grant → Attempt の lock 順を維持し、取消と古い世代の新規効果を拒否する。"""
    initial = await conn.fetchrow('SELECT * FROM harness.execution_attempts WHERE id=$1', attempt_id)
    if initial is None or (principal is not None and initial['principal'] != principal):
        raise ExecutionError('invalid_request', 'Unknown attempt', 404)
    request = json.loads(initial['request'])
    grant = await conn.fetchrow(
        "SELECT revoked_at,(payload->>'expires_at')::timestamptz > now() "
        "AND (payload->>'not_before')::timestamptz <= now() AS valid FROM harness.execution_resources "
        "WHERE principal=$1 AND ref=$2 FOR UPDATE", initial['principal'], request['execution_grant_ref'],
    )
    row = await conn.fetchrow(
        'SELECT a.* FROM harness.execution_attempts a JOIN harness.execution_workspaces w ON w.id=a.workspace_id '
        'WHERE a.id=$1 AND w.generation=a.generation AND w.writer_attempt=a.id FOR UPDATE OF a', attempt_id,
    )
    if row is None or row['status'] != 'running' or grant is None or grant['revoked_at'] or not grant['valid']:
        raise ExecutionError('permission_denied', 'Attempt no longer admits operations', 403)
    if await conn.fetchval("SELECT EXISTS(SELECT 1 FROM harness.execution_operations WHERE attempt_id=$1 AND state='unknown')", attempt_id):
        raise ExecutionError('request_conflict', 'Prior operation has an unresolved outcome', 409)
    return row
