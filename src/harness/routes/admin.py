"""
管理エンドポイント。

- POST /admin/reload       : config.yml を再読み込み
- GET  /admin/config       : 現在の設定を確認
- GET  /admin/browse       : サーバー上のファイル/ディレクトリ一覧
- POST /admin/models       : モデルを追加
- PUT  /admin/models/{id}  : モデルを更新
- DELETE /admin/models/{id}: モデルを削除
- PUT  /admin/defaults     : defaults を更新
"""

import errno
import json
import os
import shutil
import stat
import tempfile
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Callable, Literal

import structlog
from fastapi import APIRouter, Depends, HTTPException, Query, Request
from pydantic import BaseModel, Field, TypeAdapter, ValidationError, field_validator

from ..auth import require_basic_auth
from ..config import (
    AgentPreset,
    McpDefinition,
    ModelPreset,
    PromptFileDefinition,
    RuntimeModelDefinition,
    SECRET_SETTING_FIELDS,
    SkillDefinition,
    get_config,
    reload_config,
    save_config,
)
from ..db import delete_session, lookup_session
from ..interactions import soft_delete_session
from ..model_discovery import discover_models
from ..runtime.antigravity_probe import probe_antigravity_cli
from ..session import session_cache_identities, session_last_used, sessions
from ..execution_resources import (
    AliasRuntimeProfile, LegacyRuntimeProfile, NativeExecutionConfig, RuntimeProfile,
    agent_model_allowed, permitted_agent_execution, resolve_runtime_profile,
)

log = structlog.get_logger()

router = APIRouter(
    prefix="/admin",
    tags=["admin"],
    dependencies=[Depends(require_basic_auth)],
)


def _save_config_or_422(config) -> None:
    """複数階層にまたがる config 不変条件の違反を 422 として返す。"""
    _guard_profile_resolution_changes(config)
    try:
        save_config(config)
    except ValueError as exc:
        raise HTTPException(status_code=422, detail=str(exc)) from exc


def _settings_to_dict() -> dict[str, Any]:
    """取得系レスポンス用に Settings を変換し、secret の生値を除外する。"""
    settings = get_config().settings
    result: dict[str, Any] = {}
    for field in settings.__class__.model_fields:
        value = getattr(settings, field)
        if field in SECRET_SETTING_FIELDS:
            result[field] = {"set": bool(value)}
            if value:
                result[field]["hint"] = f"…{value[-4:]}"
        else:
            result[field] = value
    return result


def _config_to_dict() -> dict[str, Any]:
    """現在の HarnessConfig を JSON-safe な dict に変換する。"""
    cfg = get_config()

    def preset_dict(preset) -> dict[str, Any]:
        return {
            "execution": preset.execution,
            **({"execution_environment": preset.execution_environment}
               if preset.execution_environment is not None else {}),
            "native": preset.native.model_dump(mode="json") if preset.native is not None else None,
            "provider": preset.provider,
            "model": preset.model,
            "runtime_ref": preset.runtime_ref,
            "anthropic_base_url": preset.anthropic_base_url,
            "anthropic_auth_token_env": preset.anthropic_auth_token_env,
            "bare": preset.bare,
            "codex_home": preset.codex_home,
            "cwd": preset.cwd,
            "cwd_allowed_roots": preset.cwd_allowed_roots,
            "deny": preset.deny,
            "prompt_file_refs": preset.prompt_file_refs,
            "mcp_servers": {
                name: {k: v for k, v in srv.items()}
                for name, srv in preset.mcp_servers.items()
            },
            "mcp_refs": preset.mcp_refs,
            "memory_enabled": preset.memory_enabled,
            "memory_force": preset.memory_force,
            "memory_source": preset.memory_source,
            "memory_channel": preset.memory_channel,
            "memory_sender": preset.memory_sender,
            "fixed_conversation_key": preset.fixed_conversation_key,
            "thinking": preset.thinking,
            "thinking_budget_tokens": preset.thinking_budget_tokens,
            "effort": preset.effort,
            "timeout_seconds": preset.timeout_seconds,
            "permission_mode": preset.permission_mode,
            "required_request_headers": preset.required_request_headers,
            "allow_cwd_override": preset.allow_cwd_override,
            "setting_sources": preset.setting_sources,
            "tools": preset.tools,
            "require_isolation": preset.require_isolation,
            "strict_mcp_config": preset.strict_mcp_config,
            "system_prompt_snapshot": preset.system_prompt_snapshot,
            "output_schema": preset.output_schema,
            "plugins": preset.plugins,
            "skill_refs": preset.skill_refs,
            "skills": preset.skills,
            "agent_refs": preset.agent_refs,
            "agents": {
                name: agent.model_dump()
                for name, agent in preset.agents.items()
            },
            "codex": preset.codex,
            "cursor": preset.cursor,
            "gemini": preset.gemini,
            "antigravity": preset.antigravity,
        }

    return {
        "config_file": os.environ.get("HARNESS_CONFIG", "config.yml"),
        "prompt_root": str(_prompt_root()),
        "defaults": preset_dict(cfg.defaults),
        "models": {name: preset_dict(p) for name, p in cfg.models.items()},
        "runtime_models": {
            name: definition.model_dump() for name, definition in cfg.runtime_models.items()
        },
        "skill_definitions": {
            name: definition.model_dump()
            for name, definition in cfg.skill_definitions.items()
        },
        "agent_definitions": {
            name: definition.model_dump()
            for name, definition in cfg.agent_definitions.items()
        },
        "mcps": {name: definition.model_dump() for name, definition in cfg.mcps.items()},
        "prompt_files": {
            name: definition.model_dump() for name, definition in cfg.prompt_files.items()
        },
        "settings": _settings_to_dict(),
    }


@router.post(
    "/reload",
    summary="設定リロード",
    description=(
        "config.yml を再読み込みして設定を更新します。\n"
        "サーバーを再起動せずにモデル設定の変更を反映できます。"
    ),
)
async def reload_config_endpoint():
    try:
        cfg = reload_config()
    except ValueError as exc:
        raise HTTPException(status_code=422, detail=str(exc)) from exc
    model_ids = list(cfg.models.keys()) or ["harness-chat"]
    log.info("admin.config.reloaded", models=model_ids)
    return {
        "status": "ok",
        "message": "設定をリロードしました",
        "models": model_ids,
    }


