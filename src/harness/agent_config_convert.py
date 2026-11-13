"""古い config.yml と execution.json から、新しい形の断片を作る。

値そのものは出さない。credential は env:変数名かファイル参照のままにする。
公式の口から外れる alias は一覧にするだけで、認めるかどうかは決めない。
"""

from __future__ import annotations

import re
from urllib.parse import urlsplit

from .agent_spec import driver_manifest

_OFFICIAL_CLAUDE_HOSTS = frozenset({"api.anthropic.com"})
_DRIVER_FOR_PROVIDER = {
    "claude": "claude.agent-sdk",
    "codex": "codex.app-server",
    "cursor": "cursor.sdk",
    "gemini": "gemini.cli",
    "antigravity": "antigravity.agy",
}
_PLACE_FOR_ISOLATION = {"sandbox": "isolated", "native": "host"}


def _clean(value):
    """None の key は断片に出さない。空の dict は残す。"""
    if isinstance(value, dict):
        return {key: _clean(item) for key, item in value.items() if item is not None}
    if isinstance(value, list):
        return [_clean(item) for item in value]
    return value


def _driver_name(provider: str, alias_body: dict) -> str:
    if provider == "antigravity" and str((alias_body.get("antigravity") or {}).get("backend") or "").lower() == "sdk":
        return "antigravity.sdk"
    try:
        return _DRIVER_FOR_PROVIDER[provider]
    except KeyError as exc:
        raise ValueError(f"unsupported provider: {provider}") from exc


def _effective(alias_body: dict, runtime_models: dict) -> tuple[str, str, str | None, str | None]:
    """preset_for と同じく、runtime_ref の provider と model が勝つ。"""
    definition = None
    ref = alias_body.get("runtime_ref")
    if ref:
        definition = runtime_models.get(ref)
        if not isinstance(definition, dict):
            raise ValueError(f"unknown runtime model: {ref}")
    provider = (definition or {}).get("provider") or alias_body.get("provider") or "claude"
    if definition is not None:
        model = definition.get("model")
    else:
        model = alias_body.get("model")
    if not isinstance(model, str) or not model.strip():
        raise ValueError("alias is missing a model")
    endpoint = alias_body.get("anthropic_base_url")
    if endpoint is None and definition is not None:
        endpoint = definition.get("anthropic_base_url")
    token_env = alias_body.get("anthropic_auth_token_env")
    if token_env is None and definition is not None:
        token_env = definition.get("anthropic_auth_token_env")
    return provider, model, endpoint, token_env


def model_family(model: str) -> str | None:
    """model id から家族を読む。分からない id は None で、codex の新しい名前を誤って外さない。"""
    text = model.lower()
    if "claude" in text:
        return "claude"
    if text.startswith("gpt-") or text.startswith(("o1", "o3", "o4")) or "codex" in text:
        return "codex"
    if "gemini" in text:
        return "gemini"
    if "grok" in text:
        return "grok"
    return None


def sanction_reasons(driver: str, model: str, endpoint: str | None) -> list[str]:
    """後で承諾が要る理由。空なら公式の組み合わせ。決めない。"""
    reasons = []
    if driver == "claude.agent-sdk" and endpoint:
        host = (urlsplit(endpoint).hostname or "").lower()
        if host not in _OFFICIAL_CLAUDE_HOSTS:
            reasons.append("unofficial_endpoint")
    provider = driver_manifest(driver).provider
    family = model_family(model)
    if provider == "claude" and family != "claude":
        reasons.append("cross_provider_model")
    elif provider == "codex" and family not in {None, "codex"}:
        reasons.append("cross_provider_model")
    elif provider == "gemini" and family not in {None, "gemini"}:
        reasons.append("cross_provider_model")
    return reasons


def _agent_binding(alias: str, provider: str, alias_body: dict, execution: dict) -> dict[str, str]:
    """今の解決と同じ場所と上限。Claude の none と write は上限 write に畳む。"""
    environment = alias_body.get("execution_environment")
    mapping = execution.get("agent_sandbox_profiles") or {}
    profiles = execution.get("runtime_profiles") or {}
    if environment != "host" and alias in mapping:
        profile = profiles.get(mapping[alias]) or {}
        if profile.get("codex_execution_mode") == "host_native_coding_v1":
            return {"place": "isolated", "surface": "write"}
        return {"place": "isolated", "surface": "exec"}
    if provider == "claude":
        # 部屋が無い機械では write を受付が落とす。上限自体は要求が write を選べるまま。
        return {"place": "isolated", "surface": "write"}
    return {"place": "host", "surface": "write"}


