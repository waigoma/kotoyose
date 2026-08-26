"""
設定モジュール。

環境変数の読み込みと ClaudeAgentOptions の組み立てを担当する。
"""

import json
import os
import re
import time
import urllib.request
from pathlib import Path
from typing import Literal

from dotenv import load_dotenv
from claude_agent_sdk import ClaudeAgentOptions
from claude_agent_sdk.types import (
    AgentDefinition,
    SystemPromptPreset,
    ThinkingConfig,
    ToolsPreset,
)
from pydantic import BaseModel, Field, field_validator, model_validator
import structlog
import yaml

load_dotenv()

log = structlog.get_logger()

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


SECRET_SETTING_FIELDS: frozenset[str] = frozenset({
    "cursor_api_key",
    "anthropic_auth_token",
})


# _inject_mcp_request_headers() と同じ構文だけを起動時に検証する。
_MCP_REQUEST_HEADER_TEMPLATE = re.compile(r"\{\{header:([A-Za-z0-9-]+)\}\}")


class AgentPreset(BaseModel):
    """Claude SDK の AgentDefinition へ変換する設定上の subagent 定義。"""

    description: str
    prompt: str
    tools: list[str] | None = None
    model: Literal["haiku", "sonnet", "opus", "inherit"] = "inherit"