@router.get(
    "/config",
    summary="設定確認",
    description=(
        "現在読み込まれている設定の内容を返します。\n"
        "モデルプリセット・デフォルト設定・MCP サーバー設定などを確認できます。"
    ),
)
async def show_config():
    return _config_to_dict()


@router.get("/models", summary="モデル一覧と Agent 実行 mode")
async def list_admin_models(request: Request, caller: str | None = None):
    config = get_config()
    service = getattr(request.app.state, "execution_service", None)
    principal = caller or getattr(request.state, "execution_principal", None)
    policy = service.config.callers.get(principal) if service is not None and principal is not None else None
    if caller is not None and service is not None and policy is None:
        raise HTTPException(status_code=404, detail="Unknown Caller")
    return {"data": [
        {"id": alias, "agent_execution": permitted_agent_execution(
            alias, policy, service.config if service is not None else None, config=config,
        )}
        for alias in config.models
    ]}


@router.get("/native/options", summary="Native alias の選択肢取得")
async def native_options(request: Request):
    """編集に必要な公開 policy 上限だけを返し、認証情報は投影しない。"""
    service = getattr(request.app.state, "execution_service", None)
    if service is None:
        return {"enabled": False, "callers": [], "runtime_profiles": []}
    config = service.config
    return {
        "enabled": True,
        "callers": [
            {
                "name": name,
                "runtime_profiles": policy.runtime_profiles,
                "agent_models": getattr(policy, "agent_models", []),
                "allowed_agent_models": [alias for alias in get_config().models
                                         if agent_model_allowed(alias, policy, config.runtime_profiles)],
                "workspace_roots": [str(root) for root in policy.workspace_roots],
                "max_seconds": policy.max_seconds,
                "max_memory_bytes": policy.max_memory_bytes,
                "max_pids": policy.max_pids,
                "max_cpus": policy.max_cpus,
            }
            for name, policy in config.callers.items()
        ],
        "runtime_profiles": list(config.runtime_profiles),
    }


def _execution_config_path() -> Path:
    path = os.environ.get("HARNESS_EXECUTION_CONFIG")
    if not path:
        raise HTTPException(status_code=404, detail="HARNESS_EXECUTION_CONFIG is not configured")
    return Path(path).expanduser()


def _read_execution_config() -> tuple[Path, dict]:
    path = _execution_config_path()
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(data, dict) or not isinstance(data.get("runtime_profiles", {}), dict):
            raise ValueError("execution.json runtime_profiles must be an object when present")
    except (OSError, ValueError) as exc:
        raise HTTPException(status_code=422, detail=str(exc)) from exc
    return path, data


def _optional_execution_data() -> dict | None:
    """実行設定が読める場合だけ config.yml 側の参照整合性を照合する。

    この照合は config.yml への保存すべてに掛かる付随の確認であり、execution.json の
    正本ではない。読めない・壊れている execution.json で無関係な保存 (MCP や skill 等)
    を止めないよう、どちらも照合を飛ばして警告だけ残す。execution.json の内容を
    編集する Runtime profiles の API は _read_execution_config で厳格に扱う。
    """
    configured = os.environ.get("HARNESS_EXECUTION_CONFIG")
    if not configured:
        return None
    try:
        data = json.loads(Path(configured).expanduser().read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        log.warning("admin.execution_config.unreadable", path=configured, reason=str(exc))
        return None
    if not isinstance(data, dict) or not isinstance(data.get("runtime_profiles", {}), dict):
        log.warning("admin.execution_config.invalid_shape", path=configured)
        return None
    return data


_PROFILE_ADAPTER = TypeAdapter(RuntimeProfile)


def _parse_runtime_profile(raw: object):
    if not isinstance(raw, dict):
        raise ValueError("Runtime profile must be an object")
    value = {"backend": "alias" if "alias" in raw else "native", **raw}
    return _PROFILE_ADAPTER.validate_python(value)


def _profile_alias(profile) -> str | None:
    if isinstance(profile, AliasRuntimeProfile):
        return profile.alias
    if isinstance(profile, LegacyRuntimeProfile):
        return profile.legacy_model
    return None


def _referencing_profiles(alias: str, data: dict | None = None) -> list[str]:
    data = _optional_execution_data() if data is None else data
    if data is None:
        return []
    return [name for name, raw in data.get("runtime_profiles", {}).items()
            if isinstance(raw, dict) and (raw.get("alias") == alias
                                          or raw.get("backend") == "legacy" and raw.get("legacy_model") == alias)]


def _reject_referenced_alias_removal(alias: str) -> None:
    if names := _referencing_profiles(alias):
        raise HTTPException(status_code=409, detail=f"Model alias '{alias}' is referenced by runtime profiles: {', '.join(names)}")


def _guard_profile_resolution_changes(candidate) -> None:
    """有効な profile を config.yml 側の編集で新たに無効化しない。"""
    data = _optional_execution_data()
    if data is None:
        return
    current = get_config()
    newly_broken = []
    for name, raw in data.get("runtime_profiles", {}).items():
        try:
            profile = _parse_runtime_profile(raw)
        except ValueError:
            continue
        if _profile_alias(profile) is None:
            continue
        try:
            resolve_runtime_profile(profile, config=current)
        except ValueError:
            continue
        try:
            resolve_runtime_profile(profile, config=candidate)
        except ValueError as exc:
            newly_broken.append(f"{name} ({exc})")
    if newly_broken:
        raise HTTPException(status_code=409, detail="Runtime profiles would become unresolvable: " + ", ".join(newly_broken))


def _profile_projection(name: str, raw: object) -> dict:
    value = raw if isinstance(raw, dict) else {}
    form = value.get("backend", "alias" if "alias" in value else "native")
    result = {
        "name": name, "form": form, "alias": value.get("alias") if form == "alias" else value.get("legacy_model"),
        "status": "error", "error": None, "backend": None, "provider": None, "model": None, "base_url": None,
        "cli_binary": value.get("cli_binary"), "credential_mode": value.get("credential_mode"),
        "credential_env": value.get("credential_env"), "credential_name": value.get("credential_name"),
        "resolved_credential_mode": None, "resolved_credential_env": None, "resolved_credential_name": None,
    }
    try:
        profile = _parse_runtime_profile(raw)
        resolved = resolve_runtime_profile(profile)
    except ValueError as exc:
        result["error"] = str(exc)
        return result
    preset = get_config().preset_for(resolved.legacy_model) if resolved.backend == "legacy" else None
    result.update({
        "status": "ok", "error": None,
        "backend": resolved.backend,
        "provider": resolved.provider if resolved.backend == "native" else preset.provider,
        "model": resolved.model if resolved.backend == "native" else preset.model,
        "base_url": resolved.base_url if resolved.backend == "native" else None,
        "resolved_credential_mode": resolved.credential_mode if resolved.backend == "native" else None,
        "resolved_credential_env": resolved.credential_env if resolved.backend == "native" else None,
        "resolved_credential_name": resolved.credential_name if resolved.backend == "native" else None,
    })
    return result


@router.get("/runtime-profiles", summary="Runtime profiles 一覧")
async def runtime_profiles():
    """execution.json の編集可能な profile と現在の解決結果を返す。"""
    _, data = _read_execution_config()
    return {
        "profiles": [_profile_projection(name, raw) for name, raw in data.get("runtime_profiles", {}).items()],
        "aliases": list(get_config().models), "restart_required": True,
    }


class CreateAliasProfileRequest(BaseModel):
    name: str = Field(min_length=1)
    alias: str = Field(min_length=1)
    cli_binary: Path | None = None
    credential_mode: Literal["runtime_managed", "environment"] | None = None
    credential_env: str | None = None
    credential_name: Literal["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"] = "CLAUDE_CODE_OAUTH_TOKEN"


class UpdateAliasProfileRequest(BaseModel):
    alias: str = Field(min_length=1)
    cli_binary: Path | None = None
    credential_mode: Literal["runtime_managed", "environment"] | None = None
    credential_env: str | None = None
    credential_name: Literal["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"] | None = None


def _save_execution_profiles(path: Path, data: dict) -> None:
    """全体検証後に同じ directory 内で backup と設定を原子的に置き換える。"""
    try:
        config = NativeExecutionConfig.model_validate(data)
        for name, profile in config.runtime_profiles.items():
            try:
                resolve_runtime_profile(profile)
            except ValueError as exc:
                raise ValueError(f"Runtime profile '{name}' is unresolvable: {exc}") from exc
        for policy in config.callers.values():
            if set(policy.runtime_profiles) - config.runtime_profiles.keys():
                raise ValueError("Caller policy references an unknown runtime profile")
        encoded = json.dumps(data, ensure_ascii=False, indent=2) + "\n"
        mode = stat.S_IMODE(path.stat().st_mode)
        with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent,
                                         prefix=f".{path.name}.", delete=False) as stream:
            temp_path = Path(stream.name)
            os.chmod(temp_path, mode)
            stream.write(encoded)
            stream.flush()
            os.fsync(stream.fileno())
        backup_path = path.with_name(path.name + ".bak")
        with tempfile.NamedTemporaryFile(dir=path.parent, prefix=f".{path.name}.bak.", delete=False) as backup:
            backup_temp = Path(backup.name)
        shutil.copy2(path, backup_temp)
        os.replace(backup_temp, backup_path)
        os.replace(temp_path, path)
    except (OSError, ValueError, ValidationError) as exc:
        raise HTTPException(status_code=422, detail=str(exc)) from exc
    finally:
        if "temp_path" in locals():
            temp_path.unlink(missing_ok=True)
        if "backup_temp" in locals():
            backup_temp.unlink(missing_ok=True)


