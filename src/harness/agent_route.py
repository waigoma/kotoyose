"""route と agent が付いた alias の解決。

古い field だけの alias はここを通らない。profile と alias の model 一致は見ない。
model は route が持ち、機械の binary と認証ファイルは drivers が持つ。
drivers が無いときは runtime_profiles と agent_cli から同じ材料を導く。
"""

from __future__ import annotations

from .agent_spec import (
    CODING_MODE, JAIL_MODE, driver_manifest, driver_name_for_provider, native_bypass_error,
)


def _bind_surface(resolved, surface: str):
    """snapshot に出さない。accepted_runs が上限として読む。"""
    resolved._agent_surface = surface
    return resolved


def _mapped_profile(settings, alias: str):
    mapping = getattr(settings, "agent_sandbox_profiles", None) or {}
    if alias not in mapping:
        return None
    return (getattr(settings, "runtime_profiles", None) or {}).get(mapping[alias])


def _install_for(settings, route, provider: str, alias: str):
    """宣言された drivers を優先し、無ければ古い profile から同じ機械の材料を取る。"""
    from .execution_resources import DriverCredential, DriverInstall

    drivers = getattr(settings, "drivers", None)
    if drivers is not None:
        found = drivers.get(route.driver)
        if found is None:
            raise ValueError(f"driver {route.driver} is not installed on this machine")
        return found if isinstance(found, DriverInstall) else DriverInstall.model_validate(found)
    mapped = _mapped_profile(settings, alias)
    credentials = {}
    cli = None
    rootfs = None
    digest = None
    if not route.credential.startswith("env:"):
        if provider == "codex" and mapped is not None:
            cli = mapped.cli_binary
            rootfs = getattr(mapped, "codex_rootfs", None)
            digest = getattr(mapped, "codex_rootfs_digest", None)
            credentials[route.credential] = DriverCredential(
                mode=mapped.credential_mode, auth_file=getattr(mapped, "codex_auth_file", None),
            )
        elif provider == "claude":
            cli = getattr(settings, "agent_cli_binary", None)
            mode = getattr(settings, "agent_credential_mode", "runtime_managed")
            if mode == "chatgpt_subscription":
                raise ValueError("Claude alias cannot use a Codex credential")
            credentials[route.credential] = DriverCredential(mode=mode)
    elif provider == "claude":
        cli = getattr(settings, "agent_cli_binary", None)
    elif provider == "codex" and mapped is not None:
        cli = mapped.cli_binary
        rootfs = getattr(mapped, "codex_rootfs", None)
        digest = getattr(mapped, "codex_rootfs_digest", None)
    return DriverInstall(cli_binary=cli, rootfs=rootfs, rootfs_digest=digest, credentials=credentials)


def _claude_credential(route, install, settings) -> tuple[str, str | None, str]:
    """env: は preset 側で解決する。名前付きの runtime_managed は機械の既定名を使う。"""
    if route.credential.startswith("env:"):
        return "runtime_managed", None, "CLAUDE_CODE_OAUTH_TOKEN"
    spec = install.credentials.get(route.credential)
    if spec is None:
        raise ValueError(f"unknown credential: {route.credential}")
    if spec.mode == "environment":
        env_name = getattr(settings, "agent_credential_env", None)
        if not env_name:
            raise ValueError("environment credentials must be declared as env:NAME")
        name = getattr(settings, "agent_credential_name", None) or "ANTHROPIC_API_KEY"
        return "environment", env_name, name
    if spec.mode != "runtime_managed":
        raise ValueError("Claude alias cannot use a Codex credential")
    name = getattr(settings, "agent_credential_name", None) or "CLAUDE_CODE_OAUTH_TOKEN"
    return "runtime_managed", None, name


def _codex_credential(route, install) -> tuple[str, str | None, str, object]:
    if route.credential.startswith("env:"):
        return "environment", route.credential.removeprefix("env:"), "OPENAI_API_KEY", None
    spec = install.credentials.get(route.credential)
    if spec is None:
        raise ValueError(f"unknown credential: {route.credential}")
    if spec.mode == "environment":
        raise ValueError("environment credentials must be declared as env:NAME")
    if spec.mode == "chatgpt_subscription":
        return "chatgpt_subscription", None, "CODEX_CHATGPT_AUTH", spec.auth_file
    raise ValueError("Codex route credential is not a subscription or env reference")


def _resolve_claude(alias, preset, settings, config, route, install):
    from .execution_resources import AliasRuntimeProfile, resolve_runtime_profile

    cli = install.cli_binary or getattr(settings, "agent_cli_binary", None)
    if cli is None:
        raise ValueError("claude cli_binary is not configured")
    mode, env_name, name = _claude_credential(route, install, settings)
    profile = AliasRuntimeProfile(
        alias=alias, cli_binary=cli, credential_mode=mode, credential_env=env_name, credential_name=name,
        compression_mode=getattr(settings, "agent_compression_mode", "runtime_managed"),
    )
    # preset_for が route の model と endpoint を既に重ねてある。
    return resolve_runtime_profile(profile, config=config)