class ModelPreset(BaseModel):
    provider: Literal["claude", "codex", "cursor", "gemini", "antigravity"] = "claude"
    model: str | None = None  # SDK に渡す Claude モデル ID (例: "claude-sonnet-4-5-20241022")
    runtime_ref: str | None = None  # HarnessConfig.runtime_models の参照名
    anthropic_base_url: str | None = None
    anthropic_auth_token_env: str | None = None
    bare: bool = True  # True = --bare: CLAUDE.md/MCP/skills/agents/commands の自動検出を無効化
    # codex 専用の隔離弁。bare (= project_doc_max_bytes: 0) が塞ぐのは *project* の
    # AGENTS.md だけで、$CODEX_HOME/AGENTS.md と $CODEX_HOME/plugins は塞げない
    # (Claude の --bare と守備範囲が違う)。判定者のように個人の作法を継がせたくない
    # preset には、専用の CODEX_HOME を与える。auth.json も配下なので、認証を
    # 引き継ぐには symlink を張った最小構成の home を用意すること。
    codex_home: str | None = None
    # validate_default: Pydantic は既定値にバリデータを走らせないため、これが無いと
    # cwd を省いた preset だけ expand_cwd が動かず '~/harness-workspace' が未展開のまま
    # SDK へ渡り、"Working directory does not exist: ~/..." で実行時に失敗する。
    cwd: str = Field(default="~/harness-workspace", validate_default=True)
    # Claude SDK に渡す built-in tools の絞り込み (preset 単位の allowlist)。
    #   None (既定) → 従来通り ToolsPreset(type="preset", preset="claude_code") (全 built-in tool)。
    #     既存 preset の挙動は一切変えない。
    #   リスト指定 (空リスト含む) → 列挙した built-in tool 名だけを SDK へ渡す。
    #     空リスト [] は「built-in tool なし」を意味する有効値。SDK の `tools` は
    #     built-in tool 専用のスコープであり、MCP サーバー由来のツールは
    #     mcp_servers/mcp_refs の設定に従い別途利用可能 (影響を受けない)。
    #   deny (disallowed_tools) とは独立に併用可能 (defense in depth)。
    tools: list[str] | None = None
    deny: list[str] = Field(default_factory=list)
    prompt_file_refs: list[str] = Field(default_factory=list)  # HarnessConfig.prompt_files の参照名
    mcp_servers: dict[str, dict] = Field(default_factory=dict)  # MCP サーバー設定
    mcp_refs: list[str] = Field(default_factory=list)  # HarnessConfig.mcps の参照名
    # MCP header の `{{header:...}}` テンプレートへ渡すため、HTTP request に必須な header 名。
    # 認証値は config に保存せず、リクエストごとに build_options() へ受け渡す。
    required_request_headers: list[str] = Field(default_factory=list)
    # 旧 memory-service hook の後方互換フィールド。hook は commit d1e51c5 で撤去済み。
    # 既存 YAML の round-trip だけを維持し、新 Memory Gateway の制御には使用しない。
    memory_enabled: bool = False
    memory_force: bool = False
    fixed_conversation_key: str | None = None  # ヘッダなしでも v1 パスに固定する key (airi など)
    # 以下 3 項目も旧 hook の後方互換値。新規設定では使用しない。
    # memory_force=True かつ X-Memory-Source ヘッダなし時の fallback source 値。
    # 任意文字列を許容 (中継地点で型を絞らず、判定は memory-service 側に委ねる)。
    # 推奨値は memory-service が現在受け付けている 'discord' / 'openwebui' / 'n8n' / 'manual'。
    # airi のような OpenWebUI 互換クライアントは 'openwebui' が自然。
    # None の場合は 'manual' (汎用) で送信される。
    memory_source: str | None = None
    # X-Memory-Channel ヘッダ未指定時の fallback channel 値。
    # None の場合は f"preset:{model}" (例: "preset:airi-test") で送信される。
    # airi のような HEADER 付与困難なクライアントから "airi:default" 等を指定可能にするための設定。
    memory_channel: str | None = None
    # X-Memory-Sender ヘッダ未指定時の fallback sender 値。
    # None の場合は "default" で送信される。
    # 同様にユーザー名や bot 名を preset 単位で固定したい時に使う。
    memory_sender: str | None = None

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
    # Claude の idle timeout。CLI provider は各 provider 設定の timeout を優先する。
    timeout_seconds: float | None = Field(default=None, gt=0)
    # Claude SDK の権限ポリシー。既定値は既存互換の bypassPermissions。
    permission_mode: Literal["default", "acceptEdits", "bypassPermissions", "plan", "dontAsk"] = "bypassPermissions"

    # per-request cwd 上書きの opt-in ゲート。
    # False (既定) の preset に cwd を含むリクエストが来ると build_options で ValueError、
    # chat.py で 400 を返す。TaskHub の coding_run worker など worktree を指定する
    # 呼び出し元のみ True を設定し、他 preset への誤送信を loud に失敗させる。
    allow_cwd_override: bool = False

    # allow_cwd_override=True の場合、per-request cwd の上書き先を制限するルートディレクトリ群。
    # None (既定) または空リストの場合、allow_cwd_override=True は ValidationError で拒否される。
    # リストの各要素は ~ 展開可能。chat.py で resolve() + is_relative_to() で検証される。
    # シンボリックリンクと .. を使った迂回を拒否する目的 (resolve の使用意図をコメントに残す)。
    cwd_allowed_roots: list[str] | None = None

    # Claude SDK に渡す --setting-sources の値。
    #   None (既定) → build_options で ["project"] にフォールバック (既存 preset 動作を維持)。
    #   明示指定    → 空リスト含めそのまま SDK へ渡す。
    #   推奨例:
    #     ["user", "project"] — user 設定 (plugins/skills) + worktree の CLAUDE.md を両方読む
    #     ["project"]         — プロジェクト設定のみ (デフォルト相当)
    #     []                  — 設定ファイルを一切読まない (隔離モード)
    setting_sources: list[Literal["user", "project", "local"]] | None = None

    # require_isolation=True の preset は「設定ソースを一切読まない」ことを不変条件として要求する。
    # 未信頼 cwd で Agent tool を露出する (bare:false) Task Hub 実行系のような preset に付与し、
    # setting_sources:null/省略への手戻りを ModelPreset レベルで拒否する。ModelPreset バリデータ
    # ゆえ admin API 経由 (update_model 等) の更新でも発火する — HarnessConfig 階層のガードは
    # model_copy + dict 代入経路を素通りするため、この階層に置くのが要。
    require_isolation: bool = False

    # プラグイン束のパス (--plugin-dir に転送)。skills/agents/commands 等を同梱した
    # ディレクトリを指す。絶対パス or ~/ 展開 (system_prompt_files と同じ流儀)。
    # _validate_plugins で存在と最小マニフェストを起動時に検証する。
    plugins: list[str] = Field(default_factory=list)

    skill_refs: list[str] = Field(default_factory=list)  # HarnessConfig.skill_definitions の参照名

    # 有効化する skill の選別 (context filter)。
    #   None=SDK 自動構成なし / "all"=発見した全 skill 有効 /
    #   [names]=列挙のみ有効 (残りは隠す) / []=全 skill 消灯。
    # plugins で読み込んだ束の中から名前で絞る。
    skills: list[str] | Literal["all"] | None = None

    agent_refs: list[str] = Field(default_factory=list)  # HarnessConfig.agent_definitions の参照名

    # Claude SDK にプログラマティック定義として渡す subagent 群。
    # bare:true でもファイル自動検出に頼らず明示的に注入できるため、
    # 信頼境界を保ったまま preset ごとの補助 agent を構成できる。
    # agent_refs との合成は HarnessConfig.resolve_agents が担い、同名は inline を優先する。
    agents: dict[str, AgentPreset] = Field(default_factory=dict)

    # provider 固有設定。codex / cursor / gemini / antigravity の CLI adapter が参照する。
    codex: dict[str, object] = Field(default_factory=dict)
    cursor: dict[str, object] = Field(default_factory=dict)
    gemini: dict[str, object] = Field(default_factory=dict)
    antigravity: dict[str, object] = Field(default_factory=dict)

    @model_validator(mode="before")
    @classmethod
    def _reject_removed_system_prompt_files(cls, value: object) -> object:
        """旧 field の API 経由の無言破棄を防ぐ。"""
        if isinstance(value, dict) and "system_prompt_files" in value:
            raise ValueError(
                "system_prompt_files は廃止されました。"
                "prompt_files に定義し、prompt_file_refs で参照してください"
            )
        return value

    @field_validator("cwd")
    @classmethod
    def expand_cwd(cls, v: str) -> str:
        return os.path.expanduser(v)

    @field_validator("skill_refs", "mcp_refs", "prompt_file_refs", "agent_refs")
    @classmethod
    def _reject_duplicate_profiles(cls, value: list[str]) -> list[str]:
        """同じ参照の二重指定による plugin / skill の重複注入を拒否する。"""
        seen: set[str] = set()
        duplicates: list[str] = []
        for name in value:
            if name in seen and name not in duplicates:
                duplicates.append(name)
            seen.add(name)
        if duplicates:
            raise ValueError(f"参照を重複指定できません: {', '.join(duplicates)}")
        return value

    @field_validator("mcp_servers")
    @classmethod
    def _validate_mcp_servers(cls, v: dict[str, dict]) -> dict[str, dict]:
        """各 MCP server エントリが Claude SDK の McpServerConfig スキーマを満たすことを検証する。

        - type: 'http' / 'sse' なら url が必須
        - type: 'stdio' (または省略) なら command が必須
        - url がある場合は type が 'http' または 'sse' のいずれかでなければならない
          (`url` だけ書いて `type` を忘れる事故が一番多い)
        """
        for name, srv in v.items():
            if not isinstance(srv, dict):
                raise ValueError(f"mcp_servers['{name}'] は dict でなければなりません")
            stype = srv.get("type")
            has_url = "url" in srv
            has_cmd = "command" in srv

            if stype is not None and stype not in ("http", "sse", "stdio"):
                raise ValueError(
                    f"mcp_servers['{name}'].type は 'http' / 'sse' / 'stdio' のいずれかでなければなりません (受領: {stype!r})"
                )
            if has_url and stype not in ("http", "sse"):
                raise ValueError(
                    f"mcp_servers['{name}']: url を指定する場合 type は 'http' または 'sse' を明示してください"
                )
            if stype in ("http", "sse") and not has_url:
                raise ValueError(
                    f"mcp_servers['{name}']: type='{stype}' のときは url が必須です"
                )
            if stype == "stdio" and not has_cmd:
                raise ValueError(
                    f"mcp_servers['{name}']: type='stdio' のときは command が必須です"
                )
            if stype is None and not has_cmd and not has_url:
                # 空の dict (type も command も url も無い) は無効
                raise ValueError(
                    f"mcp_servers['{name}']: command (stdio) または url+type (http/sse) のいずれかが必要です"
                )
        return v

    @field_validator("plugins", mode="before")
    @classmethod
    def _validate_plugins(cls, v: object) -> list[str]:
        """各 plugin パスを expanduser し、存在と最小マニフェストを検証する。

        plugins は明示指定の道具立てなので、欠落は silent ignore せず config
        ロード時に ValueError で即座に気付かせる (system_prompt_files の任意
        ファイルとは扱いを変え、loud に失敗させる)。
        """
        if v is None:
            return []
        if not isinstance(v, list):
            raise ValueError(
                f"plugins は文字列リストで指定してください (受け取った型: {type(v).__name__})"
            )
        resolved: list[str] = []
        for raw in v:
            path = os.path.expanduser(raw)
            p = Path(path)
            if not p.is_dir():
                raise ValueError(
                    f"plugins: ディレクトリが存在しません: {raw} (展開後: {path})"
                )
            if not (p / ".claude-plugin" / "plugin.json").is_file():
                raise ValueError(
                    f"plugins['{raw}']: .claude-plugin/plugin.json が見つかりません "
                    f"(プラグイン束の最小構成が必要)"
                )
            resolved.append(path)
        return resolved

    @model_validator(mode="after")
    def _validate_thinking(self) -> "ModelPreset":
        if self.thinking == "enabled" and self.thinking_budget_tokens is None:
            raise ValueError(
                "thinking='enabled' のときは thinking_budget_tokens を指定してください"
            )
        return self

    @model_validator(mode="after")
    def _validate_cwd_allowed_roots(self) -> "ModelPreset":
        """allow_cwd_override=True のときは cwd_allowed_roots が必須かつ非空。
        各要素も非空（空文字列・空白のみは不可）。

        silent ignore を禁止し、配置ミスを loud に検知する (coding-preset の前例に倣う)。
        理由: worktree 指定予定の preset に roots 指定忘れ時に、任意ディレクトリ指定可能になる
        セキュリティ問題を防ぐため。また、空文字列要素は Path("").resolve() = cwd になり
        許可範囲が黙って広がるため、各要素も必ずチェック。
        """
        if self.allow_cwd_override:
            # リスト全体の非空チェック
            if self.cwd_allowed_roots is None or len(self.cwd_allowed_roots) == 0:
                raise ValueError(
                    "allow_cwd_override=True のときは cwd_allowed_roots に 1 つ以上のパスを指定してください。\n"
                    "例: cwd_allowed_roots: [~/harness-workspace, /tmp/worktrees]"
                )
            # 各要素の非空チェック (空文字列・空白のみはNG)
            for i, root in enumerate(self.cwd_allowed_roots):
                if not root or not root.strip():
                    raise ValueError(
                        f"cwd_allowed_roots[{i}] が空または空白のみです。"
                        f" 各要素は有効なパスでなければなりません。"
                    )
        return self

    @model_validator(mode="after")
    def _validate_isolation(self) -> "ModelPreset":
        """require_isolation preset は bare:false 時に setting_sources: [] を必須とする。

        setting_sources の None/省略は build_options で ['project'] にフォールバックし、
        未信頼 cwd の project スコープ設定 (CLAUDE.md / .claude/agents / project MCP) を
        読み込むため禁止。bare:true 下では --bare が自動検出を無効化するため対象外とする。
        """
        if self.require_isolation and not self.bare and self.setting_sources != []:
            raise ValueError(
                "require_isolation=True の preset は bare=false のとき setting_sources: [] を"
                " 明示してください。None/省略は project スコープ設定を読み込むため禁止です"
            )
        return self

    @model_validator(mode="after")
    def _validate_individual_skill_filter(self) -> "ModelPreset":
        """個別 Skill 選択と全 Skill 無効化の矛盾を保存前に拒否する。"""
        if self.skill_refs and self.skills == []:
            raise ValueError(
                "skill_refs と skills: [] は同時に指定できません。"
                "個別 Skill を使う場合は skills を null または有効な Skill 名リストにしてください"
            )
        return self


