"""Codex provider adapter。

公式 Python SDK `openai-codex` (app-server JSON-RPC) をクライアントとして使う。
`codex exec --json` の subprocess spawn + JSONL 手動パースだった旧実装と異なり、
型付き notification (pydantic model) をそのまま扱えるため、イベント形式の
バージョン差異を気にする必要がない。
"""

from __future__ import annotations

import asyncio
import json
import os
import re
import shutil
import tempfile
from collections.abc import AsyncIterator, Iterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from openai_codex import (
    ApprovalMode,
    AsyncCodex,
    CodexConfig,
    ImageInput,
    Sandbox,
    SkillInput,
    TextInput,
)
from openai_codex.generated.v2_all import (
    AgentMessageThreadItem,
    CommandExecutionThreadItem,
    DynamicToolCallThreadItem,
    McpToolCallThreadItem,
    TurnStatus,
)
from openai_codex.models import (
    AgentMessageDeltaNotification,
    ErrorNotification,
    ItemCompletedNotification,
    ItemStartedNotification,
    ThreadTokenUsageUpdatedNotification,
    TurnCompletedNotification,
    TurnStartedNotification,
)

from ..logging_setup import log
from .base import RuntimeEvent, RuntimePrompt, RuntimeResult, RuntimeTextInput
from .translation import RuntimeSkill, apply_common_timeout, translate_runtime_config

_DEFAULT_TIMEOUT_SECONDS = 600.0  # timeout 未指定時のデフォルト (turn がハングした場合の上限)

# codex CLI 時代のフラグで、app-server (SDK) には相当する概念が無いキー。
# silent ignore はせず debug ログだけ残す (cursor.py の _IGNORED_CLI_KEYS と同型)。
_IGNORED_CLI_KEYS = {"skip_git_repo_check", "ignore_user_config", "ignore_rules"}


def _codex_turn_input(prompt: RuntimePrompt, skills: tuple[RuntimeSkill, ...] = ()):
    """runtime 共通入力を Codex SDK の turn input へ変換する。"""
    if isinstance(prompt, str) and not skills:
        return prompt
    prompt_items = [TextInput(prompt)] if isinstance(prompt, str) else [
        TextInput(part.text)
        if isinstance(part, RuntimeTextInput)
        else ImageInput(part.url)
        for part in prompt
    ]
    return [
        *(SkillInput(name=skill.name, path=skill.path) for skill in skills),
        *prompt_items,
    ]