@router.post("/runtime-profiles", summary="Alias runtime profile 作成")
async def create_runtime_profile(body: CreateAliasProfileRequest):
    path, data = _read_execution_config()
    if body.name in data.get("runtime_profiles", {}):
        raise HTTPException(status_code=409, detail="Runtime profile already exists")
    data.setdefault("runtime_profiles", {})[body.name] = {"backend": "alias", **body.model_dump(mode="json", exclude={"name"})}
    _save_execution_profiles(path, data)
    return {"name": body.name, "restart_required": True}


@router.put("/runtime-profiles/{name}", summary="Alias runtime profile の参照先変更")
async def update_runtime_profile(name: str, body: UpdateAliasProfileRequest):
    path, data = _read_execution_config()
    raw = data.get("runtime_profiles", {}).get(name)
    if raw is None:
        raise HTTPException(status_code=404, detail="Unknown runtime profile")
    if not isinstance(raw, dict):
        raise HTTPException(status_code=422, detail="Runtime profile must be an object")
    form = raw.get("backend", "alias" if "alias" in raw else "native")
    if form == "alias":
        raw.update(body.model_dump(mode="json", exclude_unset=True))
    elif form == "legacy":
        raw["legacy_model"] = body.alias
    else:
        raise HTTPException(status_code=422, detail="Only alias or legacy runtime profiles can be edited")
    _save_execution_profiles(path, data)
    return {"name": name, "restart_required": True}


@router.delete("/runtime-profiles/{name}", summary="Alias runtime profile 削除")
async def delete_runtime_profile(name: str):
    path, data = _read_execution_config()
    raw = data.get("runtime_profiles", {}).get(name)
    if raw is None:
        raise HTTPException(status_code=404, detail="Unknown runtime profile")
    if not isinstance(raw, dict) or raw.get("backend", "alias" if "alias" in raw else "native") not in {"alias", "legacy"}:
        raise HTTPException(status_code=422, detail="Only alias or legacy runtime profiles can be removed")
    del data["runtime_profiles"][name]
    for caller in data.get("callers", {}).values():
        if isinstance(caller, dict) and isinstance(caller.get("runtime_profiles"), list):
            caller["runtime_profiles"] = [ref for ref in caller["runtime_profiles"] if ref != name]
            if not caller["runtime_profiles"] and data.get("native_worker") is None:
                caller["isolation_modes"] = [mode for mode in caller.get("isolation_modes", ["sandbox"])
                                             if mode != "native"]
    _save_execution_profiles(path, data)
    return {"name": name, "restart_required": True}


class UpdateSettingsRequest(BaseModel):
    """Settings の部分更新。未指定の field は保存済み値を維持する。"""

    cursor_api_key: str | None = None
    anthropic_auth_token: str | None = None
    anthropic_base_url: str | None = None


@router.get("/settings", summary="Provider credentials 設定取得")
async def show_settings():
    """Settings を返す。secret は設定状態と末尾 4 文字だけを公開する。"""
    return _settings_to_dict()


