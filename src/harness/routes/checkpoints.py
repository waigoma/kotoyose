"""認証済み Caller の checkpoint 保存・取得・復元 API。"""

from fastapi import APIRouter, Request

from ..artifact_blob_store import ArtifactStorageError
from ..checkpoint_contract import CheckpointCapture, CheckpointRestore, CheckpointRelease
from ..checkpoint_restore import CheckpointRestorer
from ..execution_admission import workspace_path
from ..execution_http import execution_service
from ..execution_resources import ExecutionError

router = APIRouter()


@router.post('/v1/checkpoints', status_code=201)
async def create_checkpoint(body: CheckpointCapture, request: Request) -> dict:
    """現在の Caller root と source workspace を照合し、保存済み receipt を返す。"""
    service = execution_service(request)
    principal = request.state.execution_principal
    prior = await service.store.checkpoints.replay(principal, body)
    if prior is not None:
        return prior
    attempt = await service.store.attempt(principal, body.source_attempt_id)
    workspace_path(request.state.execution_policy, attempt['snapshot']['workspace_path'])
    try:
        return await service.store.checkpoints.capture(principal, body)
    except ArtifactStorageError as exc:
        raise ExecutionError('artifact_storage_error', 'Checkpoint could not be saved', 503) from exc


@router.get('/v1/checkpoints/{checkpoint_ref}')
async def get_checkpoint(checkpoint_ref: str, request: Request) -> dict:
    """削除済みの場合も保持 metadata と回復点を取得できる。"""
    return await execution_service(request).store.checkpoints.get(request.state.execution_principal, checkpoint_ref)


@router.post('/v1/checkpoints/{checkpoint_ref}/restores', status_code=201)
async def restore_checkpoint(checkpoint_ref: str, body: CheckpointRestore, request: Request) -> dict:
    """既存 workspace は上書きせず、新しい workspace ref と回復範囲を返す。"""
    return await CheckpointRestorer(execution_service(request).store).restore(
        request.state.execution_principal, request.state.execution_policy, checkpoint_ref, body,
    )


@router.post('/v1/checkpoints/{checkpoint_ref}/release')
async def release_checkpoint(checkpoint_ref: str, body: CheckpointRelease, request: Request) -> dict:
    """回復に必要な参照を自動期限で失わず、Caller の明示解除を記録する。"""
    return await execution_service(request).store.checkpoints.release(request.state.execution_principal, checkpoint_ref, body)