@dataclass(slots=True)
class CodexRuntimeSession:
    """codex app-server の 1 thread を harness の RuntimeSession として扱う。"""

    model: str | None
    cwd: str
    config: dict[str, Any] = field(default_factory=dict)
    session_id: str | None = None
    provider: str = "codex"
    # provider 非依存の prompt_file_refs から解決した本文。thread の
    # developer_instructions として注入する (Claude の system prompt append に相当)。
    instructions: str | None = None
    # provider 非依存の mcp_refs / mcp_servers から解決した harness 形式の設定。
    # _build_config_overrides() で mcp_servers.<name>.* の dotted key へ変換する。
    mcp_servers: dict[str, dict] = field(default_factory=dict)
    skills: tuple[RuntimeSkill, ...] = ()
    effort: str | None = None
    agents: dict[str, Any] = field(default_factory=dict)
    agent_models: dict[str, str] = field(default_factory=dict)
    # preset.codex_home を展開したもの。指定時は CODEX_HOME としてのみ渡す。
    codex_home: str | None = None
    _agent_role_dir: str | None = field(default=None, init=False, repr=False)
    _codex: Any = field(default=None, init=False, repr=False)  # AsyncCodex
    _thread: Any = field(default=None, init=False, repr=False)  # AsyncThread

    async def disconnect(self) -> None:
        """app-server subprocess を閉じ、参照を破棄する (孤児化防止)。"""
        try:
            if self._codex is not None:
                await self._codex.close()
        finally:
            self._codex = None
            self._thread = None
            if self._agent_role_dir is not None:
                shutil.rmtree(self._agent_role_dir, ignore_errors=True)
                self._agent_role_dir = None

    async def ask(self, prompt: RuntimePrompt) -> RuntimeResult:
        """stream() の最終結果を非ストリーミング呼び出しへ集約する (cursor.py の ask と同型)。"""
        chunks: list[str] = []
        result: RuntimeResult | None = None
        async for item in self.stream(prompt):
            if isinstance(item, RuntimeResult):
                result = item
            elif isinstance(item, str):
                chunks.append(item)
        assert result is not None
        return RuntimeResult("".join(chunks), result.usage, result.runtime_session_id, self.provider)

    async def stream(
        self, prompt: RuntimePrompt
    ) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        """codex app-server の型付き notification を OpenAI SSE 用のテキスト chunk に変換する。"""
        timeout = _resolve_timeout(self.config)
        full_text: list[str] = []
        # usage は thread 累積 (resume を跨いでも増え続けることを実測済み) のため、
        # turn 内の最初と最新の snapshot を控えて当 turn 分だけを差分で切り出す。
        first_usage: Any = None
        latest_usage: Any = None
        turn_completed = False
        last_error: str | None = None
        runtime_error_emitted = False
        completed = False
        try:
            async with asyncio.timeout(timeout) as timeout_cm:
                # thread の確立 (resume/start) と turn 開始も idle timeout の対象にする。
                # app-server がここでハングした場合も無期限待ちにしないため
                # (旧 CLI 実装では subprocess 生成自体も timeout 内だった)。
                thread = await self._ensure_thread()
                handle = await thread.turn(
                    _codex_turn_input(prompt, self.skills),
                    effort=self.effort,
                )
                async for notification in handle.stream():
                    # notification を受信するたびに idle timeout の期限を延長する。
                    # 壁時計のハードキャップだと健全な長時間ストリームまで殺して
                    # しまうため、「最後の出力から timeout 秒」の意味論にしている。
                    timeout_cm.reschedule(asyncio.get_running_loop().time() + timeout)
                    payload = notification.payload
                    if isinstance(payload, TurnStartedNotification):
                        if payload.turn.id != handle.id:
                            continue
                        yield RuntimeEvent(
                            kind="turn",
                            summary="Assistant turn 1",
                            payload={"turn": 1},
                        )
                    elif isinstance(payload, AgentMessageDeltaNotification):
                        if payload.turn_id != handle.id:
                            continue  # 別 turn の delta (resume 直後の残留通知等) は無視する
                        full_text.append(payload.delta)
                        yield payload.delta
                    elif isinstance(payload, (ItemStartedNotification, ItemCompletedNotification)):
                        if payload.turn_id != handle.id:
                            continue
                        event = _runtime_event_from_item_notification(payload)
                        if event is not None:
                            yield event
                    elif isinstance(payload, ThreadTokenUsageUpdatedNotification):
                        if payload.turn_id == handle.id:
                            if first_usage is None:
                                first_usage = payload.token_usage
                            latest_usage = payload.token_usage
                    elif isinstance(payload, ErrorNotification):
                        if payload.will_retry:
                            log.warning("codex.turn.retry", error=payload.error.message)
                            continue
                        # will_retry=False の場合は後続で turn.failed の
                        # TurnCompletedNotification が届く想定 (実測) だが、それが
                        # 届かず stream が切れるケースに備えてメッセージを控えておく。
                        last_error = payload.error.message
                        runtime_error_emitted = True
                        yield _error_event(last_error)
                    elif isinstance(payload, TurnCompletedNotification):
                        turn = payload.turn
                        if turn.status != TurnStatus.completed:
                            # failed だけでなく interrupted 等も沈黙成功させない。
                            # 途中までの text を正常応答として返すと、クライアントは
                            # 切り詰めに気付けないため (SDK の TurnResult.status 相当)。
                            error = turn.error
                            detail = (
                                _format_turn_error(error.message) if error and error.message
                                else f"codex turn が {turn.status.value} で終了しました"
                            )
                            if not runtime_error_emitted:
                                runtime_error_emitted = True
                                yield _error_event(detail)
                            raise RuntimeError(detail)
                        turn_completed = True
                        break
                if not turn_completed:
                    # SDK 自身の collector (_run.py) も同じ状況を例外にしている
                    # ("turn completed event not received")。TurnCompleted 無しで
                    # stream が尽きるケースを沈黙成功させない。
                    raise RuntimeError(last_error or "codex turn が完了通知なしに終了しました")
            completed = True
        except TimeoutError:
            detail = f"{self.provider} が {timeout:g} 秒間出力を返しませんでした (idle timeout)"
            if not runtime_error_emitted:
                yield _error_event(detail)
            raise RuntimeError(detail) from None
        except Exception as exc:
            if not runtime_error_emitted:
                yield _error_event(str(exc))
            raise
        finally:
            # timeout / 例外 / generator 中断 (GeneratorExit) のどの経路でも
            # app-server subprocess を孤児化させない。正常終了時のみ client を
            # 維持して次 turn (同一 thread) で再利用する。
            if not completed:
                await self.disconnect()

        self.session_id = self._thread.id
        yield RuntimeResult(
            text="".join(full_text),
            usage=_per_turn_usage(first_usage, latest_usage),
            runtime_session_id=self.session_id,
            provider=self.provider,
        )

    async def _ensure_thread(self) -> Any:
        """client (AsyncCodex) と thread を lazy 生成し、2 回目以降は再利用する。"""
        if self._thread is not None:
            return self._thread
        try:
            if self._codex is None:
                self._codex = AsyncCodex(
                    CodexConfig(
                        codex_bin=_resolve_codex_bin(self.config),
                        cwd=self.cwd,
                        config_overrides=self._build_config_overrides(),
                        env={"CODEX_HOME": self.codex_home} if self.codex_home else None,
                    )
                )
            sandbox = _map_sandbox(self.config.get("sandbox"), self.config)
            approval_mode = _map_approval_mode(self.config)
            if self.session_id:
                self._thread = await self._codex.thread_resume(
                    self.session_id,
                    cwd=self.cwd,
                    developer_instructions=self.instructions,
                    sandbox=sandbox,
                    approval_mode=approval_mode,
                )
            else:
                self._thread = await self._codex.thread_start(
                    model=self.model,
                    cwd=self.cwd,
                    developer_instructions=self.instructions,
                    sandbox=sandbox,
                    approval_mode=approval_mode,
                )
        except Exception:
            # thread_start/resume 失敗時に app-server subprocess を孤児化させない
            # (cursor.py _ensure_agent と同型)。
            await self.disconnect()
            raise
        # turn 前に失敗しても resume できるよう、thread 確立の時点で session_id を確定する。
        self.session_id = self._thread.id
        return self._thread

    def _build_config_overrides(self) -> tuple[str, ...]:
        """CodexConfig.config_overrides ('key=value' 文字列群) を組み立てる。

        CLI 時代の --config passthrough と等価の意味論を保つため、値は
        _tomlish_value で TOML 値表現へ変換する (mcp entries は既に変換済み)。
        """
        overrides: list[str] = []
        config_dict = self.config.get("config")
        if isinstance(config_dict, dict):
            for key, value in config_dict.items():
                overrides.extend(_dotted_config_entries(key, value))

        profile = self.config.get("profile")
        if isinstance(profile, str) and profile:
            overrides.append(f"profile={_tomlish_value(profile)}")

        for name, server in self.mcp_servers.items():
            for key, value in _codex_mcp_config_entries(name, server):
                overrides.append(f"{key}={value}")

        overrides.extend(_model_provider_overrides(self.config))
        overrides.extend(self._agent_config_overrides())

        return tuple(overrides)

    def _agent_config_overrides(self) -> list[str]:
        """共通 agent 定義を Codex の role file + config override へ変換する。"""
        if not self.agents:
            return []
        if self._agent_role_dir is None:
            self._agent_role_dir = tempfile.mkdtemp(prefix="ahs-codex-agents-")

        overrides: list[str] = []
        for name, agent in self.agents.items():
            if not _PROVIDER_ID_PATTERN.match(name):
                raise ValueError(
                    f"codex agent 名 {name!r} は英数字 / '_' / '-' で指定してください"
                )
            role_file = Path(self._agent_role_dir) / f"{name}.toml"
            sandbox_mode = _codex_agent_sandbox(agent.tools)
            role_file.write_text(
                _codex_agent_role_toml(
                    name,
                    agent.prompt,
                    model=self.agent_models.get(name),
                    sandbox_mode=sandbox_mode,
                ),
                encoding="utf-8",
            )
            overrides.extend(
                [
                    f"agents.{name}.description={_tomlish_value(agent.description)}",
                    f"agents.{name}.config_file={_tomlish_value(str(role_file))}",
                ]
            )
            if agent.tools and sandbox_mode is None:
                log.warning(
                    "codex.agent.tools_unsupported",
                    agent=name,
                    tools=agent.tools,
                )
            if agent.model != "inherit" and name not in self.agent_models:
                log.warning(
                    "codex.agent.model_alias_unsupported",
                    agent=name,
                    model=agent.model,
                )
        return overrides