@router.get(
    "/providers/antigravity/diagnostics",
    summary="Antigravity CLI 診断",
)
async def show_antigravity_diagnostics():
    """Server の既定 PATH 上にある Antigravity CLI の互換性を返す。"""
    diagnostic = await probe_antigravity_cli()
    return {
        "scope": "server_default",
        "executable": diagnostic.executable,
        "detected_version": _format_cli_version(diagnostic.detected_version),
        "minimum_version": _format_cli_version(diagnostic.minimum_version),
        "compatible": diagnostic.compatible,
        "error_code": diagnostic.error_code,
    }


def _format_cli_version(version: tuple[int, int, int] | None) -> str | None:
    return ".".join(str(part) for part in version) if version else None


@router.put("/settings", summary="Provider credentials 設定更新")
async def update_settings(body: UpdateSettingsRequest):
    """Settings を部分更新する。secret の空文字は削除、未指定は変更しない。"""
    new_cfg = get_config().model_copy(deep=True)
    for field in body.model_fields_set:
        value = getattr(body, field)
        # secret / plain を問わず空文字は「削除」。YAML に "" を残さない。
        if value == "":
            value = None
        setattr(new_cfg.settings, field, value)
    _save_config_or_422(new_cfg)
    return {"status": "ok"}


@router.get(
    "/browse",
    summary="ファイルブラウザ",
    description=(
        "指定ディレクトリの内容を返します。\n"
        "管理 UI のディレクトリ選択ダイアログで使用します。\n"
        "path を省略すると HOME ディレクトリを返します。"
    ),
)
async def browse_files(path: str = Query(default="~")):
    target = Path(os.path.expanduser(path)).resolve()
    cfg = get_config()
    root_candidates = [Path.home()]
    for preset in [cfg.defaults, *cfg.models.values()]:
        root_candidates.append(Path(preset.cwd))
        root_candidates.extend(Path(root) for root in (preset.cwd_allowed_roots or []))
    root_candidates.extend(
        Path(root)
        for root in os.environ.get("HARNESS_BROWSE_ROOTS", "").split(os.pathsep)
        if root
    )
    # target と root の両方を resolve し、symlink 経由の root 外逃逸も同じ境界判定で拒否する。
    allowed_roots = [root.expanduser().resolve() for root in root_candidates]
    if not any(target.is_relative_to(root) for root in allowed_roots):
        raise HTTPException(status_code=403, detail="許可されたディレクトリの範囲外です")
    if not target.is_dir():
        raise HTTPException(status_code=400, detail=f"'{target}' はディレクトリではありません")

    entries = []
    try:
        for entry in sorted(target.iterdir(), key=lambda e: (not e.is_dir(), e.name.lower())):
            entries.append({
                "name": entry.name,
                "path": str(entry),
                "is_dir": entry.is_dir(),
            })
    except PermissionError:
        raise HTTPException(status_code=403, detail="アクセス権限がありません")

    parent = None if target in allowed_roots else str(target.parent)
    return {"current": str(target), "parent": parent, "entries": entries}


@router.get("/providers/{provider}/models", summary="Provider のモデル候補取得")
async def provider_models(
    provider: str,
    endpoint_base_url: str | None = None,
    endpoint_api_key_env: str | None = None,
    model_id: str | None = None,
):
    """Provider で利用可能な model ID 候補を取得する。

    Args:
        provider: 対象 Provider ID。
        endpoint_base_url: Runtime Model に明示された endpoint の base URL。
        endpoint_api_key_env: endpoint の token を読む環境変数名。

    Returns:
        候補、取得元、取得日時、警告を含む discovery 結果。

    Raises:
        HTTPException: 未対応 Provider が指定された場合。
    """
    try:
        kwargs = {}
        if model_id is not None:
            if endpoint_base_url is not None or endpoint_api_key_env is not None:
                raise HTTPException(status_code=400, detail="model_id cannot be combined with endpoint overrides")
            cfg = get_config()
            if model_id not in cfg.models:
                raise ValueError("Unknown model alias")
            preset = cfg.preset_for(model_id)
            if preset.provider != provider.lower():
                raise ValueError("Model alias belongs to another provider")
            kwargs["preset"] = preset
        return await discover_models(
            provider.lower(),
            endpoint_base_url=endpoint_base_url,
            endpoint_api_key_env=endpoint_api_key_env,
            **kwargs,
        )
    except ValueError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc


class CreateModelRequest(BaseModel):
    model_id: str
    preset: ModelPreset


class RenameModelRequest(BaseModel):
    new_name: str = Field(min_length=1)
    preset: ModelPreset


def _prompt_root() -> Path:
    """管理 UI が新規 prompt file を作成できる安全な保存先を返す。"""
    configured = os.environ.get("HARNESS_PROMPT_ROOT")
    if configured:
        return Path(os.path.abspath(os.fspath(Path(configured).expanduser())))
    config_path = Path(os.path.abspath(os.fspath(Path(os.environ.get("HARNESS_CONFIG", "config.yml")).expanduser())))
    return config_path.parent / "prompts"


class PromptFileRequest(BaseModel):
    """Admin API 用の prompt file 定義。path 省略時は管理 root の既定名を使う。"""

    description: str = ""
    path: str = ""

    def to_definition(self, name: str) -> PromptFileDefinition:
        """保存用の必須 path 定義へ変換する。"""
        path = self.path or str(_prompt_root() / f"{name}.md")
        return PromptFileDefinition(description=self.description, path=path)


def _reject_unsafe_prompt_path(exc: OSError) -> None:
    """openat の symlink / 非 directory エラーを一貫して API エラーへ変換する。"""
    if exc.errno in {errno.ELOOP, errno.ENOTDIR}:
        raise HTTPException(status_code=403, detail="prompt file の path に symlink は使用できません") from exc
    raise exc


def _managed_prompt_parts(path: str) -> tuple[Path, tuple[str, ...]]:
    """root からの純粋な相対 component を返す (filesystem 解決は行わない)。"""
    root = _prompt_root()
    candidate = Path(path).expanduser()
    if not candidate.is_absolute():
        candidate = Path.cwd() / candidate
    target = Path(os.path.abspath(os.fspath(candidate)))
    if not target.is_relative_to(root) or target == root:
        raise HTTPException(
            status_code=403,
            detail=f"prompt file は管理用保存先 '{root}' の配下に置いてください",
        )
    return root, target.relative_to(root).parts