class SkillDefinition(BaseModel):
    """Model から個別に選択できる Claude Skill の定義。"""

    description: str = ""
    plugin: str
    skill: str
    # skills 非対応 provider (cursor / gemini / antigravity) へ前置する凝縮版の path。
    # 未指定なら SKILL.md 本文が使われる。SKILL.md は「条件が合ったら読む」体裁で
    # 書かれており frontmatter に trigger 条件を持つため、常時前置に向く短い版を
    # 別に用意したい skill だけがここを設定する。
    fallback_prompt: str | None = None

    @field_validator("fallback_prompt")
    @classmethod
    def _expand_fallback_prompt(cls, value: str | None) -> str | None:
        """PromptFileDefinition.path と同じ扱いに揃える (空白だけは弾く)。"""
        if value is None:
            return None
        if not value.strip():
            raise ValueError("fallback_prompt は空白だけにできません")
        return os.path.expanduser(value)

    def fallback_path(self) -> Path:
        """非対応 provider へ前置する本文の path を返す。"""
        if self.fallback_prompt:
            return Path(self.fallback_prompt).expanduser()
        return Path(self.plugin).expanduser() / "skills" / self.skill / "SKILL.md"

    @field_validator("plugin")
    @classmethod
    def _validate_plugin(cls, value: str) -> str:
        """Skill を含む plugin directory の存在と manifest を検証する。"""
        return ModelPreset._validate_plugins([value])[0]

    @field_validator("skill")
    @classmethod
    def _validate_skill(cls, value: str) -> str:
        """空白だけの Skill 名は実行時に意味を持たないため拒否する。"""
        if not value.strip():
            raise ValueError("skill は空白だけにできません")
        return value