def build_codex_session(
    preset,
    cwd_override: str | None,
    session_id: str | None,
    request_headers: dict[str, str] | None = None,
) -> CodexRuntimeSession:
    """ModelPreset から CodexRuntimeSession を構築する。

    provider 非依存設定を中間表現へ解決し、Codex SDK の native 機能へ変換する。
    """
    from ..config import get_config  # 循環 import 回避のため関数内 import

    cwd = os.path.expanduser(cwd_override) if cwd_override is not None else preset.cwd
    cfg = get_config()
    translated = translate_runtime_config(cfg, preset, request_headers)
    if translated.plugin_paths:
        log.warning(
            "codex.plugin_partially_translated",
            plugins=list(translated.plugin_paths),
            translated="skills only",
        )
    if translated.unsupported_fields:
        log.warning(
            "codex.common_settings_unsupported",
            fields=list(translated.unsupported_fields),
        )
    codex_config = apply_common_timeout(dict(preset.codex or {}), translated.timeout_seconds)
    codex_config, mcp_servers = _translate_codex_common_settings(
        preset, codex_config, translated.mcp_servers
    )
    for key in _IGNORED_CLI_KEYS & set(codex_config.keys()):
        log.debug("codex.cli_config.ignored", key=key)
    return CodexRuntimeSession(
        model=preset.model,
        cwd=str(Path(cwd).expanduser()),
        config=codex_config,
        session_id=session_id or None,
        instructions=translated.instructions,
        mcp_servers=mcp_servers,
        skills=translated.skills,
        effort=translated.effort,
        agents=translated.agents,
        agent_models=_resolve_codex_agent_models(cfg, translated.agents),
        codex_home=(
            str(Path(preset.codex_home).expanduser()) if preset.codex_home else None
        ),
    )


