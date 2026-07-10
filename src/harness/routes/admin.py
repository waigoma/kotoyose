"""
管理エンドポイント。

- POST /admin/reload       : config.yml を再読み込み
- GET  /admin/config       : 現在の設定を確認
- GET  /admin/browse       : サーバー上のファイル/ディレクトリ一覧 (system_prompt_files 選択用)
- POST /admin/models       : モデルを追加
- PUT  /admin/models/{id}  : モデルを更新
- DELETE /admin/models/{id}: モデルを削除
- PUT  /admin/defaults     : defaults を更新
"""

import os
from pathlib import Path
from typing import Any

import structlog
from fastapi import APIRouter, Depends, HTTPException, Query
from pydantic import BaseModel, RootModel, ValidationError, model_validator

from ..auth import require_basic_auth
from ..config import ModelPreset, SkillProfile, get_config, reload_config, save_config
from ..db import delete_session, lookup_session
from ..interactions import soft_delete_session
from ..model_discovery import discover_models
from ..session import session_last_used, sessions

log = structlog.get_logger()

router = APIRouter(
    prefix="/admin",
    tags=["admin"],
    dependencies=[Depends(require_basic_auth)],
)


def _save_config_or_422(config) -> None:
    """複数階層にまたがる config 不変条件の違反を 422 として返す。"""
    try:
        save_config(config)
    except ValidationError as exc:
        raise HTTPException(status_code=422, detail=str(exc)) from exc


