"""
設定モジュール。

環境変数の読み込みと ClaudeAgentOptions の組み立てを担当する。
"""

import json
import os
import time
import urllib.request
from pathlib import Path
from typing import Literal

from dotenv import load_dotenv
from claude_agent_sdk import ClaudeAgentOptions
from claude_agent_sdk.types import SystemPromptPreset, ThinkingConfig, ToolsPreset
from pydantic import BaseModel, Field, field_validator, model_validator
import yaml

load_dotenv()

# 環境変数名を SPEC.md に合わせて HARNESS_TOKEN にする。
# 後方互換として API_KEY も受け付ける。
API_KEY: str | None = (
    os.environ.get("HARNESS_TOKEN")
    or os.environ.get("API_KEY")
    or None
)

# /admin (Web UI + API) で使う HTTP Basic 認証のユーザー名。
# パスワードは HARNESS_TOKEN を流用する。
BASIC_AUTH_USER: str = os.environ.get("HARNESS_BASIC_USER") or "harness-service"

def _build_database_url() -> str | None:
    """個別の POSTGRES_* 変数から asyncpg 用 DSN を組み立てる。
    いずれかが未設定なら None を返す (インメモリモード)。
    """
    host = os.environ.get("POSTGRES_URL")
    port = os.environ.get("POSTGRES_PORT", "5432")
    user = os.environ.get("POSTGRES_USER")
    password = os.environ.get("POSTGRES_PASSWORD")
    db = os.environ.get("POSTGRES_DB")

    if not all([host, user, password, db]):
        return None
    return f"postgresql://{user}:{password}@{host}:{port}/{db}"


DATABASE_URL: str | None = _build_database_url()

LOG_LEVEL: str = os.environ.get("LOG_LEVEL", "INFO").upper()

SESSION_TTL_SECONDS: int = int(os.environ.get("SESSION_TTL_SECONDS", "1800"))

# memory-service hook (M2.5)
# 未設定なら hook は完全無効 (開発環境/テスト用)
MEMORY_SERVICE_URL: str | None = os.environ.get("MEMORY_SERVICE_URL") or None
MEMORY_SERVICE_TOKEN: str | None = os.environ.get("MEMORY_SERVICE_TOKEN") or None


class ModelPreset(BaseModel):
    model: str | None = None  # SDK に渡す Claude モデル ID (例: "claude-sonnet-4-5-20241022")
    bare: bool = True  # True = --bare: CLAUDE.md/MCP/skills/agents/commands の自動検出を無効化
    cwd: str = "~/harness-workspace"
    deny: list[str] = Field(default_factory=list)
    system_prompt_files: list[str] = Field(default_factory=list)  # 追記するファイルのパス
    mcp_servers: dict[str, dict] = Field(default_factory=dict)  # MCP サーバー設定
    memory_enabled: bool = False  # ゲート: True で memory-service への記録を許可
    memory_force: bool = False  # ヘッダなしでも fallback context で発火させる
    fixed_conversation_key: str | None = None  # ヘッダなしでも v1 パスに固定する key (airi など)

    # Thinking / effort 設定。
    #   thinking:
    #     - None     -> SDK のデフォルト挙動 (Opus 4.6+ では adaptive)
    #     - "adaptive" -> {"type": "adaptive"} を明示送信
    #     - "enabled"  -> {"type": "enabled", "budget_tokens": N} (旧形式)
    #     - "disabled" -> {"type": "disabled"} (Haiku など adaptive 非対応モデル用)
    #   effort: low | medium | high | xhigh | max | None
    #     - xhigh は Opus 4.7 で追加された段階 (high と max の間)。
    #     - Haiku 4.5 / Sonnet 4.5 は effort 非対応。
    #     - SDK 0.1.72 の Literal には xhigh が無いが、SDK は値をそのまま
    #       CLI 引数 (--effort) に転送するため文字列として通る。
    thinking: Literal["adaptive", "enabled", "disabled"] | None = None
    thinking_budget_tokens: int | None = None
    effort: Literal["low", "medium", "high", "xhigh", "max"] | None = None

    @field_validator("cwd")
    @classmethod
    def expand_cwd(cls, v: str) -> str:
        return os.path.expanduser(v)

    @field_validator("system_prompt_files", mode="before")
    @classmethod
    def expand_prompt_files(cls, v: list[str]) -> list[str]:
        return [os.path.expanduser(p) for p in v]

    @model_validator(mode="after")
    def _validate_thinking(self) -> "ModelPreset":
        if self.thinking == "enabled" and self.thinking_budget_tokens is None:
            raise ValueError(
                "thinking='enabled' のときは thinking_budget_tokens を指定してください"
            )
        return self


class HarnessConfig(BaseModel):
    defaults: ModelPreset = ModelPreset()
    models: dict[str, ModelPreset] = {}

    def preset_for(self, model: str) -> ModelPreset:
        """モデル名に対応する preset を返す。なければ defaults を使う。"""
        return self.models.get(model, self.defaults)


def _load_yaml_config() -> HarnessConfig:
    """HARNESS_CONFIG 環境変数 (デフォルト: config.yml) からロード。"""
    path = os.environ.get("HARNESS_CONFIG", "config.yml")
    if os.path.exists(path):
        with open(path) as f:
            data = yaml.safe_load(f) or {}
        return HarnessConfig.model_validate(data)
    return HarnessConfig()


_config = _load_yaml_config()


def get_config() -> HarnessConfig:
    """現在の HarnessConfig を返す。"""
    return _config


def reload_config() -> HarnessConfig:
    """config.yml を再読み込みして _config を更新する。"""
    global _config
    _config = _load_yaml_config()
    return _config


