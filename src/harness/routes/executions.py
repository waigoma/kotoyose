"""Native API の契約公開。実行境界が未完成の要求は開始前に拒否する。"""

from fastapi import APIRouter, Depends, Request
from fastapi.responses import JSONResponse

from ..auth import require_api_key
from ..capabilities import CapabilityManifest, CapabilityName, capability_manifest
from ..execution_contract import ExecutionEnvelope
from ..execution_response import unsupported_response


router = APIRouter(dependencies=[Depends(require_api_key)])


@router.get("/v1/capabilities", response_model=CapabilityManifest)
async def get_capabilities() -> CapabilityManifest:
    """現在の保証を返す。未対応を host 実行で代替しない。"""
    return capability_manifest()


@router.post("/v1/executions", status_code=501)
async def create_execution(body: ExecutionEnvelope, request: Request) -> JSONResponse:
    """契約を検証して明示拒否する。Attempt ID や受理済み状態を捏造しない。"""
    capability: CapabilityName = (
        "command_execution" if body.execution.kind == "command" else "native_execution"
    )
    return unsupported_response([capability], getattr(request.state, "request_id", "unknown"))
