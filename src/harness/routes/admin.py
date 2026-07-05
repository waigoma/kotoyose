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
from pydantic import BaseModel

from ..auth import require_basic_auth
from ..config import ModelPreset, get_config, reload_config, save_config
from ..db import delete_session, lookup_session
from ..interactions import soft_delete_session
from ..session import session_last_used, sessions

log = structlog.get_logger()

router = APIRouter(
    prefix="/admin",
    tags=["admin"],
    dependencies=[Depends(require_basic_auth)],
)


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

    parent = str(target.parent) if target != target.parent else None
    return {"current": str(target), "parent": parent, "entries": entries}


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
    save_config(new_cfg)
    log.info("admin.model.created", model_id=body.model_id)
    return {"status": "ok", "model_id": body.model_id}


@router.put("/models/{model_id}", summary="モデル更新")
async def update_model(model_id: str, preset: ModelPreset):
    cfg = get_config()
    if model_id not in cfg.models:
        raise HTTPException(status_code=404, detail=f"Model '{model_id}' not found")
    new_cfg = cfg.model_copy(deep=True)
    new_cfg.models[model_id] = preset
    save_config(new_cfg)
    log.info("admin.model.updated", model_id=model_id)
    return {"status": "ok", "model_id": model_id}


@router.delete("/models/{model_id}", summary="モデル削除")
async def delete_model(model_id: str):
    cfg = get_config()
    if model_id not in cfg.models:
        raise HTTPException(status_code=404, detail=f"Model '{model_id}' not found")
    new_cfg = cfg.model_copy(deep=True)
    del new_cfg.models[model_id]
    save_config(new_cfg)
    log.info("admin.model.deleted", model_id=model_id)
    return {"status": "ok", "model_id": model_id}


@router.put("/defaults", summary="defaults 更新")
async def update_defaults(preset: ModelPreset):
    new_cfg = get_config().model_copy(deep=True)
    new_cfg.defaults = preset
    save_config(new_cfg)
    log.info("admin.defaults.updated")
    return {"status": "ok"}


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