def _resolve_timeout(config: dict[str, Any]) -> float:
    """config の timeout (秒) を取得する。未指定/不正な型は default にフォールバックする。"""
    timeout = config.get("timeout")
    if isinstance(timeout, (int, float)) and timeout > 0:
        return float(timeout)
    return _DEFAULT_TIMEOUT_SECONDS


def _format_turn_error(message: str) -> str:
    """custom endpoint の既知の protocol 不整合を実行可能な説明へ変換する。"""
    if "Unknown parameter: 'text'" in message:
        return (
            "codex custom Responses API endpoint が `text` parameter に未対応です。"
            " endpoint 側で current Responses API の `text` field を受理または除去してください"
        )
    return message


def _resolve_codex_bin(config: dict[str, Any]) -> str | None:
    """明示指定がなければ SDK と同じ version の同梱 codex を使う。

    stable SDK は互換 runtime を依存関係として固定している。PATH 上の別 version を
    自動選択すると SDK / app-server protocol のずれを再導入するため、特定のローカル
    binary を意図して試す場合にだけ `codex_bin` を指定する。
    """
    codex_bin = config.get("codex_bin")
    if isinstance(codex_bin, str) and codex_bin:
        return os.path.expanduser(codex_bin)
    return None


def _map_sandbox(value: str | None, config: dict[str, Any]) -> Sandbox | None:
    """CLI 語彙の sandbox 文字列を SDK の Sandbox enum へ変換する。

    dangerously_bypass_approvals_and_sandbox が truthy な場合は sandbox 指定より
    優先して full_access を返す (--dangerously-bypass-approvals-and-sandbox の
    意味論を近似)。不正な値は silent ignore せず ValueError にする (既存方針)。
    """
    if config.get("dangerously_bypass_approvals_and_sandbox"):
        return Sandbox.full_access
    if value is None:
        return None
    if value == "read-only":
        return Sandbox.read_only
    if value == "workspace-write":
        return Sandbox.workspace_write
    if value in ("danger-full-access", "full-access"):
        return Sandbox.full_access
    raise ValueError(f"codex provider は sandbox={value!r} に対応していません")