def _open_directory_no_symlinks(path: Path, *, create: bool) -> int:
    """絶対 path の各 component を O_NOFOLLOW で開く。"""
    fd = os.open("/", os.O_RDONLY | os.O_DIRECTORY)
    try:
        for component in path.parts[1:]:
            try:
                child_fd = os.open(
                    component,
                    os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW,
                    dir_fd=fd,
                )
            except FileNotFoundError:
                if not create:
                    raise
                try:
                    os.mkdir(component, mode=0o700, dir_fd=fd)
                except FileExistsError:
                    pass
                try:
                    child_fd = os.open(
                        component,
                        os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW,
                        dir_fd=fd,
                    )
                except OSError as exc:
                    _reject_unsafe_prompt_path(exc)
            except OSError as exc:
                _reject_unsafe_prompt_path(exc)
            os.close(fd)
            fd = child_fd
        return fd
    except BaseException:
        os.close(fd)
        raise


@contextmanager
def _open_managed_prompt_file(path: str, *, write: bool):
    """symlink を辿らず、root 配下に固定した prompt file descriptor を開く。"""
    root, parts = _managed_prompt_parts(path)
    directory_fd = _open_directory_no_symlinks(root, create=write)
    try:
        for component in parts[:-1]:
            try:
                child_fd = os.open(
                    component,
                    os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW,
                    dir_fd=directory_fd,
                )
            except FileNotFoundError:
                if not write:
                    raise
                try:
                    os.mkdir(component, mode=0o700, dir_fd=directory_fd)
                except FileExistsError:
                    pass
                try:
                    child_fd = os.open(
                        component,
                        os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW,
                        dir_fd=directory_fd,
                    )
                except OSError as exc:
                    _reject_unsafe_prompt_path(exc)
            except OSError as exc:
                _reject_unsafe_prompt_path(exc)
            os.close(directory_fd)
            directory_fd = child_fd
        flags = (os.O_WRONLY | os.O_CREAT) if write else os.O_RDONLY
        try:
            file_fd = os.open(parts[-1], flags | os.O_NOFOLLOW, 0o600, dir_fd=directory_fd)
        except OSError as exc:
            _reject_unsafe_prompt_path(exc)
        try:
            file_stat = os.fstat(file_fd)
            if not stat.S_ISREG(file_stat.st_mode) or file_stat.st_nlink != 1:
                raise HTTPException(status_code=403, detail="prompt file は通常の非リンク file でなければなりません")
            yield file_fd
        finally:
            os.close(file_fd)
    finally:
        os.close(directory_fd)


@router.post("/models", summary="モデル追加")
async def create_model(body: CreateModelRequest):
    cfg = get_config()
    if body.model_id in cfg.models:
        raise HTTPException(status_code=409, detail=f"Model '{body.model_id}' already exists")
    new_cfg = cfg.model_copy(deep=True)
    new_cfg.models[body.model_id] = body.preset
    _save_config_or_422(new_cfg)
    log.info("admin.model.created", model_id=body.model_id)
    return {"status": "ok", "model_id": body.model_id}


@router.put("/models/{model_id}", summary="モデル更新")
async def update_model(model_id: str, preset: ModelPreset):
    cfg = get_config()
    if model_id not in cfg.models:
        raise HTTPException(status_code=404, detail=f"Model '{model_id}' not found")
    new_cfg = cfg.model_copy(deep=True)
    new_cfg.models[model_id] = preset
    _save_config_or_422(new_cfg)
    log.info("admin.model.updated", model_id=model_id)
    return {"status": "ok", "model_id": model_id}


@router.post("/models/{model_id}/rename", summary="モデル alias の名前変更")
async def rename_model(model_id: str, body: RenameModelRequest):
    cfg = get_config()
    if model_id not in cfg.models:
        raise HTTPException(status_code=404, detail=f"Model '{model_id}' not found")
    if body.new_name != model_id and body.new_name in cfg.models:
        raise HTTPException(status_code=409, detail=f"Model '{body.new_name}' already exists")
    if body.new_name != model_id:
        _reject_referenced_alias_removal(model_id)
    new_cfg = cfg.model_copy(deep=True)
    if body.new_name != model_id:
        del new_cfg.models[model_id]
    new_cfg.models[body.new_name] = body.preset
    _save_config_or_422(new_cfg)
    return {"status": "ok", "model_id": body.new_name}


@router.delete("/models/{model_id}", summary="モデル削除")
async def delete_model(model_id: str):
    cfg = get_config()
    if model_id not in cfg.models:
        raise HTTPException(status_code=404, detail=f"Model '{model_id}' not found")
    _reject_referenced_alias_removal(model_id)
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.models[model_id]
    _save_config_or_422(new_cfg)
    log.info("admin.model.deleted", model_id=model_id)
    return {"status": "ok", "model_id": model_id}


@router.put("/defaults", summary="defaults 更新")
async def update_defaults(preset: ModelPreset):
    new_cfg = get_config().model_copy(deep=True)
    new_cfg.defaults = preset
    _save_config_or_422(new_cfg)
    log.info("admin.defaults.updated")
    return {"status": "ok"}


def _all_presets(cfg) -> dict[str, ModelPreset]:
    """defaults を含む全 preset を、参照元名付きで返す。"""
    return {"defaults": cfg.defaults, **cfg.models}


def _resource_references(field: str, resource_name: str) -> list[str]:
    """defaults と Model から個別リソースへの参照元を収集する。"""
    return [
        name
        for name, preset in _all_presets(get_config()).items()
        if (
            resource_name in getattr(preset, field)
            if isinstance(getattr(preset, field), list)
            else resource_name == getattr(preset, field)
        )
    ]


async def _save_resource(kind: str, name: str, value: Any, is_update: bool):
    """個別リソースを作成または更新し、全体参照整合性を保って保存する。"""
    cfg = get_config()
    collection = getattr(cfg, kind)
    if is_update and name not in collection:
        raise HTTPException(status_code=404, detail=f"{kind} '{name}' not found")
    if not is_update and name in collection:
        raise HTTPException(status_code=409, detail=f"{kind} '{name}' already exists")
    new_cfg = cfg.model_copy(deep=True)
    getattr(new_cfg, kind)[name] = value
    _save_config_or_422(new_cfg)
    return {"status": "ok", "name": name}


@router.post("/skills/{name}", summary="個別 Skill 追加")
async def create_skill(name: str, definition: SkillDefinition):
    return await _save_resource("skill_definitions", name, definition, False)


@router.put("/skills/{name}", summary="個別 Skill 更新")
async def update_skill(name: str, definition: SkillDefinition):
    return await _save_resource("skill_definitions", name, definition, True)