class McpDefinition(BaseModel):
    """Model から個別に選択できる MCP server の定義。"""

    description: str = ""
    server: dict[str, object]

    @field_validator("server")
    @classmethod
    def _validate_server(cls, value: dict[str, object]) -> dict[str, object]:
        """inline MCP と同一のスキーマを適用する。"""
        return ModelPreset(mcp_servers={"resource": value}).mcp_servers["resource"]


class RuntimeModelDefinition(BaseModel):
    """Model から参照する provider / model と接続先の定義。"""

    provider: str
    model: str
    model_provider: str | dict | None = None
    anthropic_base_url: str | None = None
    anthropic_auth_token_env: str | None = None

    @field_validator("provider")
    @classmethod
    def _validate_provider(cls, value: str) -> str:
        """runtime adapter が実装済みの provider だけを受け付ける。"""
        supported = {"claude", "codex", "cursor", "gemini", "antigravity"}
        if value not in supported:
            raise ValueError(f"provider は次のいずれかで指定してください: {', '.join(sorted(supported))}")
        return value

    @field_validator("model")
    @classmethod
    def _validate_model(cls, value: str) -> str:
        """空の model ID は adapter 起動時まで遅延させず設定保存時に拒否する。"""
        if not value.strip():
            raise ValueError("model は空白だけにできません")
        return value

    @model_validator(mode="after")
    def _validate_provider_fields(self) -> "RuntimeModelDefinition":
        """provider 固有値を別 adapter が黙って無視する設定事故を拒否する。"""
        if self.provider != "codex" and self.model_provider is not None:
            raise ValueError("model_provider は provider='codex' の場合だけ指定できます")
        if self.provider != "claude" and (
            self.anthropic_base_url is not None or self.anthropic_auth_token_env is not None
        ):
            raise ValueError(
                "anthropic_base_url / anthropic_auth_token_env は provider='claude' の場合だけ指定できます"
            )
        return self


class PromptFileDefinition(BaseModel):
    """説明付きで再利用する system prompt file の定義。"""

    description: str = ""
    path: str

    @field_validator("path")
    @classmethod
    def _expand_path(cls, value: str) -> str:
        """保存時に home shorthand を実パスへ正規化する。"""
        if not value.strip():
            raise ValueError("path は空白だけにできません")
        return os.path.expanduser(value)


class HarnessSettings(BaseModel):
    """管理 UI から更新できる provider 認証・接続設定。"""

    cursor_api_key: str | None = None
    anthropic_auth_token: str | None = None
    anthropic_base_url: str | None = None


