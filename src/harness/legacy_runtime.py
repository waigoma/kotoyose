"""Native admission と子 process が共有する legacy alias の解決。"""

from __future__ import annotations

from importlib.metadata import PackageNotFoundError, version

from .config import get_config
from .execution_resources import content_digest


def resolve_legacy_model(alias: str, config=None):
    """defaults fallback を許さず、解決後の provider adapter を検証する。"""
    from .session import RUNTIME_PROVIDER_REGISTRY

    config = config if config is not None else get_config()
    if alias not in config.models:
        raise ValueError(f"Unknown legacy models alias: {alias}")
    preset = config.preset_for(alias)
    if preset.execution_environment == "isolated":
        raise ValueError("Isolated aliases cannot use the legacy host runtime")
    if preset.provider == "claude":
        raise ValueError("Claude aliases must use the native backend")
    if preset.provider not in RUNTIME_PROVIDER_REGISTRY:
        raise ValueError(f"No legacy runtime adapter for provider: {preset.provider}")
    if preset.execution != "legacy":
        raise ValueError("Legacy runtime profiles require a legacy execution alias")
    return config, preset


def legacy_runtime_snapshot(alias: str) -> dict:
    """認証値を保存せず、alias と設定世代および取得可能な SDK 版を固定する。"""
    config, preset = resolve_legacy_model(alias)
    declared_preset = config.models[alias]
    runtime_definition = config.runtime_models.get(declared_preset.runtime_ref)
    runtime_config = {
        "preset": declared_preset.model_dump(mode="json"),
        "runtime_model": runtime_definition.model_dump(mode="json") if runtime_definition is not None else None,
    }
    if preset.execution_environment == "host" and preset.provider == "codex":
        runtime_config["effective_codex_sandbox"] = preset.codex["sandbox"]
    package = {"cursor": "cursor-sdk", "codex": "openai-codex"}.get(preset.provider)
    sdk_version = None
    if package:
        try:
            sdk_version = version(package)
        except PackageNotFoundError:
            pass
    snapshot = {
        "backend": "legacy", "legacy_model": alias, "provider": preset.provider,
        "model": preset.model, "runtime_ref": preset.runtime_ref,
        "runtime_config_digest": content_digest(runtime_config),
        "sdk_version": sdk_version, "cli_version": None,
        "isolation": "native", "credential_mode": "shared_host",
        "network": "unrestricted", "network_policy_enforced": False,
        "tools_mode": "provider_native", "sandbox": False, "credential_isolation": False,
        "safe_resume": False, "compression_control": False,
        "max_turns_enforced": False,
        "resource_limits": "observed_process_group",
    }
    if preset.execution_environment == "host":
        snapshot["execution_environment"] = "host"
    return snapshot


def validate_legacy_request(request) -> None:
    """host opt-in と、この backend が保証できない要求を入口で検証する。"""
    from .execution_resources import ExecutionError

    if request.requirements.isolation != "native":
        raise ExecutionError("unsupported_capability", "Legacy runtime profiles require isolation=native (host execution)", 501)
    unsupported = set(request.requirements.capabilities) & {
        "sandbox", "credential_isolation", "safe_resume", "client_tools", "external_mcp",
        "caller_controlled_compression", "manual_compression", "runtime_managed_compression", "context_observation",
        "operation_journal",
    }
    if unsupported:
        raise ExecutionError("unsupported_capability", "Legacy runtime does not support: " + ", ".join(sorted(unsupported)), 501)
    if request.mcp_refs or request.approval_bindings or request.client_key or any(
        ref != "builtin:sandbox-exec@1" for ref in request.tool_refs
    ):
        raise ExecutionError("unsupported_capability", "Legacy runtime does not support client tools, approvals or MCP refs", 501)
    if any(item.kind == "image" for item in request.inputs):
        raise ExecutionError("unsupported_capability", "Legacy runtime does not support image inputs", 501)
