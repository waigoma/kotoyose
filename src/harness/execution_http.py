"""Authentication shared by compatibility and native HTTP entry points."""

from fastapi import Depends, HTTPException, Request
from fastapi.security import HTTPAuthorizationCredentials, HTTPBearer

from . import auth
from .config import get_config
from .execution_resources import ExecutionError, agent_profile_allowed, authenticate_client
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
    request.state.legacy_bearer_used = False
    token = credentials.credentials if credentials is not None else None
    if not token or not token.startswith("ahs_"):
        return
    service = getattr(request.app.state, "execution_service", None)
    store = getattr(request.app.state, "api_key_store", None)
    key = await store.authenticate(token) if store is not None else None
    if key is None:
        return
    auth.require_api_key(credentials, verified_key=key)
    if not key["caller"]:
        raise HTTPException(
            status_code=401,
            detail="API key has no client bound; re-issue this key with a client",
            headers={"WWW-Authenticate": "Bearer"},
        )
    request.state.api_key_name = key["name"]
    request.state.api_key_caller = key["caller"]
    principal, policy = _authenticate(service, request.headers.get("authorization", ""), key["caller"])
    if service is not None:
        require_expected_identity(service, principal, request.headers)
    request.state.execution_principal = principal
    request.state.execution_policy = policy


def _authenticate(service, authorization: str, key_client: str | None = None):
    """Authenticate through the execution config when present, else against config.yml clients."""
    config = getattr(service, "config", None)
    if config is not None:
        if key_client is None:
            return config.authenticate(authorization)
        return config.authenticate(authorization, key_client)
    return authenticate_client(authorization, key_client)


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
    try:
        principal, policy = _authenticate(service, request.headers.get("authorization", ""))
    except ExecutionError:
        # The admin token may still be used for ordinary model calls during migration.
        auth.require_api_key(credentials)
        if service is not None and auth.API_KEY is None:
            raise ExecutionError("authentication_failed", "Invalid client credential", 401) from None
        if request.headers.get("x-ahs-runtime-store-id") is not None or request.headers.get("x-ahs-caller-namespace") is not None:
            if service is None:
                raise ExecutionError("unsupported_capability", "Native runtime identity is unavailable", 501) from None
    else:
        if service is not None:
            require_expected_identity(service, principal, request.headers)
        elif request.headers.get("x-ahs-runtime-store-id") is not None or request.headers.get("x-ahs-caller-namespace") is not None:
            raise ExecutionError("unsupported_capability", "Native runtime identity is unavailable", 501)
        request.state.execution_principal = principal
        request.state.execution_policy = policy
    if store is not None and token is not None:
        store.record_legacy()
        request.state.legacy_bearer_used = True


def enforce_model_scope(request: Request, alias: str) -> None:
    """Record legacy alias usage and enforce client model/profile scope when set."""
    state = getattr(request, "state", None)
    if getattr(state, "legacy_bearer_used", False):
        store = getattr(request.app.state, "api_key_store", None)
        if store is not None:
            store.record_legacy_alias(alias)
    policy = getattr(state, "execution_policy", None)
    if policy is None:
        return
    service = getattr(request.app.state, "execution_service", None)
    settings = getattr(service, "config", None)
    if not agent_profile_allowed(alias, policy, settings, config=get_config()):
        raise ExecutionError("permission_denied", f"Model '{alias}' is outside this API key's client scope", 403)


def authorize_native_execution(request: Request, _: None = Depends(authorize_execution)) -> None:
    if (request.state.execution_principal is None and
            (request.state.api_key_name is not None or getattr(request.app.state, "execution_service", None) is not None)):
        raise ExecutionError("authentication_failed", "Client-bound credential required", 401)


def execution_service(request: Request):
    service = getattr(request.app.state, "execution_service", None)
    if service is None:
        raise ExecutionError("unsupported_capability", "Native execution is not configured", 501)
    return service