class HarnessConfig(BaseModel):
    """Model preset と再利用可能な個別リソースを保持する。"""

    defaults: ModelPreset = ModelPreset()
    models: dict[str, ModelPreset] = {}
    runtime_models: dict[str, RuntimeModelDefinition] = Field(default_factory=dict)
    skill_definitions: dict[str, SkillDefinition] = Field(default_factory=dict)
    agent_definitions: dict[str, AgentPreset] = Field(default_factory=dict)
    mcps: dict[str, McpDefinition] = Field(default_factory=dict)
    prompt_files: dict[str, PromptFileDefinition] = Field(default_factory=dict)
    settings: HarnessSettings = Field(default_factory=HarnessSettings)

    def resolve_setting(self, field: str, env_var: str) -> str | None:
        """Settings を優先し、未設定時だけ対応する環境変数へフォールバックする。"""
        value = getattr(self.settings, field)
        return value if value else os.environ.get(env_var) or None

    @model_validator(mode="after")
    def _validate_profile_references(self) -> "HarnessConfig":
        """全 preset の参照と request header template 契約を起動時に検証する。"""
        for preset_name, preset in {"defaults": self.defaults, **self.models}.items():
            if preset.runtime_ref is not None and preset.runtime_ref not in self.runtime_models:
                raise ValueError(
                    f"{preset_name}.runtime_ref: 不明な runtime model '{preset.runtime_ref}' です"
                )
            for resource_name in preset.skill_refs:
                if resource_name not in self.skill_definitions:
                    raise ValueError(f"{preset_name}.skill_refs: 不明な Skill '{resource_name}' です")
            for resource_name in preset.agent_refs:
                if resource_name not in self.agent_definitions:
                    raise ValueError(f"{preset_name}.agent_refs: 不明な agent '{resource_name}' です")
            for resource_name in preset.mcp_refs:
                if resource_name not in self.mcps:
                    raise ValueError(f"{preset_name}.mcp_refs: 不明な MCP '{resource_name}' です")
            for resource_name in preset.prompt_file_refs:
                if resource_name not in self.prompt_files:
                    raise ValueError(f"{preset_name}.prompt_file_refs: 不明な prompt file '{resource_name}' です")

            # 個別リソース / inline の優先順位を反映した後の MCP 設定を検査する。
            # 実行時にはここで見つかる template だけが request header を参照する。
            _, _, mcp_servers = self.resolve_resources(preset)
            declared_headers = {
                header_name.lower() for header_name in preset.required_request_headers
            }
            for server in mcp_servers.values():
                headers = server.get("headers")
                if not isinstance(headers, dict):
                    continue
                for value in headers.values():
                    if not isinstance(value, str):
                        continue
                    for header_name in _MCP_REQUEST_HEADER_TEMPLATE.findall(value):
                        if header_name.lower() not in declared_headers:
                            raise ValueError(
                                f"{preset_name}: MCP request header template "
                                f"'{{{{header:{header_name}}}}}' requires "
                                f"required_request_headers entry '{header_name}'"
                            )
        return self

    def preset_for(self, model: str) -> ModelPreset:
        """モデル名に対応する preset を返し、runtime model 参照を解決する。"""
        preset = self.models.get(model, self.defaults)
        if preset.runtime_ref is None:
            return preset

        definition = self.runtime_models.get(preset.runtime_ref)
        if definition is None:
            raise ValueError(f"不明な runtime model '{preset.runtime_ref}' です")

        for field in ("provider", "model"):
            preset_value = getattr(preset, field)
            definition_value = getattr(definition, field)
            if field in preset.model_fields_set and preset_value != definition_value:
                log.warning(
                    "preset.runtime_ref.override",
                    preset=model,
                    runtime_ref=preset.runtime_ref,
                    field=field,
                    preset_value=preset_value,
                    runtime_value=definition_value,
                )

        codex = dict(preset.codex)
        if definition.model_provider is not None and "model_provider" not in codex:
            codex["model_provider"] = definition.model_provider
        return preset.model_copy(
            update={
                "provider": definition.provider,
                "model": definition.model,
                "codex": codex,
                "anthropic_base_url": (
                    preset.anthropic_base_url
                    if preset.anthropic_base_url is not None
                    else definition.anthropic_base_url
                ),
                "anthropic_auth_token_env": (
                    preset.anthropic_auth_token_env
                    if preset.anthropic_auth_token_env is not None
                    else definition.anthropic_auth_token_env
                ),
            }
        )

    def resolve_resources(
        self, preset: ModelPreset
    ) -> tuple[list[str], list[str] | Literal["all"] | None, dict[str, dict]]:
        """個別リソース参照 (skill_refs/mcp_refs) を記載順で合成し、最後に inline 設定を適用する。"""
        plugins: list[str] = []
        skills: list[str] | Literal["all"] | None = None
        mcp_servers: dict[str, dict] = {}

        for resource_name in preset.skill_refs:
            resource = self.skill_definitions[resource_name]
            plugins.append(resource.plugin)
            if skills != "all":
                skills = [*(skills or []), resource.skill]
        for resource_name in preset.mcp_refs:
            mcp_servers[resource_name] = dict(self.mcps[resource_name].server)

        plugins.extend(preset.plugins)
        if preset.skills == "all" or preset.skills == []:
            skills = preset.skills
        elif preset.skills is not None:
            skills = [*(skills if isinstance(skills, list) else []), *preset.skills]
        mcp_servers.update(preset.mcp_servers)
        return plugins, skills, mcp_servers

    def resolve_prompt_files(self, preset: ModelPreset) -> list[str]:
        """個別 prompt file を選択順で解決する。"""
        return [self.prompt_files[name].path for name in preset.prompt_file_refs]

    def resolve_agents(self, preset: ModelPreset) -> dict[str, AgentPreset]:
        """agent_refs を記載順で合成し、最後に inline agents を適用する。

        参照名がそのまま subagent 名になる (mcp_refs と同じ流儀)。同名の inline 定義が
        あれば inline を優先し、位置は最初に現れた順を保つ。
        """
        agents = {name: self.agent_definitions[name] for name in preset.agent_refs}
        agents.update(preset.agents)
        return agents