@router.delete("/skills/{name}", summary="個別 Skill 削除")
async def delete_skill(name: str):
    cfg = get_config()
    if name not in cfg.skill_definitions:
        raise HTTPException(status_code=404, detail=f"Skill '{name}' not found")
    if references := _resource_references("skill_refs", name):
        raise HTTPException(status_code=409, detail=f"Skill '{name}' is referenced by: {', '.join(references)}")
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.skill_definitions[name]
    _save_config_or_422(new_cfg)
    return {"status": "ok", "name": name}


@router.post("/agents/{name}", summary="個別 agent 追加")
async def create_agent(name: str, definition: AgentPreset):
    return await _save_resource("agent_definitions", name, definition, False)


@router.put("/agents/{name}", summary="個別 agent 更新")
async def update_agent(name: str, definition: AgentPreset):
    return await _save_resource("agent_definitions", name, definition, True)


@router.delete("/agents/{name}", summary="個別 agent 削除")
async def delete_agent(name: str):
    cfg = get_config()
    if name not in cfg.agent_definitions:
        raise HTTPException(status_code=404, detail=f"agent '{name}' not found")
    if references := _resource_references("agent_refs", name):
        raise HTTPException(
            status_code=409, detail=f"agent '{name}' is referenced by: {', '.join(references)}"
        )
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.agent_definitions[name]
    _save_config_or_422(new_cfg)
    return {"status": "ok", "name": name}


async def _mcp_probe_disconnected(request: Request) -> bool:
    """Wait for disconnect after body parsing; immediate polling misses BaseHTTPMiddleware checkpoints."""
    while True:
        if (await request.receive())["type"] == "http.disconnect":
            return True


@router.post("/mcp-probe", summary="未保存 MCP の疎通確認")
async def probe_mcp_draft(request: Request):
    """設定を保存せず、明示された一件の initialize / tools/list だけを確認する。"""
    from ..mcp_probe import MAX_CONFIG_BYTES, probe_error, run_mcp_probe
    import asyncio

    try:
        # Require JSON (as the CRUD endpoints do); simple cross-origin form posts must
        # not trigger configured commands using the browser's cached Basic credentials.
        if request.headers.get("content-type", "").split(";", 1)[0].strip().lower() != "application/json":
            raise ValueError()
        body = bytearray()
        async with asyncio.timeout(5):
            async for chunk in request.stream():
                body.extend(chunk)
                if len(body) > MAX_CONFIG_BYTES:
                    raise ValueError()
        payload = json.loads(body)
        if not isinstance(payload, dict) or set(payload) != {"server"}:
            raise ValueError()
    except (ValueError, UnicodeError, TimeoutError, RecursionError):
        return {**probe_error("validation", "invalid_config", "server を含むサイズ上限以内の JSON を指定してください"), "elapsed_ms": 0}
    return await run_mcp_probe(payload["server"], disconnected=lambda: _mcp_probe_disconnected(request))


@router.post("/mcps/{name}/probe", summary="保存済み MCP の疎通確認")
async def probe_saved_mcp(name: str, request: Request):
    from ..mcp_probe import run_mcp_probe

    if request.headers.get("content-type", "").split(";", 1)[0].strip().lower() != "application/json":
        raise HTTPException(status_code=415, detail="application/json is required")
    definition = get_config().mcps.get(name)
    if definition is None:
        raise HTTPException(status_code=404, detail="MCP not found")
    return await run_mcp_probe(definition.server, disconnected=lambda: _mcp_probe_disconnected(request))


@router.post("/mcps/{name}", summary="個別 MCP 追加")
async def create_mcp(name: str, definition: McpDefinition):
    return await _save_resource("mcps", name, definition, False)


@router.put("/mcps/{name}", summary="個別 MCP 更新")
async def update_mcp(name: str, definition: McpDefinition):
    return await _save_resource("mcps", name, definition, True)


@router.delete("/mcps/{name}", summary="個別 MCP 削除")
async def delete_mcp(name: str):
    cfg = get_config()
    if name not in cfg.mcps:
        raise HTTPException(status_code=404, detail=f"MCP '{name}' not found")
    if references := _resource_references("mcp_refs", name):
        raise HTTPException(status_code=409, detail=f"MCP '{name}' is referenced by: {', '.join(references)}")
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.mcps[name]
    _save_config_or_422(new_cfg)
    return {"status": "ok", "name": name}


@router.post("/runtime-models/{name}", summary="runtime model 追加")
async def create_runtime_model(name: str, definition: RuntimeModelDefinition):
    return await _save_resource("runtime_models", name, definition, False)


@router.put("/runtime-models/{name}", summary="runtime model 更新")
async def update_runtime_model(name: str, definition: RuntimeModelDefinition):
    return await _save_resource("runtime_models", name, definition, True)


@router.delete("/runtime-models/{name}", summary="runtime model 削除")
async def delete_runtime_model(name: str):
    cfg = get_config()
    if name not in cfg.runtime_models:
        raise HTTPException(status_code=404, detail=f"runtime model '{name}' not found")
    if references := _resource_references("runtime_ref", name):
        raise HTTPException(
            status_code=409,
            detail=f"runtime model '{name}' is referenced by: {', '.join(references)}",
        )
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.runtime_models[name]
    _save_config_or_422(new_cfg)
    return {"status": "ok", "name": name}


@router.post("/prompt-files/{name}", summary="説明付き prompt file 追加")
async def create_prompt_file(name: str, body: PromptFileRequest):
    definition = body.to_definition(name)
    return await _save_resource("prompt_files", name, definition, False)


class PromptFileContentRequest(BaseModel):
    content: str = ""


class ResourceRenameRequest(BaseModel):
    """個別リソースの参照名を変更するリクエスト。"""

    new_name: str

    @field_validator("new_name")
    @classmethod
    def _reject_blank_name(cls, value: str) -> str:
        """空白だけの名前では参照先を特定できないため拒否する。"""
        normalized = value.strip()
        if not normalized:
            raise ValueError("new_name は空白だけにできません")
        if "/" in normalized:
            raise ValueError("new_name に '/' は使用できません")
        return normalized


class PromptFileRenameRequest(ResourceRenameRequest):
    """Prompt file の参照名を変更するリクエスト。"""

    description: str | None = None
    path: str | None = None


class McpRenameRequest(ResourceRenameRequest):
    """MCP の参照名を変更するリクエスト。"""

    description: str | None = None
    server: dict[str, object] | None = None


