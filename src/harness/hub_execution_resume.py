"""Build native continuation evidence for a Hub activation."""
from .execution_contract import ResumeRequest
from .execution_resources import ExecutionError, content_digest
from .execution_resume import build_resume_manifest, check_predecessor
from .native_sessions import session_scope


class ResumeUnavailable(Exception):
    def __init__(self, cause: str):
        super().__init__(cause)
        self.cause = cause


async def session_available(execution, attempt: dict) -> str | None:
    snapshot = attempt['snapshot']
    provider = snapshot.get('provider')
    if snapshot.get('backend') != 'native' or provider not in ('claude', 'codex'):
        return 'adapter_unsupported'
    runtime = execution.agent_executor.runtime_for(provider)
    available = getattr(runtime, 'can_resume_session', None)
    if available is None or 'native' not in execution.resume_support(provider).modes:
        return 'adapter_unsupported'
    ref = attempt.get('provider_session_ref')
    if not ref:
        return 'no_session'
    if not await available(session_scope(attempt['principal'], attempt['workspace_id'], provider), ref):
        return 'not_retained'
    return None


async def resume_snapshot(execution, principal, request, snapshot: dict, previous: dict) -> dict:
    cause = await session_available(execution, previous)
    if cause:
        raise ResumeUnavailable(cause)
    try:
        check_predecessor(previous)
        resume = ResumeRequest(schema_version='1', execution=request,
            predecessor_snapshot_digest=content_digest(previous['snapshot']), required_resume_mode='native')
        operations = await execution.store.operations(previous['id'])
        manifest = build_resume_manifest(principal, previous, operations, resume, snapshot,
                                         execution.resume_support(previous['snapshot']['provider']))
    except ExecutionError as exc:
        cause = 'adapter_unsupported' if exc.reason_code in ('adapter_unsupported', 'provider_mismatch', 'runtime_mismatch') else 'not_retained'
        raise ResumeUnavailable(cause) from exc
    snapshot['resume_manifest'] = manifest.model_dump(mode='json')
    snapshot['resume_manifest_digest'] = content_digest(snapshot['resume_manifest'])
    snapshot['resume_mode'] = 'native'
    snapshot['required_resume_mode'] = 'native'
    return snapshot