def _slug(driver: str, model: str) -> str:
    raw = f"{driver.split('.', 1)[0]}-{model}"
    return re.sub(r"[^A-Za-z0-9._-]+", "-", raw).strip("-") or "route"


def _route_name(members: list[tuple[str, dict]], runtime_users: dict[str, set[str]], used: set[str]) -> str:
    aliases = [alias for alias, _body in members]
    refs = {body.get("runtime_ref") for _alias, body in members}
    refs.discard(None)
    name = None
    if len(refs) == 1:
        ref = next(iter(refs))
        if runtime_users.get(ref) == set(aliases):
            name = ref
    if name is None and len(members) == 1:
        name = aliases[0]
    if name is None:
        body = members[0][1]
        name = _slug(body["_driver"], body["_model"])
    base = name
    suffix = 2
    while name in used:
        name = f"{base}-{suffix}"
        suffix += 1
    used.add(name)
    return name


def _codex_credential_names(paths: list[str]) -> dict[str, str]:
    unique = sorted({path for path in paths if path})
    if len(unique) == 1:
        return {unique[0]: "codex-chatgpt"}
    return {path: f"codex-chatgpt-{index}" for index, path in enumerate(unique, start=1)}


def _static_credential(provider: str, driver: str) -> str:
    if provider == "cursor":
        return "cursor-api-key"
    if provider == "gemini":
        return "gemini-cli"
    if driver == "antigravity.sdk":
        return "antigravity-api-key"
    if driver == "antigravity.agy":
        return "antigravity-google"
    if provider == "codex":
        return "codex-host"
    return "claude-oauth"


