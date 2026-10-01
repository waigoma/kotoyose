"""Native / compatibility 入口で共有する Caller 認証境界。"""

from fastapi import APIRouter, Depends, Request
from fastapi.security import HTTPAuthorizationCredentials, HTTPBearer

from .auth import require_api_key
from .execution_resources import ExecutionError
from .execution_contract import ResumeRequest
from .runtime_identity import require_expected_identity

_bearer = HTTPBearer(auto_error=False)


def authorize_execution(
    request: Request,
    credentials: HTTPAuthorizationCredentials | None = Depends(_bearer),
) -> None:
    """Native 有効時の認証を旧共有 token やローカル開発 bypass で代用しない。"""
    service = getattr(request.app.state, "execution_service", None)
    if service is None:
        require_api_key(credentials)
        if request.headers.get("x-ahs-runtime-store-id") is not None or request.headers.get("x-ahs-caller-namespace") is not None:
            raise ExecutionError("unsupported_capability", "Native runtime identity is unavailable", 501)
        return
    principal, policy = service.config.authenticate(request.headers.get("authorization", ""))
    require_expected_identity(service, principal, request.headers)
    request.state.execution_principal = principal
    request.state.execution_policy = policy


def execution_service(request: Request):
    """未設定の runtime を host 実行へ fallback しない。"""
    service = getattr(request.app.state, "execution_service", None)
    if service is None:
        raise ExecutionError("unsupported_capability", "Native execution is not configured", 501)
    return service


resume_router = APIRouter(dependencies=[Depends(authorize_execution)])


@resume_router.post("/v1/attempts/{attempt_id}/resume", status_code=202)
async def resume_attempt(attempt_id: str, body: ResumeRequest, request: Request) -> dict:
    """新 Attempt の受理証と固定した再開経路を返す。旧 Attempt の状態は復活させない。"""
    service = execution_service(request)
    new_id = await service.resume(request.state.execution_principal, request.state.execution_policy, attempt_id, body)
    description = await service.describe(request.state.execution_principal, new_id)
    return {"schema_version": "1", "attempt_id": new_id,
            "resume_manifest": description["resume_manifest"],
            "resume_manifest_digest": description["resume_manifest_digest"], "resume_mode": description["resume_mode"]}