def save_config(cfg: HarnessConfig) -> None:
    """HarnessConfig を config.yml に書き込み、in-memory を同期する。"""
    global _config
    path = os.environ.get("HARNESS_CONFIG", "config.yml")
    with open(path, "w", encoding="utf-8") as f:
        yaml.dump(cfg.model_dump(), f, allow_unicode=True, default_flow_style=False)
    _config = cfg


def _build_system_prompt(files: list[str]) -> SystemPromptPreset:
    """system_prompt_files の内容を append した SystemPromptPreset を組み立てる。"""
    append_parts: list[str] = []
    for path in files:
        p = Path(path)
        if p.exists():
            try:
                append_parts.append(p.read_text(encoding="utf-8"))
            except UnicodeDecodeError as e:
                raise ValueError(
                    f"system_prompt_file '{p}' は UTF-8 でエンコードされていません: {e}"
                ) from e

    preset: SystemPromptPreset = {"type": "preset", "preset": "claude_code"}
    if append_parts:
        preset["append"] = "\n".join(append_parts)
    return preset


_CREDENTIALS_PATH = Path.home() / ".claude" / ".credentials.json"

_OAUTH_TOKEN_URL = "https://platform.claude.com/v1/oauth/token"
_OAUTH_CLIENT_ID = "9d1c250a-e61b-44d9-88ed-5944d1962f5e"
_EXPIRY_BUFFER_MS = 60_000  # 期限 60 秒前に refresh する


def _get_oauth_token() -> str | None:
    """~/.claude/.credentials.json から有効な OAuth アクセストークンを取得する。

    期限切れの場合は refresh_token でトークンを更新して返す。
    認証情報がない・取得失敗の場合は None。
    """
    if not _CREDENTIALS_PATH.exists():
        return None
    try:
        data = json.loads(_CREDENTIALS_PATH.read_text())
        oauth = data.get("claudeAiOauth", {})
        access_token: str = oauth.get("accessToken", "")
        expires_at: int = oauth.get("expiresAt", 0)

        if expires_at > time.time() * 1000 + _EXPIRY_BUFFER_MS:
            return access_token  # まだ有効

        # 期限切れ → refresh
        refresh_tok: str = oauth.get("refreshToken", "")
        if not refresh_tok:
            return access_token  # refresh 不可: 現トークンをベストエフォートで返す
        payload = json.dumps({
            "grant_type": "refresh_token",
            "refresh_token": refresh_tok,
            "client_id": _OAUTH_CLIENT_ID,
        }).encode()
        req = urllib.request.Request(
            _OAUTH_TOKEN_URL,
            data=payload,
            headers={"Content-Type": "application/json"},
        )
        with urllib.request.urlopen(req, timeout=10) as resp:
            body = json.loads(resp.read())
        return body["access_token"]
    except Exception:
        return None


def _build_auth_env() -> dict[str, str]:
    """--bare モード用の認証・エンドポイント環境変数を組み立てる。

    優先順位:
      1. ANTHROPIC_AUTH_TOKEN 環境変数
      2. ANTHROPIC_API_KEY 環境変数
      3. ~/.claude/.credentials.json の OAuth トークン (自動 refresh 付き)

    ANTHROPIC_BASE_URL が設定されていれば Claude サブプロセスに転送する。
    """
    env: dict[str, str] = {}

    # エンドポイント上書き (例: プロキシ経由でデプロイする場合)
    base_url = os.environ.get("ANTHROPIC_BASE_URL")
    if base_url:
        env["ANTHROPIC_BASE_URL"] = base_url

    # 認証トークン: 外部設定 > credentials ファイル
    token = (
        os.environ.get("ANTHROPIC_AUTH_TOKEN")
        or os.environ.get("ANTHROPIC_API_KEY")
        or _get_oauth_token()
    )
    if token:
        env["ANTHROPIC_API_KEY"] = token

    return env


def _build_thinking(p: ModelPreset) -> ThinkingConfig | None:
    """ModelPreset から SDK 用 ThinkingConfig (TypedDict) を組み立てる。

    None を返した場合は SDK のデフォルト挙動 (モデルに応じた自動選択) になる。
    Haiku 系は adaptive 非対応のため、明示的に "disabled" を指定すること。
    """
    if p.thinking is None:
        return None
    if p.thinking == "adaptive":
        return {"type": "adaptive"}
    if p.thinking == "disabled":
        return {"type": "disabled"}
    if p.thinking == "enabled":
        # ModelPreset._validate_thinking で budget の存在は保証されている
        return {"type": "enabled", "budget_tokens": p.thinking_budget_tokens}  # type: ignore[typeddict-item]
    return None


def build_options(model: str = "harness-chat") -> ClaudeAgentOptions:
    """モデル名に対応する ClaudeAgentOptions を返す。"""
    p = _config.preset_for(model)
    extra: dict[str, str | None] = {}
    env: dict[str, str] = {}
    if p.bare:
        extra["bare"] = None  # --bare: CLAUDE.md/MCP/skills/agents/commands の自動検出を無効化
        env = _build_auth_env()  # 認証・エンドポイント env を Claude サブプロセスに注入
    return ClaudeAgentOptions(
        # tools=["Bash","Edit","Read","Write","Glob","Grep","WebFetch","WebSearch","TodoWrite","Task"],
        tools=ToolsPreset(type="preset", preset="claude_code"),
        setting_sources=["project"],
        model=p.model,
        cwd=p.cwd,
        permission_mode="bypassPermissions",
        # allowed_tools=["WebFetch"],
        disallowed_tools=p.deny,
        system_prompt=_build_system_prompt(p.system_prompt_files),
        extra_args=extra,
        env=env,
        mcp_servers=p.mcp_servers,
        thinking=_build_thinking(p),
        effort=p.effort,  # type: ignore[arg-type]  # SDK Literal に xhigh が未追加
    )