def convert_agent_config(config: dict, execution: dict) -> dict:
    """旧設定 2 枚から routes / agent / drivers / caller 上限と承諾候補を返す。"""
    if not isinstance(config, dict) or not isinstance(execution, dict):
        raise ValueError("config and execution must be objects")
    models = config.get("models") or {}
    runtime_models = config.get("runtime_models") or {}
    if not isinstance(models, dict) or not isinstance(runtime_models, dict):
        raise ValueError("models and runtime_models must be objects")
    profiles = execution.get("runtime_profiles") or {}
    callers = execution.get("callers") or {}
    if not isinstance(profiles, dict) or not isinstance(callers, dict):
        raise ValueError("runtime_profiles and callers must be objects")

    prepared: dict[str, dict] = {}
    auth_paths: list[str] = []
    for alias, body in models.items():
        if not isinstance(body, dict):
            raise ValueError(f"{alias} must be an object")
        try:
            provider, model, endpoint, token_env = _effective(body, runtime_models)
        except ValueError as exc:
            raise ValueError(f"{alias}: {exc}") from exc
        driver = _driver_name(provider, body)
        binding = _agent_binding(alias, provider, body, execution)
        mapped_name = (execution.get("agent_sandbox_profiles") or {}).get(alias)
        mapped = profiles.get(mapped_name) if mapped_name else None
        if not isinstance(mapped, dict):
            mapped = None
        if token_env:
            credential = f"env:{token_env}"
        elif provider == "codex" and binding["place"] == "isolated" and mapped is not None:
            if mapped.get("credential_mode") == "environment" and mapped.get("credential_env"):
                credential = f"env:{mapped['credential_env']}"
            else:
                auth = mapped.get("codex_auth_file")
                if not isinstance(auth, str) or not auth:
                    raise ValueError(f"{alias}: codex subscription profile is missing codex_auth_file")
                credential = auth  # 後で参照名へ置換する
                auth_paths.append(auth)
        else:
            credential = _static_credential(provider, driver)
        prepared[alias] = {
            **body,
            "_provider": provider,
            "_model": model,
            "_endpoint": endpoint,
            "_driver": driver,
            "_binding": binding,
            "_credential": credential,
            "_mapped": mapped,
        }

    codex_names = _codex_credential_names(auth_paths)
    for body in prepared.values():
        if body["_credential"] in codex_names:
            body["_credential"] = codex_names[body["_credential"]]

    runtime_users: dict[str, set[str]] = {}
    for alias, body in prepared.items():
        ref = body.get("runtime_ref")
        if isinstance(ref, str):
            runtime_users.setdefault(ref, set()).add(alias)

    groups: dict[tuple, list[tuple[str, dict]]] = {}
    for alias, body in prepared.items():
        signature = (body["_driver"], body["_model"], body["_endpoint"] or "", body["_credential"])
        groups.setdefault(signature, []).append((alias, body))

    used: set[str] = set()
    routes: dict[str, dict] = {}
    alias_patch: dict[str, dict] = {}
    acknowledgements = []
    for signature in sorted(groups):
        members = sorted(groups[signature], key=lambda item: item[0])
        name = _route_name(members, runtime_users, used)
        sample = members[0][1]
        route = {
            "driver": sample["_driver"],
            "model": sample["_model"],
            "endpoint": sample["_endpoint"],
            "credential": sample["_credential"],
        }
        routes[name] = route
        for alias, body in members:
            alias_patch[alias] = {"route": name, "agent": body["_binding"]}
            reasons = sanction_reasons(sample["_driver"], sample["_model"], sample["_endpoint"])
            if reasons:
                acknowledgements.append({"alias": alias, "route": name, "reasons": reasons})

    drivers: dict[str, dict] = {}
    for body in prepared.values():
        driver = body["_driver"]
        install = drivers.setdefault(driver, {"cli_binary": None, "rootfs": None, "rootfs_digest": None, "credentials": {}})
        mapped = body["_mapped"]
        if isinstance(mapped, dict):
            cli = mapped.get("cli_binary")
            if isinstance(cli, str) and install["cli_binary"] in {None, cli}:
                install["cli_binary"] = cli
            elif isinstance(cli, str) and install["cli_binary"] != cli:
                # driver につき 1 つ。coding の binary を優先し、同じなら最初のまま。
                if mapped.get("codex_execution_mode") == "host_native_coding_v1":
                    install["cli_binary"] = cli
            rootfs = mapped.get("codex_rootfs")
            digest = mapped.get("codex_rootfs_digest")
            if mapped.get("codex_execution_mode") == "host_native_coding_v1":
                if isinstance(rootfs, str):
                    install["rootfs"] = rootfs
                if isinstance(digest, str):
                    install["rootfs_digest"] = digest
            elif install["rootfs"] is None and isinstance(rootfs, str):
                install["rootfs"] = rootfs
                if isinstance(digest, str):
                    install["rootfs_digest"] = digest
        credential = body["_credential"]
        if credential.startswith("env:"):
            continue
        if credential in install["credentials"]:
            continue
        if credential == "claude-oauth":
            install["credentials"][credential] = {"mode": "runtime_managed"}
        elif credential == "codex-chatgpt" or credential.startswith("codex-chatgpt-"):
            auth = None
            mapped = body["_mapped"] or {}
            if isinstance(mapped.get("codex_auth_file"), str):
                auth = mapped["codex_auth_file"]
            install["credentials"][credential] = {"mode": "chatgpt_subscription", "auth_file": auth}
        # cursor / gemini / antigravity / host codex の参照名は route に残し、ファイルは置かない。
    cli = execution.get("agent_cli_binary")
    if isinstance(cli, str) and "claude.agent-sdk" in drivers and drivers["claude.agent-sdk"]["cli_binary"] is None:
        drivers["claude.agent-sdk"]["cli_binary"] = cli

    caller_patch = {}
    for name, caller in sorted(callers.items()):
        if not isinstance(caller, dict):
            raise ValueError(f"caller {name} must be an object")
        places = []
        for mode in caller.get("isolation_modes") or ["sandbox"]:
            place = _PLACE_FOR_ISOLATION.get(mode)
            if place is None:
                raise ValueError(f"caller {name} has unknown isolation mode: {mode}")
            if place not in places:
                places.append(place)
        caller_patch[name] = {"places": places, "max_surface": "write"}

    return _clean({
        "config": {"routes": routes, "models": dict(sorted(alias_patch.items()))},
        "execution": {"drivers": drivers, "callers": caller_patch},
        "sanction_acknowledgements": sorted(acknowledgements, key=lambda item: item["alias"]),
    })