def _migrate_legacy_system_prompt_files(data: dict) -> None:
    """旧 system_prompt_files を名前付き prompt file resource へ移行する。

    起動時には設定ファイルを書き換えず、admin UI から保存した時点で統一形式へ
    永続化する。既存のファイル注入順と重複指定を保つため、同じ path が同一
    preset 内で複数回現れる場合は別 resource を作成する。
    """
    import sys

    prompt_files = data.setdefault("prompt_files", {})
    if not isinstance(prompt_files, dict):
        return

    def _new_name(path: str) -> str:
        stem = Path(os.path.expanduser(path)).stem or "prompt"
        base = re.sub(r"[^a-zA-Z0-9_-]+", "-", stem).strip("-") or "prompt"
        name = f"legacy-{base}"
        suffix = 2
        while name in prompt_files:
            name = f"legacy-{base}-{suffix}"
            suffix += 1
        return name

    def _migrate_preset(preset: dict, scope: str) -> None:
        if "system_prompt_files" not in preset:
            return
        legacy_paths = preset.pop("system_prompt_files")
        if not isinstance(legacy_paths, list) or not all(isinstance(path, str) for path in legacy_paths):
            raise ValueError(f"{scope}.system_prompt_files は文字列リストで指定してください")
        refs = preset.setdefault("prompt_file_refs", [])
        if not isinstance(refs, list):
            raise ValueError(f"{scope}.prompt_file_refs は文字列リストで指定してください")
        for path in legacy_paths:
            name = _new_name(path)
            prompt_files[name] = {
                "description": "system_prompt_files から移行",
                "path": path,
            }
            refs.append(name)
        if legacy_paths:
            print(
                f"[config.migrate] {scope}.system_prompt_files を prompt_files / prompt_file_refs へ移行しました "
                "(元の yaml は未変更。admin UI で保存すると統一形式になります)",
                file=sys.stderr,
            )

    defaults = data.get("defaults")
    if isinstance(defaults, dict):
        _migrate_preset(defaults, "defaults")
    for name, preset in (data.get("models") or {}).items():
        if isinstance(preset, dict):
            _migrate_preset(preset, f"models '{name}'")


def _migrate_legacy_mcp_servers(data: dict) -> None:
    """yaml に保存された旧形式の MCP server エントリを ModelPreset の現行スキーマに合わせて補正する。

    旧形式: `url` のみで `type` が無いエントリ (Claude CLI 起動時に schema エラー)。
    補正:   `type: http` を補い、警告を stderr に出す。原ファイルは書き換えない (admin 保存時に上書きされる)。
    """
    import sys

    def _patch(presets: dict, scope: str) -> None:
        for preset_name, preset in (presets or {}).items():
            if not isinstance(preset, dict):
                continue
            servers = preset.get("mcp_servers")
            if not isinstance(servers, dict):
                continue
            for srv_name, srv in servers.items():
                if (
                    isinstance(srv, dict)
                    and "url" in srv
                    and "type" not in srv
                ):
                    srv["type"] = "http"
                    print(
                        f"[config.migrate] {scope} '{preset_name}'.mcp_servers['{srv_name}']: "
                        f"type:http を補完しました (元の yaml は未変更)",
                        file=sys.stderr,
                    )

    _patch({"defaults": data.get("defaults")}, "defaults")
    _patch(data.get("models") or {}, "models")


def _reject_legacy_profile_keys(data: dict) -> None:
    """撤去済みの skill_profiles / mcp_profiles キーが非空で残っていたら loud に失敗させる。

    旧「プロファイル束」機構は個別リソース (skill_definitions/skill_refs,
    mcps/mcp_refs) へ一本化済み。無言で無視すると、意図した Skill/MCP が
    注入されないまま起動してしまうため、非空のキーが残る config.yml は
    起動時に拒否し移行を促す。空 (未使用の名残) は害がないため許容する。
    """
    message = (
        "skill_profiles / mcp_profiles は廃止されました。"
        "admin UI の SKILLS / MCPS (個別リソース) に登録し、"
        "skill_refs / mcp_refs で参照してください。"
    )

    for key in ("skill_profiles", "mcp_profiles"):
        if data.get(key):
            raise ValueError(f"{key}: {message}")

    def _check(presets: dict, scope: str) -> None:
        for preset_name, preset in (presets or {}).items():
            if not isinstance(preset, dict):
                continue
            for key in ("skill_profiles", "mcp_profiles"):
                if preset.get(key):
                    raise ValueError(f"{scope} '{preset_name}'.{key}: {message}")

    if isinstance(data.get("defaults"), dict):
        _check({"defaults": data["defaults"]}, "defaults")
    _check(data.get("models") or {}, "models")


def _load_yaml_config() -> HarnessConfig:
    """HARNESS_CONFIG 環境変数 (デフォルト: config.yml) からロード。"""
    path = os.environ.get("HARNESS_CONFIG", "config.yml")
    if os.path.exists(path):
        with open(path) as f:
            data = yaml.safe_load(f) or {}
        _migrate_legacy_system_prompt_files(data)
        # 旧形式 (url-only) を type:http に migrate してから strict validation
        _migrate_legacy_mcp_servers(data)
        _reject_legacy_profile_keys(data)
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
    """HarnessConfig を config.yml に書き込み、in-memory を同期する。

    admin API 経由の更新 (model_copy + dict 代入) は ModelPreset 単体しか検証せず、
    渡された cfg が不変条件を破っている可能性がある。書き込み前にここで全体を
    model_validate し直し、不正な設定の永続化 (次回リロードでの起動失敗) を防ぐ関所とする。
    """
    global _config
    validated = HarnessConfig.model_validate(cfg.model_dump())
    path = os.environ.get("HARNESS_CONFIG", "config.yml")
    with open(path, "w", encoding="utf-8") as f:
        yaml.dump(validated.model_dump(), f, allow_unicode=True, default_flow_style=False)
    _config = validated