class AgentRenameRequest(ResourceRenameRequest):
    """個別 agent の参照名と定義を変更するリクエスト。"""

    description: str | None = None
    prompt: str | None = None
    tools: list[str] | None = None
    model: Literal["haiku", "sonnet", "opus", "inherit"] | None = None


class RuntimeModelRenameRequest(ResourceRenameRequest):
    """runtime model の参照名と定義を変更するリクエスト。"""

    provider: str | None = None
    model: str | None = None
    model_provider: str | dict | None = None
    anthropic_base_url: str | None = None
    anthropic_auth_token_env: str | None = None


async def _rename_resource(
    collection_name: str,
    refs_field: str,
    resource_label: str,
    name: str,
    new_name: str,
    mutate: Callable[[Any], Any],
) -> dict[str, str]:
    """個別リソース名と全 preset の参照を 1 回の保存で変更する。"""
    cfg = get_config()
    collection = getattr(cfg, collection_name)
    if name not in collection:
        raise HTTPException(status_code=404, detail=f"{resource_label} '{name}' not found")
    if new_name == name:
        return {"status": "ok", "name": name}
    if new_name in collection:
        raise HTTPException(status_code=409, detail=f"{resource_label} '{new_name}' already exists")

    new_cfg = cfg.model_copy(deep=True)
    new_collection = getattr(new_cfg, collection_name)
    definition = mutate(new_collection.pop(name))
    new_collection[new_name] = definition
    for preset in _all_presets(new_cfg).values():
        references = getattr(preset, refs_field)
        if isinstance(references, list):
            setattr(
                preset,
                refs_field,
                [new_name if reference == name else reference for reference in references],
            )
        elif references == name:
            setattr(preset, refs_field, new_name)
    _save_config_or_422(new_cfg)
    log.info(f"admin.{collection_name.removesuffix('s')}.renamed", old=name, new=new_name)
    return {"status": "ok", "name": new_name}


@router.post("/prompt-files/{name}/rename", summary="prompt file の名前変更")
async def rename_prompt_file(name: str, body: PromptFileRenameRequest):
    """Prompt file の参照名と全 preset の参照を 1 回の保存で変更する。"""
    def mutate(definition: PromptFileDefinition) -> PromptFileDefinition:
        if body.description is not None:
            definition.description = body.description
        if body.path is not None:
            definition.path = body.path
        return definition

    return await _rename_resource(
        "prompt_files", "prompt_file_refs", "prompt file", name, body.new_name, mutate
    )


@router.post("/mcps/{name}/rename", summary="MCP の名前変更")
async def rename_mcp(name: str, body: McpRenameRequest):
    """MCP の参照名と全 preset の参照を 1 回の保存で変更する。"""
    def mutate(definition: McpDefinition) -> McpDefinition:
        # in-place 更新でなく再構築するのは server の validator を通すため (pydantic は
        # 属性代入を検証しない)。save_config の全体検証より的確な 422 を返せる。
        try:
            return McpDefinition(
                description=definition.description if body.description is None else body.description,
                server=definition.server if body.server is None else body.server,
            )
        except ValidationError as exc:
            raise HTTPException(status_code=422, detail=str(exc)) from exc

    return await _rename_resource("mcps", "mcp_refs", "MCP", name, body.new_name, mutate)


@router.post("/agents/{name}/rename", summary="個別 agent の名前変更")
async def rename_agent(name: str, body: AgentRenameRequest):
    """agent 名と全 preset の agent_refs を 1 回の保存で変更する。"""
    def mutate(definition: AgentPreset) -> AgentPreset:
        values = definition.model_dump()
        # tools:null (継承) と「送っていない」を区別するため model_fields_set で判定する。
        for field in ("description", "prompt", "tools", "model"):
            if field in body.model_fields_set:
                values[field] = getattr(body, field)
        try:
            return AgentPreset.model_validate(values)
        except ValidationError as exc:
            raise HTTPException(status_code=422, detail=str(exc)) from exc

    return await _rename_resource(
        "agent_definitions", "agent_refs", "agent", name, body.new_name, mutate
    )


@router.post("/runtime-models/{name}/rename", summary="runtime model の名前変更")
async def rename_runtime_model(name: str, body: RuntimeModelRenameRequest):
    """runtime model 名と全 preset の参照を 1 回の保存で変更する。"""
    def mutate(definition: RuntimeModelDefinition) -> RuntimeModelDefinition:
        values = definition.model_dump()
        if "provider" in body.model_fields_set:
            # UI は provider と provider 固有 field を 1 組の完全な定義として送る。
            # 空欄の key は payload から省略されるため、旧 provider の値を先に消してから合成する。
            values.update({
                "model_provider": None,
                "anthropic_base_url": None,
                "anthropic_auth_token_env": None,
            })
        for field in (
            "provider",
            "model",
            "model_provider",
            "anthropic_base_url",
            "anthropic_auth_token_env",
        ):
            if field in body.model_fields_set:
                values[field] = getattr(body, field)
        try:
            return RuntimeModelDefinition.model_validate(values)
        except ValidationError as exc:
            raise HTTPException(status_code=422, detail=str(exc)) from exc

    return await _rename_resource(
        "runtime_models", "runtime_ref", "runtime model", name, body.new_name, mutate
    )


@router.put("/prompt-files/{name}/content", summary="管理対象 prompt file 作成・更新")
async def write_prompt_file_content(name: str, body: PromptFileContentRequest):
    """HARNESS_PROMPT_ROOT 配下に限り prompt file の内容を安全に保存する。"""
    definition = get_config().prompt_files.get(name)
    if definition is None:
        raise HTTPException(status_code=404, detail=f"prompt file '{name}' not found")
    root, parts = _managed_prompt_parts(definition.path)
    with _open_managed_prompt_file(definition.path, write=True) as file_fd:
        os.ftruncate(file_fd, 0)
        with os.fdopen(file_fd, "w", encoding="utf-8", closefd=False) as file:
            file.write(body.content)
    return {"status": "ok", "path": str(root.joinpath(*parts))}