def _map_approval_mode(config: dict[str, Any]) -> ApprovalMode:
    """escalation (sandbox 外実行) 承認の扱いを決める。

    SDK 既定の auto_review は escalation を LLM reviewer + 自動承認 handler に
    委ねるため、preset の sandbox 境界が実質的に破れる。旧 `codex exec` は
    approval を一切尋ねない (= escalation 拒否) 非対話動作だったので、
    deny_all (AskForApproval never 相当) を既定にして意味論を維持する。
    """
    value = config.get("approval_mode")
    if value is None:
        return ApprovalMode.deny_all
    if value == "deny_all":
        return ApprovalMode.deny_all
    if value == "auto_review":
        return ApprovalMode.auto_review
    raise ValueError(
        f"codex provider は approval_mode={value!r} に対応していません (対応: deny_all, auto_review)"
    )


# route 層 (chat.py `_extract_tokens`) が読む usage dict のキー。
_USAGE_KEYS = (
    "input_tokens",
    "cached_input_tokens",
    "output_tokens",
    "reasoning_output_tokens",
    "total_tokens",
)


def _per_turn_usage(first: Any, latest: Any) -> dict[str, int] | None:
    """thread 累積の ThreadTokenUsage snapshot 群から当 turn 分の usage を切り出す。

    `total` は thread 全体の累積で、resume を跨いでも増え続けることを実機確認済み。
    そのまま返すと 2 turn 目以降の会話で累積値を毎リクエスト報告してしまい、
    interactions の token 集計が二重三重に膨らむ。turn 内の最初の snapshot が
    「累積 + 当 turn 1 回目の request (= first.last)」である性質を使い、
    latest.total - first.total + first.last で当 turn の全 request 合計を得る。
    (snapshot が 1 回だけの turn では first.last がそのまま当 turn 分になる)
    """
    if latest is None or first is None:
        return None
    return {
        key: getattr(latest.total, key) - getattr(first.total, key) + getattr(first.last, key)
        for key in _USAGE_KEYS
    }


def _tomlish_value(value: Any) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return str(value)
    return json.dumps(value, ensure_ascii=False)


def _codex_agent_role_toml(
    name: str,
    prompt: str,
    *,
    model: str | None = None,
    sandbox_mode: str | None = None,
) -> str:
    """Codex agent role file を安全な TOML 文字列として組み立てる。"""
    lines = (
        f"name = {_tomlish_value(name)}\n"
        f"developer_instructions = {_tomlish_value(prompt)}\n"
    )
    if model is not None:
        lines += f"model = {_tomlish_value(model)}\n"
    if sandbox_mode is not None:
        lines += f"sandbox_mode = {_tomlish_value(sandbox_mode)}\n"
    return lines


_READ_ONLY_AGENT_TOOLS = frozenset({"Read", "Grep", "Glob", "WebFetch", "WebSearch"})


def _codex_agent_sandbox(tools: list[str] | None) -> str | None:
    """共通 tool allowlist が読取専用なら Codex の filesystem 境界で強制する。"""
    if tools is not None and set(tools) <= _READ_ONLY_AGENT_TOOLS:
        return "read-only"
    return None


_CODEX_AGENT_RUNTIME_REFS = {
    "haiku": "codex-luna",
    "sonnet": "codex-terra",
    "opus": "codex-sol",
}


def _resolve_codex_agent_models(config: Any, agents: dict[str, Any]) -> dict[str, str]:
    """provider 共通の agent tier を Codex runtime model 定義へ解決する。"""
    resolved: dict[str, str] = {}
    for name, agent in agents.items():
        if agent.model == "inherit":
            continue
        runtime_ref = _CODEX_AGENT_RUNTIME_REFS[agent.model]
        definition = config.runtime_models.get(runtime_ref)
        if definition is not None and definition.provider == "codex":
            resolved[name] = definition.model
    return resolved