def resolve_prompt_texts(files: list[str]) -> list[str]:
    """prompt file 群の本文を読み込む。

    provider 非依存 (Claude の system prompt append / Codex の developer_instructions /
    Cursor・Antigravity の初回ターン前置で共用する)。存在しないファイルは黙ってスキップする
    (_build_system_prompt と同じ寛容さ — system_prompt_files 時代からの既存挙動を維持)。
    UTF-8 でなければ ValueError で loud に失敗させる。
    """
    texts: list[str] = []
    for path in files:
        p = Path(path)
        if p.exists():
            try:
                texts.append(p.read_text(encoding="utf-8"))
            except UnicodeDecodeError as e:
                raise ValueError(
                    f"prompt file '{p}' は UTF-8 でエンコードされていません: {e}"
                ) from e
    return texts


def strip_frontmatter(text: str) -> str:
    """先頭の YAML frontmatter を落とす。

    SKILL.md の frontmatter は description に "Triggers: ..." 等の読み込み条件を
    書く場所で、常時前置する本文としては誤解を招く (条件付き = 任意、と読まれうる)。
    区切りが閉じていなければ本文とみなしてそのまま返す。
    """
    if not text.startswith("---"):
        return text
    lines = text.splitlines(keepends=True)
    for index in range(1, len(lines)):
        if lines[index].rstrip() == "---":
            return "".join(lines[index + 1 :]).lstrip("\n")
    return text


def resolve_skill_fallback_texts(
    definitions: dict[str, SkillDefinition], skill_refs: list[str]
) -> list[tuple[str, str]]:
    """skills 非対応 provider へ前置する (skill 名, 本文) を記載順で返す。

    存在しない path は黙ってスキップする — prompt_file_refs と同じ寛容さに揃える。
    未解決ぶんは呼び出し側が warning へ出すため、不可視にはならない。
    ただし UTF-8 で読めない file は resolve_prompt_texts と同様 loud に落とす
    (path の綴り誤りと違い、encoding の誤りは黙って劣化させる価値が無い)。
    """
    resolved: list[tuple[str, str]] = []
    for name in skill_refs:
        definition = definitions.get(name)
        if definition is None:
            continue
        path = definition.fallback_path()
        if not path.is_file():
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeDecodeError as e:
            raise ValueError(
                f"skill '{name}' の fallback '{path}' は UTF-8 でエンコードされていません: {e}"
            ) from e
        except OSError:
            continue
        text = strip_frontmatter(text).strip()
        if text:
            resolved.append((name, text))
    return resolved


def _build_system_prompt(files: list[str]) -> SystemPromptPreset:
    """prompt file の内容を append した SystemPromptPreset を組み立てる。"""
    append_parts = resolve_prompt_texts(files)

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

    注記: OAuth トークン更新時のネットワーク I/O (urllib.request.urlopen, timeout=10)
    は同期実行のため、session.py の async get_or_resume_client() から呼ばれる際に
    イベントループをブロックする可能性がある。session.py の run_in_executor 退避により
    worker thread へ転送される。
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
    except Exception as e:
        # OAuth トークン更新失敗を warning ログで記録しつつ None を返す (フォールバック)
        log.warning("oauth.token_refresh_failed", error=str(e))
        return None