@router.get("/prompt-files/{name}/content", summary="prompt file 内容取得")
async def read_prompt_file_content(name: str):
    """登録済み prompt file の内容を返し、書き込み可否を明示する。"""
    definition = get_config().prompt_files.get(name)
    if definition is None:
        raise HTTPException(status_code=404, detail=f"prompt file '{name}' not found")
    try:
        root, parts = _managed_prompt_parts(definition.path)
    except HTTPException as exc:
        if exc.status_code != 403:
            raise
        # runtime が既に読み込む登録済み external path は、preview でも読み取りだけ許可する。
        path = Path(os.path.expanduser(definition.path))
        try:
            content = path.read_text(encoding="utf-8")
        except FileNotFoundError:
            content = ""
        except IsADirectoryError as exc:
            raise HTTPException(status_code=422, detail="prompt file の path は directory を指せません") from exc
        except UnicodeDecodeError as exc:
            raise HTTPException(status_code=422, detail="prompt file は UTF-8 でなければなりません") from exc
        return {"content": content, "path": str(path), "writable": False}

    try:
        with _open_managed_prompt_file(definition.path, write=False) as file_fd:
            with os.fdopen(file_fd, "r", encoding="utf-8", closefd=False) as file:
                content = file.read()
    except FileNotFoundError:
        content = ""
    except UnicodeDecodeError as exc:
        raise HTTPException(status_code=422, detail="prompt file は UTF-8 でなければなりません") from exc
    return {"content": content, "path": str(root.joinpath(*parts)), "writable": True}


@router.put("/prompt-files/{name}", summary="説明付き prompt file 更新")
async def update_prompt_file(name: str, body: PromptFileRequest):
    definition = body.to_definition(name)
    return await _save_resource("prompt_files", name, definition, True)


@router.delete("/prompt-files/{name}", summary="説明付き prompt file 削除")
async def delete_prompt_file(name: str):
    cfg = get_config()
    if name not in cfg.prompt_files:
        raise HTTPException(status_code=404, detail=f"prompt file '{name}' not found")
    if references := _resource_references("prompt_file_refs", name):
        raise HTTPException(status_code=409, detail=f"prompt file '{name}' is referenced by: {', '.join(references)}")
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.prompt_files[name]
    _save_config_or_422(new_cfg)
    return {"status": "ok", "name": name}


class ClearSessionRequest(BaseModel):
    conversation_key: str


@router.post(
    "/sessions/clear",
    summary="セッションリセット",
    description=(
        "指定 conversation_key のセッションを完全に破棄します。\n"
        "- インメモリ sessions / session_last_used から削除\n"
        "- Claude SDK クライアントを disconnect\n"
        "- Postgres harness.sessions の行を削除\n"
        "interactions ログ (会話履歴) は保全されます。\n"
        "固定セッション (fixed_conversation_key) の context 肥大時のリセット手段です。"
    ),
)
async def clear_session(body: ClearSessionRequest):
    key = body.conversation_key.strip()
    if not key:
        raise HTTPException(status_code=400, detail="conversation_key is required")

    client = sessions.pop(key, None)
    session_last_used.pop(key, None)
    session_cache_identities.pop(key, None)

    disconnect_error: str | None = None
    if client is not None:
        try:
            await client.disconnect()
        except Exception as e:
            disconnect_error = str(e)
            log.warning(
                "admin.session.clear.disconnect_failed",
                conversation_key=key,
                error=disconnect_error,
            )

    db_deleted = await delete_session(key)
    log.info(
        "admin.session.cleared",
        conversation_key=key,
        memory_cleared=client is not None,
        db_deleted=db_deleted,
    )
    return {
        "status": "ok",
        "conversation_key": key,
        "memory_cleared": client is not None,
        "db_deleted": db_deleted,
        "disconnect_error": disconnect_error,
    }


class DeleteSessionRequest(BaseModel):
    conversation_key: str
    runtime_session_id: str | None = None
    provider: str | None = None
    # 既存の管理 API client 向け後方互換。新規 client は runtime_session_id を使う。
    claude_session_id: str | None = None


@router.post(
    "/sessions/delete",
    summary="セッションの soft-delete (admin UI 表示から除外)",
    description=(
        "指定 (conversation_key, provider, runtime_session_id) の interactions に "
        "deleted_at 印を付けて admin UI から非表示にします。\n"
        "- 該当 session_id が現在アクティブな harness.sessions と一致する場合は "
        "あわせて DB 行削除 + メモリ client 切断も行います。\n"
        "- conversation_key のみ指定 (session_id 省略) なら legacy の ID 未記録行を "
        "soft-delete します。\n"
        "- 冪等: 既に deleted_at 付きの行は再カウントされません。\n"
        "interactions 行は物理削除されないため audit trail は保全されます。"
    ),
)
async def delete_session_endpoint(body: DeleteSessionRequest):
    key = body.conversation_key.strip()
    if not key:
        raise HTTPException(status_code=400, detail="conversation_key is required")
    raw_session_id = body.runtime_session_id or body.claude_session_id
    sid = raw_session_id.strip() if raw_session_id else None
    provider = body.provider.strip() if body.provider else None

    interactions_marked = await soft_delete_session(key, sid, provider=provider)

    # active session と一致するなら sessions DB 行 + in-memory client も処理
    # 管理画面は provider を限定せず、表示中の runtime session id と照合する。
    active_sid = await lookup_session(key, provider=provider)
    is_active_match = sid is not None and active_sid == sid

    client_disconnected = False
    db_session_deleted = False
    disconnect_error: str | None = None

    if is_active_match:
        client = sessions.pop(key, None)
        session_last_used.pop(key, None)
        session_cache_identities.pop(key, None)
        if client is not None:
            try:
                await client.disconnect()
                client_disconnected = True
            except Exception as e:
                disconnect_error = str(e)
                log.warning(
                    "admin.session.delete.disconnect_failed",
                    conversation_key=key,
                    runtime_session_id=sid,
                    error=disconnect_error,
                )
        db_session_deleted = await delete_session(key)

    log.info(
        "admin.session.deleted",
        conversation_key=key,
        runtime_session_id=sid,
        provider=provider,
        interactions_marked=interactions_marked,
        active_session_cleared=is_active_match,
        client_disconnected=client_disconnected,
        db_session_deleted=db_session_deleted,
    )
    return {
        "status": "ok",
        "conversation_key": key,
        "runtime_session_id": sid,
        "provider": provider,
        # 旧 API client が response を読んでいる場合の後方互換。
        "claude_session_id": body.claude_session_id,
        "interactions_marked_deleted": interactions_marked,
        "active_session_cleared": is_active_match,
        "client_disconnected": client_disconnected,
        "db_session_deleted": db_session_deleted,
        "disconnect_error": disconnect_error,
    }