def _config_to_dict() -> dict[str, Any]:
    """現在の HarnessConfig を JSON-safe な dict に変換する。"""
    cfg = get_config()

    def preset_dict(preset) -> dict[str, Any]:
        return {
            "provider": preset.provider,
            "model": preset.model,
            "bare": preset.bare,
            "cwd": preset.cwd,
            "cwd_allowed_roots": preset.cwd_allowed_roots,
            "deny": preset.deny,
            "system_prompt_files": preset.system_prompt_files,
            "mcp_servers": {
                name: {k: v for k, v in srv.items()}
                for name, srv in preset.mcp_servers.items()
            },
            "mcp_profiles": preset.mcp_profiles,
            "memory_enabled": preset.memory_enabled,
            "memory_force": preset.memory_force,
            "memory_source": preset.memory_source,
            "memory_channel": preset.memory_channel,
            "memory_sender": preset.memory_sender,
            "fixed_conversation_key": preset.fixed_conversation_key,
            "thinking": preset.thinking,
            "thinking_budget_tokens": preset.thinking_budget_tokens,
            "effort": preset.effort,
            "allow_cwd_override": preset.allow_cwd_override,
            "setting_sources": preset.setting_sources,
            "plugins": preset.plugins,
            "skill_profiles": preset.skill_profiles,
            "skills": preset.skills,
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
        "defaults": preset_dict(cfg.defaults),
        "models": {name: preset_dict(p) for name, p in cfg.models.items()},
        "skill_profiles": {
            name: profile.model_dump()
            for name, profile in cfg.skill_profiles.items()
        },
        "mcp_profiles": {
            name: {server: dict(settings) for server, settings in profile.items()}
            for name, profile in cfg.mcp_profiles.items()
        },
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
    cfg = reload_config()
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


@router.get(
    "/browse",
    summary="ファイルブラウザ",
    description=(
        "指定ディレクトリの内容を返します。\n"
        "system_prompt_files の選択ダイアログで使用します。\n"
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
async def provider_models(provider: str):
    """Provider で利用可能な model ID 候補を取得する。

    Args:
        provider: 対象 Provider ID。

    Returns:
        候補、取得元、取得日時、警告を含む discovery 結果。

    Raises:
        HTTPException: 未対応 Provider が指定された場合。
    """
    try:
        return await discover_models(provider.lower())
    except ValueError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc


class CreateModelRequest(BaseModel):
    model_id: str
    preset: ModelPreset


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


@router.delete("/models/{model_id}", summary="モデル削除")
async def delete_model(model_id: str):
    cfg = get_config()
    if model_id not in cfg.models:
        raise HTTPException(status_code=404, detail=f"Model '{model_id}' not found")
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


class McpProfileRequest(RootModel[dict[str, dict]]):
    """inline MCP server 設定と同じスキーマの named profile request。"""

    @model_validator(mode="after")
    def _validate_servers(self) -> "McpProfileRequest":
        """ModelPreset の MCP 検証を profile API にも適用する。"""
        ModelPreset(mcp_servers=self.root)
        return self


def _profile_references(profile_type: str, profile_name: str) -> list[str]:
    """指定 profile を参照している defaults / Model 名を返す。"""
    cfg = get_config()
    references: list[str] = []
    for preset_name, preset in {"defaults": cfg.defaults, **cfg.models}.items():
        profile_names = getattr(preset, profile_type)
        if profile_name in profile_names:
            references.append(preset_name)
    return references


@router.post("/skill-profiles/{profile_name}", summary="Skills profile 追加")
async def create_skill_profile(profile_name: str, profile: SkillProfile):
    cfg = get_config()
    if profile_name in cfg.skill_profiles:
        raise HTTPException(
            status_code=409, detail=f"Skill profile '{profile_name}' already exists"
        )
    new_cfg = cfg.model_copy(deep=True)
    new_cfg.skill_profiles[profile_name] = profile
    _save_config_or_422(new_cfg)
    log.info("admin.skill_profile.created", profile_name=profile_name)
    return {"status": "ok", "profile_name": profile_name}


@router.put("/skill-profiles/{profile_name}", summary="Skills profile 更新")
async def update_skill_profile(profile_name: str, profile: SkillProfile):
    cfg = get_config()
    if profile_name not in cfg.skill_profiles:
        raise HTTPException(
            status_code=404, detail=f"Skill profile '{profile_name}' not found"
        )
    new_cfg = cfg.model_copy(deep=True)
    new_cfg.skill_profiles[profile_name] = profile
    _save_config_or_422(new_cfg)
    log.info("admin.skill_profile.updated", profile_name=profile_name)
    return {"status": "ok", "profile_name": profile_name}


@router.delete("/skill-profiles/{profile_name}", summary="Skills profile 削除")
async def delete_skill_profile(profile_name: str):
    cfg = get_config()
    if profile_name not in cfg.skill_profiles:
        raise HTTPException(
            status_code=404, detail=f"Skill profile '{profile_name}' not found"
        )
    references = _profile_references("skill_profiles", profile_name)
    if references:
        raise HTTPException(
            status_code=409,
            detail=f"Skill profile '{profile_name}' is referenced by: {', '.join(references)}",
        )
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.skill_profiles[profile_name]
    _save_config_or_422(new_cfg)
    log.info("admin.skill_profile.deleted", profile_name=profile_name)
    return {"status": "ok", "profile_name": profile_name}


@router.post("/mcp-profiles/{profile_name}", summary="MCP profile 追加")
async def create_mcp_profile(profile_name: str, profile: McpProfileRequest):
    cfg = get_config()
    if profile_name in cfg.mcp_profiles:
        raise HTTPException(
            status_code=409, detail=f"MCP profile '{profile_name}' already exists"
        )
    new_cfg = cfg.model_copy(deep=True)
    new_cfg.mcp_profiles[profile_name] = profile.root
    _save_config_or_422(new_cfg)
    log.info("admin.mcp_profile.created", profile_name=profile_name)
    return {"status": "ok", "profile_name": profile_name}


@router.put("/mcp-profiles/{profile_name}", summary="MCP profile 更新")
async def update_mcp_profile(profile_name: str, profile: McpProfileRequest):
    cfg = get_config()
    if profile_name not in cfg.mcp_profiles:
        raise HTTPException(
            status_code=404, detail=f"MCP profile '{profile_name}' not found"
        )
    new_cfg = cfg.model_copy(deep=True)
    new_cfg.mcp_profiles[profile_name] = profile.root
    _save_config_or_422(new_cfg)
    log.info("admin.mcp_profile.updated", profile_name=profile_name)
    return {"status": "ok", "profile_name": profile_name}


@router.delete("/mcp-profiles/{profile_name}", summary="MCP profile 削除")
async def delete_mcp_profile(profile_name: str):
    cfg = get_config()
    if profile_name not in cfg.mcp_profiles:
        raise HTTPException(
            status_code=404, detail=f"MCP profile '{profile_name}' not found"
        )
    references = _profile_references("mcp_profiles", profile_name)
    if references:
        raise HTTPException(
            status_code=409,
            detail=f"MCP profile '{profile_name}' is referenced by: {', '.join(references)}",
        )
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.mcp_profiles[profile_name]
    _save_config_or_422(new_cfg)
    log.info("admin.mcp_profile.deleted", profile_name=profile_name)
    return {"status": "ok", "profile_name": profile_name}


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
    claude_session_id: str | None = None


@router.post(
    "/sessions/delete",
    summary="セッションの soft-delete (admin UI 表示から除外)",
    description=(
        "指定 (conversation_key, claude_session_id) の interactions に "
        "deleted_at 印を付けて admin UI から非表示にします。\n"
        "- 該当 session_id が現在アクティブな harness.sessions と一致する場合は "
        "あわせて DB 行削除 + メモリ client 切断も行います。\n"
        "- conversation_key のみ指定 (claude_session_id 省略) なら NULL session_id の "
        "旧データを soft-delete します。\n"
        "- 冪等: 既に deleted_at 付きの行は再カウントされません。\n"
        "interactions 行は物理削除されないため audit trail は保全されます。"
    ),
)
async def delete_session_endpoint(body: DeleteSessionRequest):
    key = body.conversation_key.strip()
    if not key:
        raise HTTPException(status_code=400, detail="conversation_key is required")
    sid = body.claude_session_id.strip() if body.claude_session_id else None

    interactions_marked = await soft_delete_session(key, sid)

    # active session と一致するなら sessions DB 行 + in-memory client も処理
    active_sid = await lookup_session(key)
    is_active_match = sid is not None and active_sid == sid

    client_disconnected = False
    db_session_deleted = False
    disconnect_error: str | None = None

    if is_active_match:
        client = sessions.pop(key, None)
        session_last_used.pop(key, None)
        if client is not None:
            try:
                await client.disconnect()
                client_disconnected = True
            except Exception as e:
                disconnect_error = str(e)
                log.warning(
                    "admin.session.delete.disconnect_failed",
                    conversation_key=key,
                    claude_session_id=sid,
                    error=disconnect_error,
                )
        db_session_deleted = await delete_session(key)

    log.info(
        "admin.session.deleted",
        conversation_key=key,
        claude_session_id=sid,
        interactions_marked=interactions_marked,
        active_session_cleared=is_active_match,
        client_disconnected=client_disconnected,
        db_session_deleted=db_session_deleted,
    )
    return {
        "status": "ok",
        "conversation_key": key,
        "claude_session_id": sid,
        "interactions_marked_deleted": interactions_marked,
        "active_session_cleared": is_active_match,
        "client_disconnected": client_disconnected,
        "db_session_deleted": db_session_deleted,
        "disconnect_error": disconnect_error,
    }
