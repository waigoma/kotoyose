"""Native API の認証と wire 変換。実行保証は構成済み service に委ねる。"""

from fastapi import APIRouter, Depends, Query, Request
from fastapi.responses import JSONResponse, Response
from fastapi.security import HTTPAuthorizationCredentials, HTTPBearer

from ..auth import require_api_key
from ..capabilities import CapabilityManifest, CapabilityName, capability_manifest
from ..execution_contract import ContractModel, ExecutionCancellation, ExecutionEnvelope
from ..execution_response import unsupported_response
from ..execution_snapshot import resolved_attempt_snapshot
from ..execution_resources import ExecutionError, ResourceEnvelope, WorkspaceRegistration


_bearer = HTTPBearer(auto_error=False)


def authorize(request: Request, credentials: HTTPAuthorizationCredentials | None = Depends(_bearer)) -> None:
    """Native 有効時は設定済み Caller、無効時は既存 API 認証を適用する。"""
    service = getattr(request.app.state, "execution_service", None)
    if service is None:
        require_api_key(credentials)
        return
    principal, policy = service.config.authenticate(request.headers.get("authorization", ""))
    request.state.execution_principal = principal
    request.state.execution_policy = policy


router = APIRouter(dependencies=[Depends(authorize)])


def execution_service(request: Request):
    """設定されていない runtime を host 実行で代用しない。"""
    service = getattr(request.app.state, "execution_service", None)
    if service is None:
        raise ExecutionError("unsupported_capability", "Native execution is not configured", 501)
    return service


@router.get("/v1/capabilities", response_model=CapabilityManifest)
async def get_capabilities(request: Request) -> CapabilityManifest:
    """現在の保証を返す。未対応を host 実行で代替しない。"""
    service = getattr(request.app.state, "execution_service", None)
    return service.manifest if service is not None else capability_manifest()


@router.post("/v1/executions", status_code=202)
async def create_execution(body: ExecutionEnvelope, request: Request) -> JSONResponse:
    """永続 admission の完了後に受理証を返す。"""
    service = getattr(request.app.state, "execution_service", None)
    if service is not None:
        attempt_id = await service.dispatch(
            request.state.execution_principal, request.state.execution_policy, body.execution,
        )
        return JSONResponse(status_code=202, content={"schema_version": "1", "attempt_id": attempt_id})
    capability: CapabilityName = (
        "command_execution" if body.execution.kind == "command" else "native_execution"
    )
    return unsupported_response([capability], getattr(request.state, "request_id", "unknown"))


@router.post("/v1/resources", status_code=201)
async def register_resource(body: ResourceEnvelope, request: Request) -> dict:
    """内容を immutable ref として保存し、Caller 間の参照を隔離する。"""
    ref = await execution_service(request).register_resource(
        request.state.execution_principal, request.state.execution_policy, body.resource,
    )
    return {"schema_version": "1", "resource_ref": ref}


@router.post("/v1/execution-cancellations")
async def cancel_dispatch(body: ExecutionCancellation, request: Request) -> dict:
    """受理証の応答消失時にも、再送による新規開始を伴わず dispatch を取り消す。"""
    return await execution_service(request).cancel_dispatch(
        request.state.execution_principal, body.idempotency_key,
    )


@router.post("/v1/workspaces", status_code=201)
async def register_workspace(body: WorkspaceRegistration, request: Request) -> dict:
    """Caller の管理下にある clone を世代付き ref に変換する。"""
    return await execution_service(request).register_workspace_response(
        request.state.execution_principal, request.state.execution_policy, body,
    )


@router.get("/v1/attempts/{attempt_id}")
async def get_attempt(attempt_id: str, request: Request) -> dict:
    """状態と停止確認を分離した Attempt を返す。"""
    return await execution_service(request).describe(request.state.execution_principal, attempt_id)


@router.post("/v1/attempts/{attempt_id}/cancel")
async def cancel_attempt(attempt_id: str, body: ContractModel, request: Request) -> dict:
    """取消を要求し、まだ停止していなければ cancelling を返す。"""
    return await execution_service(request).cancel(request.state.execution_principal, attempt_id)


@router.post("/v1/grants/{ref}/revoke")
async def revoke_grant(ref: str, body: ContractModel, request: Request) -> dict:
    """不変 Grant の失効を記録し、対象実行へ伝播する。"""
    cancelled = await execution_service(request).revoke(request.state.execution_principal, ref)
    return {"schema_version": "1", "cancelled_attempt_ids": cancelled}


@router.post("/v1/attempts/{attempt_id}/reconcile")
async def reconcile_attempt(attempt_id: str, body: ContractModel, request: Request) -> dict:
    """終端後の停止状態だけを再照合し、新たな実行は開始しない。"""
    return await execution_service(request).reconcile(request.state.execution_principal, attempt_id)


@router.get("/v1/attempts/{attempt_id}/events")
async def get_events(attempt_id: str, request: Request, after: int = Query(0, ge=0), limit: int = Query(100, ge=1, le=1000)) -> dict:
    """再接続時も同じ sequence を返し、consumer に重複排除可能な cursor を渡す。"""
    events = await execution_service(request).store.events(request.state.execution_principal, attempt_id, after, limit)
    return {"schema_version": "1", "events": events, "next_cursor": events[-1]["sequence"] if events else after}


@router.get("/v1/attempts/{attempt_id}/snapshot")
async def get_attempt_snapshot(attempt_id: str, request: Request) -> dict:
    """Attempt 所有者へ、実行本文を含まない resolved snapshot を返す。"""
    attempt = await execution_service(request).store.attempt(request.state.execution_principal, attempt_id)
    return resolved_attempt_snapshot(attempt).model_dump(mode="json")


@router.get("/v1/artifacts/{ref}")
async def get_artifact(ref: str, request: Request) -> Response:
    """所有を照合した不変 bytes と digest を返す。"""
    artifact = await execution_service(request).store.artifact(request.state.execution_principal, ref)
    return Response(
        content=artifact["content"], media_type=artifact["media_type"],
        headers={"ETag": '"' + artifact["digest"] + '"', "Cache-Control": "private, no-store", "X-Content-Type-Options": "nosniff"},
    )