_MCP_DENY_PATTERN = re.compile(r"^mcp__(?P<server>.+?)__(?P<tool>.+)$")


def _translate_codex_common_settings(
    preset: Any,
    codex_config: dict[str, Any],
    mcp_servers: dict[str, dict],
) -> tuple[dict[str, Any], dict[str, dict]]:
    """共通 preset の隔離・MCP deny を Codex native 設定へ変換する。"""
    resolved_config = dict(codex_config)
    config_table = dict(resolved_config.get("config") or {})
    if preset.bare or preset.setting_sources == [] or preset.require_isolation:
        config_table["project_doc_max_bytes"] = 0
    if config_table:
        resolved_config["config"] = config_table

    resolved_mcp = {name: dict(server) for name, server in mcp_servers.items()}
    for denied in preset.deny:
        match = _MCP_DENY_PATTERN.match(denied)
        if match is None:
            continue
        server = resolved_mcp.get(match.group("server"))
        if server is None:
            continue
        disabled = list(server.get("disabled_tools") or [])
        tool = match.group("tool")
        if tool not in disabled:
            disabled.append(tool)
        server["disabled_tools"] = disabled
    return resolved_config, resolved_mcp


def _runtime_event_from_item_notification(
    notification: ItemStartedNotification | ItemCompletedNotification,
) -> RuntimeEvent | None:
    """Codex item lifecycle を provider 共通 event へ変換する。"""
    item = notification.item.root
    if isinstance(item, AgentMessageThreadItem):
        if not isinstance(notification, ItemCompletedNotification):
            return None
        return RuntimeEvent(
            kind="text",
            summary=_summarize(item.text),
            payload={"text": _truncate(item.text)},
        )

    kind = "tool_use" if isinstance(notification, ItemStartedNotification) else "tool_result"
    if isinstance(item, CommandExecutionThreadItem):
        return _tool_event(
            kind,
            tool_name="Bash",
            tool_use_id=item.id,
            input_value={"command": item.command},
            output_value=getattr(item, "aggregated_output", None) or "",
            is_error=_item_is_error(item),
            summary=item.command,
        )
    if isinstance(item, McpToolCallThreadItem):
        return RuntimeEvent(
            **_tool_event_args(
                kind,
                tool_name=f"mcp__{item.server}__{item.tool}",
                tool_use_id=item.id,
                input_value=item.arguments,
                output_value=_first_non_none(getattr(item, "result", None), getattr(item, "error", None)),
                is_error=_item_is_error(item),
                summary=_compact_json(item.arguments),
            )
        )
    if isinstance(item, DynamicToolCallThreadItem):
        tool_name = f"{item.namespace}__{item.tool}" if item.namespace else item.tool
        return _tool_event(
            kind,
            tool_name=tool_name,
            tool_use_id=item.id,
            input_value=item.arguments,
            output_value=getattr(item, "content_items", None),
            is_error=_item_is_error(item),
            summary=_compact_json(item.arguments),
        )
    return None


def _compact_json(value: Any) -> str:
    """tool 引数を timeline 向けの短い 1 行 JSON にする。"""
    if hasattr(value, "model_dump"):
        value = value.model_dump(by_alias=True, exclude_none=True, warnings=False)
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), default=str)[:500]


def _truncate(value: str) -> str:
    """イベントへ保存する文字列を上限内へ切り詰める。"""
    return value[:500]


def _summarize(value: str) -> str:
    """改行を空白へ畳み、人間可読の 1 行要約を作る。"""
    return _truncate(" ".join(value.split()))


def _error_event(detail: str) -> RuntimeEvent:
    """Claude と同じ error payload を持つ runtime event を作る。"""
    return RuntimeEvent(kind="error", summary=_summarize(detail), payload={"error": _truncate(detail)})


def _item_is_error(item: Any) -> bool:
    """Codex item の失敗 status を provider 共通の bool へ正規化する。"""
    status = getattr(item, "status", "")
    status_value = getattr(status, "value", status)
    exit_code = getattr(item, "exit_code", None)
    return (
        status_value in {"failed", "declined", "error"}
        or getattr(item, "error", None) is not None
        or getattr(item, "success", None) is False
        or (isinstance(exit_code, int) and exit_code != 0)
    )