def _resolve_codex(alias, preset, settings, config, route, install, *, resolve_preferences: bool, resolve_prompts: bool):
    from .codex_preferences import resolve_codex_preferences
    from .execution_resources import NativeRuntimeProfile, ResolvedCodexRuntimeProfile
    from .preset_prompts import resolve_preset_prompts

    manifest = driver_manifest(route.driver)
    cell = next((item for item in manifest.surfaces if item.surface == preset.agent.surface), None)
    if cell is None or not cell.admitted or cell.execution_mode is None:
        raise ValueError(f"surface {preset.agent.surface!r} is not admitted for {route.driver}")
    message = native_bypass_error("codex", preset.codex.get("dangerously_bypass_approvals_and_sandbox"))
    if message:
        raise ValueError(message)
    cred_mode, cred_env, cred_name, auth_file = _codex_credential(route, install)
    mapped = _mapped_profile(settings, alias)
    cli = install.cli_binary or getattr(mapped, "cli_binary", None)
    if cli is None:
        raise ValueError("codex cli_binary is not configured")
    fields = {
        "provider": "codex",
        "model": route.model,
        "cli_binary": cli,
        "codex_execution_mode": cell.execution_mode,
        "credential_mode": cred_mode,
        "credential_env": cred_env,
        "credential_name": cred_name,
        "codex_auth_file": auth_file,
        "compression_mode": getattr(mapped, "compression_mode", None) or "runtime_managed",
    }
    rootfs = install.rootfs or getattr(mapped, "codex_rootfs", None)
    digest = install.rootfs_digest or getattr(mapped, "codex_rootfs_digest", None)
    if rootfs is not None:
        fields["codex_rootfs"] = rootfs
    if digest is not None:
        fields["codex_rootfs_digest"] = digest
    egress = getattr(mapped, "codex_egress_limits", None)
    if egress is not None:
        fields["codex_egress_limits"] = egress
    profile = NativeRuntimeProfile(**fields)
    saved_environment = preset.execution_environment if preset.execution_environment == "isolated" else None
    if not resolve_preferences:
        if saved_environment == "isolated":
            return ResolvedCodexRuntimeProfile(**profile.model_dump(), execution_environment="isolated")
        return profile
    from .agent_spec import alias_sandbox, stores_sdk_sandbox

    sandbox = alias_sandbox(
        "codex", preset.execution_environment, cell.execution_mode, preset.codex.get("sandbox"),
    )
    preferences = resolve_codex_preferences(
        route.model, preset.effort, preset.codex.get("timeout", preset.timeout_seconds),
    )
    prompts = resolve_preset_prompts(config, preset) if resolve_prompts else None
    return ResolvedCodexRuntimeProfile(
        **profile.model_dump(), codex_preferences=preferences, execution_environment=saved_environment,
        codex_sandbox=(sandbox if stores_sdk_sandbox("codex", cell.execution_mode) else None),
        preset_prompt_snapshot=prompts,
    )


def resolve_declared_agent(alias: str, preset, settings, config, *, resolve_preferences: bool, resolve_prompts: bool):
    """新しい形の alias を、今日の解決器と同じ profile にする。"""
    if preset.route is None or preset.agent is None:
        raise ValueError("alias agent binding requires both route and agent")
    route = config.routes.get(preset.route)
    if route is None:
        raise ValueError(f"Unknown route: {preset.route}")
    manifest = driver_manifest(route.driver)
    if preset.agent.place not in manifest.places:
        raise ValueError(f"agent.place={preset.agent.place!r} is not supported for {route.driver}")
    if preset.agent.place == "host":
        from .execution_resources import LegacyRuntimeProfile
        from .legacy_runtime import resolve_legacy_model

        resolve_legacy_model(alias, config)
        return _bind_surface(LegacyRuntimeProfile(backend="legacy", legacy_model=alias), preset.agent.surface)
    cell = next((item for item in manifest.surfaces if item.surface == preset.agent.surface), None)
    if cell is None or not cell.admitted:
        raise ValueError(f"surface {preset.agent.surface!r} is not admitted for {route.driver}")
    install = _install_for(settings, route, manifest.provider, alias)
    if manifest.provider == "claude":
        resolved = _resolve_claude(alias, preset, settings, config, route, install)
    elif manifest.provider == "codex":
        if cell.execution_mode not in {JAIL_MODE, CODING_MODE}:
            raise ValueError(f"surface {preset.agent.surface!r} is not admitted for {route.driver}")
        resolved = _resolve_codex(
            alias, preset, settings, config, route, install,
            resolve_preferences=resolve_preferences, resolve_prompts=resolve_prompts,
        )
    else:
        raise ValueError(f"{route.driver} cannot run isolated")
    return _bind_surface(resolved, preset.agent.surface)


def published_agent(alias: str, policy, settings, *, config) -> dict | None:
    """/v1/models の agent。許可されない alias は agent_execution と同じく出さない。"""
    from .execution_resources import permitted_agent_execution, resolve_agent_model

    if config is None or permitted_agent_execution(alias, policy, settings, config=config) is None:
        return None
    preset = config.preset_for(alias, resolve_execution_environment=False)
    try:
        resolved = resolve_agent_model(alias, settings, config=config, resolve_prompts=False)
    except (OSError, ValueError):
        return None
    if preset.route is not None and preset.agent is not None:
        driver = config.routes[preset.route].driver
        provider = driver_manifest(driver).provider
        place, surface = preset.agent.place, preset.agent.surface
    else:
        provider = getattr(resolved, "provider", None) or preset.provider
        interface = None
        if provider == "antigravity" and str((preset.antigravity or {}).get("backend") or "").lower() == "sdk":
            interface = "sdk"
        driver = driver_name_for_provider(provider, interface=interface)
        place = "isolated" if resolved.backend == "native" else "host"
        if provider == "codex" and getattr(resolved, "codex_execution_mode", None) == JAIL_MODE:
            surface = "exec"
        else:
            surface = "write"
    return {
        "place": place,
        "surface": surface,
        "provider": provider,
        "driver": driver,
        "enforced": place == "isolated",
    }
