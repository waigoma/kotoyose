"""Authentication shared by compatibility and native HTTP entry points."""

from fastapi import Depends, HTTPException, Request
from fastapi.security import HTTPAuthorizationCredentials, HTTPBearer

from . import auth
from .execution_resources import ExecutionError
from .runtime_identity import require_expected_identity

_bearer = HTTPBearer(auto_error=False)


async def authorize_api_key(
    request: Request,
    credentials: HTTPAuthorizationCredentials | None = Depends(_bearer),
) -> None:
    """Verify an ahs_ key and record its identity on request.state.

    Non-ahs_ tokens never await anything here, so legacy requests keep the ordering
    of the sync legacy dependency below.
    """
    request.state.api_key_name = None
    request.state.api_key_caller = None
    request.state.execution_principal = None
    request.state.execution_policy = None
    token = credentials.credentials if credentials is not None else None
    if not token or not token.startswith("ahs_"):
        return
    service = getattr(request.app.state, "execution_service", None)
    store = getattr(request.app.state, "api_key_store", None)
    key = await store.authenticate(token) if store is not None else None
    if key is None:
        return
    auth.require_api_key(credentials, verified_key=key)
    request.state.api_key_name = key["name"]
    request.state.api_key_caller = key["caller"]
    if key["caller"] is not None and service is not None:
        principal, policy = service.config.authenticate(request.headers.get("authorization", ""), key["caller"])
        require_expected_identity(service, principal, request.headers)
        request.state.execution_principal = principal
        request.state.execution_policy = policy
    elif request.headers.get("x-ahs-runtime-store-id") is not None or request.headers.get("x-ahs-caller-namespace") is not None:
        raise ExecutionError("authentication_failed", "Caller credential required", 401)


def authorize_execution(
    request: Request,
    credentials: HTTPAuthorizationCredentials | None = Depends(_bearer),
    _key: None = Depends(authorize_api_key),
) -> None:
    """Legacy bearer path. Skipped when a verified API key already set the identity."""
    if request.state.api_key_name is not None:
        return
    service = getattr(request.app.state, "execution_service", None)
    store = getattr(request.app.state, "api_key_store", None)
    config = service.config if service is not None else None
    legacy_allowed = getattr(config, "legacy_bearer", True)
    token = credentials.credentials if credentials is not None else None
    if service is None and auth.API_KEY is None and token and token.startswith("ahs_"):
        raise HTTPException(status_code=401, detail="Invalid or missing API key", headers={"WWW-Authenticate": "Bearer"})
    if not legacy_allowed:
        raise HTTPException(status_code=401, detail="Invalid or missing API key", headers={"WWW-Authenticate": "Bearer"})
    if service is not None:
        try:
            principal, policy = config.authenticate(request.headers.get("authorization", ""))
        except ExecutionError:
            # The admin token may still be used for ordinary model calls during migration.
            auth.require_api_key(credentials)
            if auth.API_KEY is None:
                raise ExecutionError("authentication_failed", "Invalid caller credential", 401) from None
        else:
            require_expected_identity(service, principal, request.headers)
            request.state.execution_principal = principal
            request.state.execution_policy = policy
    else:
        auth.require_api_key(credentials)
        if request.headers.get("x-ahs-runtime-store-id") is not None or request.headers.get("x-ahs-caller-namespace") is not None:
            raise ExecutionError("unsupported_capability", "Native runtime identity is unavailable", 501)
    if store is not None and token is not None:
        store.record_legacy()


def authorize_native_execution(request: Request, _: None = Depends(authorize_execution)) -> None:
    if (request.state.execution_principal is None and
            (request.state.api_key_name is not None or getattr(request.app.state, "execution_service", None) is not None)):
        raise ExecutionError("authentication_failed", "Caller-bound credential required", 401)


def execution_service(request: Request):
    service = getattr(request.app.state, "execution_service", None)
    if service is None:
        raise ExecutionError("unsupported_capability", "Native execution is not configured", 501)
    return service