def _first_non_none(*values: Any) -> Any:
    """空の dict や文字列を保持したまま最初の非 None 値を返す。"""
    return next((value for value in values if value is not None), None)


def _tool_event(
    kind: str,
    *,
    tool_name: str,
    tool_use_id: str,
    input_value: Any,
    output_value: Any,
    is_error: bool,
    summary: str,
) -> RuntimeEvent:
    """Claude と共通の tool event payload を組み立てる。"""
    return RuntimeEvent(**_tool_event_args(
        kind,
        tool_name=tool_name,
        tool_use_id=tool_use_id,
        input_value=input_value,
        output_value=output_value,
        is_error=is_error,
        summary=summary,
    ))


def _tool_event_args(
    kind: str,
    *,
    tool_name: str,
    tool_use_id: str,
    input_value: Any,
    output_value: Any,
    is_error: bool,
    summary: str,
) -> dict[str, Any]:
    """開始・完了で異なる Claude 互換 tool payload を返す。"""
    if kind == "tool_use":
        return {
            "kind": kind,
            "tool_name": tool_name,
            "summary": _summarize(summary),
            "payload": {"tool_use_id": tool_use_id, "input": _compact_json(input_value)},
        }
    output = output_value if isinstance(output_value, str) else _compact_json(output_value)
    status = "error" if is_error else "ok"
    return {
        "kind": kind,
        "tool_name": tool_name,
        "summary": _summarize(f"{status}: {output}"),
        "payload": {
            "tool_use_id": tool_use_id,
            "is_error": is_error,
            "output": _truncate(output),
        },
    }


def _dotted_config_entries(prefix: str, value: Any) -> list[str]:
    """1 つの config 値を `key=value` (TOML overrides) の entry 群へ変換する。

    dict は TOML の inline table として表現できない (json.dumps の `{"a": "b"}`
    は不正な TOML 値) ため、必ず `f"{prefix}.{key}..."` の dotted key へ再帰展開する。
    dict でなければ 1 entry ("{prefix}={_tomlish_value(value)}") を返す。
    """
    if isinstance(value, dict):
        entries: list[str] = []
        for key, child in value.items():
            entries.extend(_dotted_config_entries(f"{prefix}.{key}", child))
        return entries
    return [f"{prefix}={_tomlish_value(value)}"]


# provider id は TOML の dotted key として素通しするため、ドット注入等で意図しない
# key を作られないよう英数字/'_'/'-' のみに限定する。
_PROVIDER_ID_PATTERN = re.compile(r"^[A-Za-z0-9_-]+$")

# codex stable 0.144.4 で廃止された wire_api 値。エラー文言は本家の廃止告知
# (https://github.com/openai/codex/discussions/7782) に合わせ、代替を明示する。
_UNSUPPORTED_WIRE_API = "chat"