def _build_auth_env(preset: ModelPreset | None = None) -> dict[str, str]:
    """Claude サブプロセスへ渡す認証・エンドポイント環境変数を組み立てる。

    優先順位:
      1. preset が指定する環境変数の token
      2. Settings の anthropic_auth_token
      3. ANTHROPIC_AUTH_TOKEN / ANTHROPIC_API_KEY 環境変数
      4. ~/.claude/.credentials.json の OAuth トークン (自動 refresh 付き)

    preset または Settings に endpoint が設定されていれば、Claude SDK の契約に
    従って ANTHROPIC_BASE_URL としてサブプロセスへ転送する。host 環境変数は設定の
    入力に使わず、管理対象の設定を単一情報源にする。
    """
    # Claude Agent SDK は options.env にない host env も子 process へ継承するため、
    # deprecated な入力値をここで除去し、管理対象外 endpoint の混入を防ぐ。
    os.environ.pop("ANTHROPIC_BASE_URL", None)
    env: dict[str, str] = {}

    # エンドポイント上書き (例: プロキシ経由でデプロイする場合)
    base_url = (
        preset.anthropic_base_url
        if preset is not None and preset.anthropic_base_url is not None
        else _config.settings.anthropic_base_url
    )
    if base_url:
        env["ANTHROPIC_BASE_URL"] = base_url

    # 認証トークン: 外部設定 > credentials ファイル
    if preset is not None and preset.anthropic_auth_token_env is not None:
        token = os.environ.get(preset.anthropic_auth_token_env)
        if token is None:
            raise ValueError(
                f"anthropic_auth_token_env が参照する環境変数 "
                f"'{preset.anthropic_auth_token_env}' は未定義です"
            )
    else:
        token = (
            _config.resolve_setting("anthropic_auth_token", "ANTHROPIC_AUTH_TOKEN")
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


def _build_agents(agents: dict[str, AgentPreset]) -> dict[str, AgentDefinition] | None:
    """合成済みの subagent 設定を SDK の AgentDefinition へ変換する。

    参照と inline の合成は HarnessConfig.resolve_agents が済ませている前提で、
    ここは型変換だけを担う。
    """
    if not agents:
        return None
    return {
        name: AgentDefinition(
            description=agent.description,
            prompt=agent.prompt,
            tools=agent.tools,
            model=agent.model,
        )
        for name, agent in agents.items()
    }


def build_options(
    model: str = "harness-chat",
    cwd_override: str | None = None,
    request_headers: dict[str, str] | None = None,
) -> ClaudeAgentOptions:
    """モデル名に対応する ClaudeAgentOptions を返す。

    Args:
        model: preset キー (例: "harness-chat", "coding")。
        cwd_override: request body から渡された cwd。preset の allow_cwd_override=True の
            場合のみ有効。False の preset に渡すと ValueError (呼び出し元の検証漏れを loud
            に失敗させる belt-and-suspenders。silent ignore 禁止)。
    """
    from .session_store import get_default_store

    p = _config.preset_for(model)
    if p.provider != "claude":
        raise ValueError(
            f"preset '{model}' は provider='{p.provider}' のため ClaudeAgentOptions を生成できません"
        )

    # cwd_override gate: allow_cwd_override=False の preset への誤送信を検知する
    if cwd_override is not None and not p.allow_cwd_override:
        raise ValueError(
            f"preset '{model}' は allow_cwd_override=False のため cwd の上書きを許可していません"
        )

    # cwd: cwd_override を expanduser して優先、なければ preset の cwd (既にバリデータ済み)
    effective_cwd = os.path.expanduser(cwd_override) if cwd_override is not None else p.cwd

    # setting_sources: None の場合は ["project"] にフォールバック (既存挙動を一切変えない)
    effective_sources = p.setting_sources if p.setting_sources is not None else ["project"]

    extra: dict[str, str | None] = {}
    if p.bare:
        extra["bare"] = None  # --bare: CLAUDE.md/MCP/skills/agents/commands の自動検出を無効化
    # 認証・エンドポイント env (ANTHROPIC_BASE_URL / token) は bare の有無に依らず常に注入する。
    # 以前は if p.bare の内側にあり、taskhub の bare:false 移行で ANTHROPIC_BASE_URL と
    # 認証トークンが欠落する想定外バグを生んでいた。bare は設定自動検出のフラグであり、
    # サブプロセスの認証注入とは独立した関心事なので分離する。
    env = _build_auth_env(p)
    plugins, skills, mcp_servers = _config.resolve_resources(p)
    mcp_servers = _inject_mcp_request_headers(mcp_servers, request_headers or {})
    # tools: None は従来通り preset 全体、リスト (空含む) は built-in tools の allowlist として
    # そのまま SDK へ渡す。SDK の ClaudeAgentOptions.tools は built-in tool 専用スコープであり、
    # MCP サーバー由来のツールには影響しない (mcp_servers 設定のみで制御される)。
    effective_tools: list[str] | ToolsPreset = (
        ToolsPreset(type="preset", preset="claude_code") if p.tools is None else p.tools
    )
    return ClaudeAgentOptions(
        tools=effective_tools,
        setting_sources=effective_sources,
        model=p.model,
        cwd=effective_cwd,
        permission_mode=p.permission_mode,
        disallowed_tools=p.deny,
        system_prompt=_build_system_prompt(_config.resolve_prompt_files(p)),
        extra_args=extra,
        env=env,
        mcp_servers=mcp_servers,
        # plugins: 束を --plugin-dir で読み込む。setting_sources とは独立に効くため
        # bare:true / setting_sources=["project"] のままでも skill が読まれる。
        plugins=[{"type": "local", "path": pth} for pth in plugins],
        skills=skills,
        agents=_build_agents(_config.resolve_agents(p)),
        thinking=_build_thinking(p),
        effort=p.effort,  # SDK 0.2.82+ で EffortLevel に xhigh が正式追加された
        session_store=get_default_store(),  # DB 未設定時は None で従来動作
    )


def _inject_mcp_request_headers(
    mcp_servers: dict[str, dict], request_headers: dict[str, str],
) -> dict[str, dict]:
    """MCP 設定中の request header テンプレートを接続時にだけ解決する。

    `{{header:x-pm-mcp-token}}` のような完全一致テンプレートを HTTP request header
    の値で置換する。認証情報を YAML やログへ残さないため、ここでのみ扱う。
    """
    import copy
    resolved = copy.deepcopy(mcp_servers)
    normalized_headers = {key.lower(): value for key, value in request_headers.items()}

    def replace(value: object) -> object:
        if not isinstance(value, str):
            return value

        def lookup(match: re.Match[str]) -> str:
            header_name = match.group(1).lower()
            header_value = normalized_headers.get(header_name)
            if not header_value:
                raise ValueError(f"必須 request header がありません: {match.group(1)}")
            return header_value

        return _MCP_REQUEST_HEADER_TEMPLATE.sub(lookup, value)

    for server in resolved.values():
        headers = server.get("headers")
        if isinstance(headers, dict):
            server["headers"] = {key: replace(value) for key, value in headers.items()}
    return resolved