def _model_provider_overrides(config: dict[str, Any]) -> list[str]:
    """preset config の `model_provider` を config_overrides の entry 群へ展開する。

    codex は `model_providers.<id>.*` (base_url 等) + `model_provider = "<id>"` で
    任意の Responses API endpoint を指せる (実機検証済み)。str は config.toml 側で
    定義済みの provider を id で選ぶだけ、dict はその場で custom provider を定義する。
    """
    value = config.get("model_provider")
    if value is None:
        return []
    if isinstance(value, str):
        if not value:
            raise ValueError("codex provider の model_provider (str) は空にできません")
        return [f"model_provider={_tomlish_value(value)}"]
    if not isinstance(value, dict):
        raise TypeError(
            f"codex provider は model_provider={value!r} に対応していません (対応: str, dict)"
        )

    remaining = dict(value)
    provider_id = remaining.pop("id", "custom")
    if not isinstance(provider_id, str) or not _PROVIDER_ID_PATTERN.match(provider_id):
        raise ValueError(
            f"codex provider は model_provider.id={provider_id!r} に対応していません"
            " (使用可能文字: 英数字 / '_' / '-')"
        )
    base_url = remaining.pop("base_url", None)
    if not isinstance(base_url, str) or not base_url:
        raise ValueError(
            "codex provider の model_provider (dict) には base_url が必須です"
            " (組み込み provider を選ぶだけなら文字列で id を指定してください)"
        )
    wire_api = remaining.pop("wire_api", "responses")
    if wire_api == _UNSUPPORTED_WIRE_API:
        raise ValueError(
            'codex stable (0.144.4~) では wire_api = "chat" は廃止されました。'
            ' wire_api = "responses" を指定してください'
            " (参照: https://github.com/openai/codex/discussions/7782)"
        )
    name = remaining.pop("name", provider_id)
    env_key = remaining.pop("env_key", None)

    prefix = f"model_providers.{provider_id}"
    entries = [
        f"{prefix}.name={_tomlish_value(name)}",
        f"{prefix}.base_url={_tomlish_value(base_url)}",
        f"{prefix}.wire_api={_tomlish_value(wire_api)}",
    ]
    if isinstance(env_key, str) and env_key:
        entries.append(f"{prefix}.env_key={_tomlish_value(env_key)}")
    for key, child in remaining.items():
        entries.extend(_dotted_config_entries(f"{prefix}.{key}", child))
    entries.append(f"model_provider={_tomlish_value(provider_id)}")
    return entries


# Claude 専用の request header 注入テンプレート。codex には解決手段が無いため、
# silent ignore せず ValueError で気付かせる (config.py の同名マーカーと同じ構文)。
_HEADER_TEMPLATE_MARKER = "{{header:"


def _codex_mcp_config_entries(name: str, server: dict[str, Any]) -> list[tuple[str, str]]:
    """harness 形式の 1 MCP server 設定を `mcp_servers.<name>.*` の dotted key/value
    群に変換する (CodexConfig.config_overrides の `f"{key}={value}"` として使う)。

    stdio (command/args/env/cwd) と http (url/headers) のみ対応。sse や未知の type は
    codex 側に相当する起動フラグが無いため、silent ignore せず ValueError にする。
    """
    for value in _iter_string_values(server):
        if _HEADER_TEMPLATE_MARKER in value:
            raise ValueError(
                f"mcp_servers['{name}']: codex provider は request header 注入 "
                "({{header:...}}) に未対応です"
            )

    prefix = f"mcp_servers.{name}"
    stype = server.get("type") or ("stdio" if "command" in server else None)
    entries: list[tuple[str, str]] = []

    if stype == "stdio":
        command = server.get("command")
        if isinstance(command, str) and command:
            entries.append((f"{prefix}.command", _tomlish_value(command)))
        args = server.get("args")
        if isinstance(args, list):
            entries.append((f"{prefix}.args", _tomlish_value(args)))
        env = server.get("env")
        if isinstance(env, dict):
            for key, value in env.items():
                entries.append((f"{prefix}.env.{key}", _tomlish_value(value)))
        cwd = server.get("cwd")
        if isinstance(cwd, str) and cwd:
            entries.append((f"{prefix}.cwd", _tomlish_value(cwd)))
    elif stype == "http":
        url = server.get("url")
        if isinstance(url, str) and url:
            entries.append((f"{prefix}.url", _tomlish_value(url)))
        headers = server.get("headers")
        if isinstance(headers, dict):
            for key, value in headers.items():
                entries.append((f"{prefix}.http_headers.{key}", _tomlish_value(value)))
    else:
        raise ValueError(
            f"codex provider は mcp_servers['{name}'].type={stype!r} に対応していません"
            " (対応: stdio, http)"
        )

    for key in (
        "enabled",
        "required",
        "startup_timeout_sec",
        "tool_timeout_sec",
        "enabled_tools",
        "disabled_tools",
        "default_tools_approval_mode",
    ):
        if key in server:
            entries.append((f"{prefix}.{key}", _tomlish_value(server[key])))

    return entries


def _iter_string_values(value: Any) -> Iterator[str]:
    """dict/list 内の文字列値を再帰的に列挙する ({{header:...}} 検出用)。"""
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for v in value.values():
            yield from _iter_string_values(v)
    elif isinstance(value, list):
        for v in value:
            yield from _iter_string_values(v)
