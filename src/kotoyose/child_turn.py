"""child が受け取った turn を、方針で狭めてから既存の runtime builder に渡す。

child は config.yml を持たない。host から来た alias と route と connection で
メモリ上の HarnessConfig を組み、`use_config` の間だけ builder に見せる。
login は `kotoyose-child run` を動かしている OS user の CLI login で、
connection の `config_dir` は child では置かない。
"""

from __future__ import annotations

import asyncio
import hashlib
import importlib
import json
import os
import signal
import subprocess
import tempfile
import time
from contextvars import ContextVar
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .child_identity import load_policy
from .config import SESSION_TTL_SECONDS, HarnessConfig, use_config
from .registry import registry
from .runtime.base import (
    RuntimeEvent,
    RuntimeImageInput,
    RuntimePrompt,
    RuntimeResult,
    RuntimeTextInput,
    RuntimeTurnError,
)

_TURN_PIDS: ContextVar[set[int] | None] = ContextVar("kotoyose_child_turn_pids", default=None)
_ORIGINAL_POPEN = subprocess.Popen
_POPEN_DEPTH = 0


class _TrackingPopen(_ORIGINAL_POPEN):
    """この turn task が起動したプロセスだけを覚える。テストプロセス自体は追わない。"""

    def __init__(self, *args: Any, **kwargs: Any) -> None:
        super().__init__(*args, **kwargs)
        pids = _TURN_PIDS.get()
        if pids is not None and self.pid:
            pids.add(self.pid)


def install_turn_popen() -> None:
    """turn の間だけ subprocess.Popen を追跡する。入れ子の start は数える。"""
    global _POPEN_DEPTH
    _POPEN_DEPTH += 1
    subprocess.Popen = _TrackingPopen


def uninstall_turn_popen() -> None:
    """追跡を外す。まだ turn が残っているときは外さない。"""
    global _POPEN_DEPTH
    _POPEN_DEPTH = max(0, _POPEN_DEPTH - 1)
    if _POPEN_DEPTH == 0 and subprocess.Popen is _TrackingPopen:
        subprocess.Popen = _ORIGINAL_POPEN


def kill_pid(pid: int) -> None:
    """プロセスグループを SIGKILL する。自分のグループとテストのグループは辿って個別に止める。"""
    try:
        pgid = os.getpgid(pid)
    except ProcessLookupError:
        return
    if pgid == pid and pgid != os.getpgrp():
        try:
            os.killpg(pgid, signal.SIGKILL)
        except ProcessLookupError:
            return
        return
    _kill_tree(pid)


def _kill_tree(pid: int) -> None:
    children: list[int] = []
    try:
        text = Path(f"/proc/{pid}/task/{pid}/children").read_text(encoding="utf-8")
        children = [int(item) for item in text.split()]
    except (OSError, ValueError):
        children = []
    for child in children:
        _kill_tree(child)
    try:
        os.kill(pid, signal.SIGKILL)
    except ProcessLookupError:
        return


def kill_pids(pids: set[int]) -> None:
    for pid in list(pids):
        kill_pid(pid)


class ChildTurnError(Exception):
    """方針で turn を始める前に止めた。runtime は作らない。"""


@dataclass
class _Warm:
    key: str
    fingerprint: str
    runtime: Any
    pids: set[int]
    temps: list[tempfile.TemporaryDirectory[str]] = field(default_factory=list)
    dirs: list[Path] = field(default_factory=list)
    touched: float = 0.0


@dataclass
class _LiveTurn:
    stream: int
    task: asyncio.Task
    pids: set[int]
    key: str | None


class ChildTurns:
    """1 本の mux の上の turn。リンクが切れたら実行中を止め、温めていた session も捨てる。"""

    def __init__(self, home: Path, send, received: list[dict]) -> None:
        self._home = Path(home)
        self._send = send
        self._received = received
        self._warm: dict[str, _Warm] = {}
        self._turns: dict[int, _LiveTurn] = {}
        self._pid_sets: list[set[int]] = []
        self._down = False
        self._started = False
        self._sweeper: asyncio.Task | None = None

    def start(self) -> None:
        """Popen の追跡と、idle TTL の掃除を始める。"""
        if self._started:
            return
        self._started = True
        install_turn_popen()
        self._sweeper = asyncio.create_task(self._sweep())

    def begin_shutdown(self) -> None:
        """リンク断と close の両方から呼ぶ。実行中のプロセスツリーを殺し、turn を取り消す。"""
        if self._down:
            return
        self._down = True
        for pids in self._pid_sets:
            kill_pids(pids)
        for warm in self._warm.values():
            kill_pids(warm.pids)
        for live in self._turns.values():
            live.task.cancel()
        if self._sweeper is not None:
            self._sweeper.cancel()

    async def finish(self) -> None:
        """turn の終了を待ち、温めていた runtime と一時ディレクトリを捨てる。"""
        self.begin_shutdown()
        tasks = [live.task for live in self._turns.values()]
        if self._sweeper is not None:
            tasks.append(self._sweeper)
        for task in tasks:
            try:
                await task
            except (asyncio.CancelledError, Exception):
                pass
        for key in list(self._warm):
            await self._drop(key)
        if self._started:
            uninstall_turn_popen()
            self._started = False

    def handle(self, frame) -> None:
        """turn / cancel / release を待たずに受ける。"""
        if frame.kind == "cancel":
            self._cancel(int(frame.stream))
            return
        if frame.kind == "release":
            self._cancel(int(frame.stream))
            key = frame.payload.get("conversation_key") if isinstance(frame.payload, dict) else None
            if isinstance(key, str):
                asyncio.create_task(self._drop(key))
            return
        if frame.kind != "turn" or self._down:
            return
        stream = int(frame.stream)
        payload = frame.payload if isinstance(frame.payload, dict) else {}
        pids: set[int] = set()
        self._pid_sets.append(pids)
        task = asyncio.create_task(self._handle_turn(stream, payload, pids))
        self._turns[stream] = _LiveTurn(stream, task, pids, _conversation_key(payload))

    def _cancel(self, stream: int) -> None:
        live = self._turns.get(stream)
        if live is None:
            return
        kill_pids(live.pids)
        live.task.cancel()

    async def _sweep(self) -> None:
        interval = min(60.0, float(SESSION_TTL_SECONDS))
        while not self._down:
            await asyncio.sleep(interval)
            if self._down:
                return
            cutoff = time.monotonic() - SESSION_TTL_SECONDS
            busy = {live.key for live in self._turns.values()}
            stale = [key for key, warm in self._warm.items() if warm.touched < cutoff and key not in busy]
            for key in stale:
                await self._drop(key)

    async def _handle_turn(self, stream: int, payload: dict, pids: set[int]) -> None:
        token = _TURN_PIDS.set(pids)
        key = _conversation_key(payload)
        try:
            self._received.append(json.loads(json.dumps(payload)))
            prompt = _prompt_from_payload(payload.get("prompt"))
            try:
                prepared = _prepare(self._home, payload)
            except ChildTurnError as exc:
                await self._emit_error(stream, str(exc), RuntimeResult(text=""))
                return
            warm = self._warm.get(key) if key else None
            if warm is None or warm.fingerprint != prepared["fingerprint"]:
                if key and warm is not None:
                    await self._drop(key)
                try:
                    runtime = await _build_runtime(prepared)
                except ChildTurnError as exc:
                    prepared["cleanup"]()
                    await self._emit_error(stream, str(exc), RuntimeResult(text=""))
                    return
                except Exception as exc:
                    prepared["cleanup"]()
                    await self._emit_error(stream, str(exc), RuntimeResult(text=""))
                    return
                warm = _Warm(
                    key=key or "",
                    fingerprint=prepared["fingerprint"],
                    runtime=runtime,
                    pids=pids,
                    temps=prepared["temps"],
                    dirs=prepared["dirs"],
                    touched=time.monotonic(),
                )
                if key:
                    self._warm[key] = warm
            else:
                prepared["cleanup"]()
                warm.touched = time.monotonic()
                warm.pids = pids
            try:
                async for item in warm.runtime.stream(prompt):
                    if self._down:
                        return
                    if isinstance(item, str):
                        await self._send(stream, "delta", {"text": item})
                    elif isinstance(item, RuntimeEvent):
                        await self._send(stream, "event", {
                            "kind": item.kind,
                            "tool_name": item.tool_name,
                            "summary": item.summary,
                            "payload": item.payload if isinstance(item.payload, dict) else {},
                        })
                    elif isinstance(item, RuntimeResult):
                        await self._send(stream, "result", _result_payload(item))
                        if not key:
                            await self._discard(warm)
                        return
            except RuntimeTurnError as exc:
                await self._emit_error(stream, str(exc), exc.partial_result, exc.diagnostics, exc.retryable)
                if key:
                    await self._drop(key)
                else:
                    await self._discard(warm)
            except asyncio.CancelledError:
                if key:
                    asyncio.create_task(self._drop(key))
                else:
                    asyncio.create_task(self._discard(warm))
                raise
        finally:
            _TURN_PIDS.reset(token)
            self._turns.pop(stream, None)

    async def _emit_error(
        self,
        stream: int,
        message: str,
        partial: RuntimeResult,
        diagnostics: dict | None = None,
        retryable: bool | None = None,
    ) -> None:
        safe: dict[str, str | int | bool] = {}
        for name, value in (diagnostics or {}).items():
            if isinstance(value, (str, int, bool)):
                safe[str(name)] = value
        await self._send(stream, "error", {
            "message": message,
            "partial_result": _result_payload(partial),
            "diagnostics": safe,
            "retryable": bool(retryable) if retryable is not None else False,
        })

    async def _drop(self, key: str) -> None:
        warm = self._warm.pop(key, None)
        if warm is None:
            return
        await self._discard(warm)

    async def _discard(self, warm: _Warm) -> None:
        disconnect = getattr(warm.runtime, "disconnect", None)
        if disconnect is not None:
            try:
                await disconnect()
            except Exception:
                pass
        for temp in warm.temps:
            temp.cleanup()
        for path in warm.dirs:
            _remove_tree(path)


def _conversation_key(payload: dict) -> str | None:
    key = payload.get("conversation_key")
    if key is None:
        return None
    text = str(key).strip()
    return text or None


def _result_payload(result: RuntimeResult) -> dict:
    structured = result.structured_output
    if not isinstance(structured, (dict, list, str, int, float, bool)) and structured is not None:
        structured = None
    return {
        "text": result.text,
        "usage": result.usage if isinstance(result.usage, dict) else None,
        "runtime_session_id": result.runtime_session_id,
        "provider": result.provider,
        "structured_output": structured,
    }


def _prompt_from_payload(payload: object) -> RuntimePrompt:
    if not isinstance(payload, dict):
        return ""
    if "parts" not in payload:
        return str(payload.get("text") or "")
    parts: list[RuntimeTextInput | RuntimeImageInput] = []
    for part in payload.get("parts") or []:
        if not isinstance(part, dict):
            continue
        if part.get("type") == "image":
            parts.append(RuntimeImageInput(str(part.get("url") or ""), part.get("detail")))
        else:
            parts.append(RuntimeTextInput(str(part.get("text") or "")))
    return parts


def _prepare(home: Path, payload: dict) -> dict:
    """方針に合う cwd と MCP 名だけを残し、builder 用の設定をメモリ上に組む。"""
    policy = load_policy(home / "policy.json")
    preset = _mapping(payload.get("preset"))
    route = _mapping(payload.get("route"))
    connection = _use_local_cli_login(_strip_connection(_mapping(payload.get("connection"))))
    _reject_launch_definitions(preset)
    driver = str(route.get("driver") or "")
    if driver not in policy.adapters:
        raise ChildTurnError(f"adapter '{driver}' is not allowed")
    mcp_refs = [str(name) for name in preset.get("mcp_refs") or []]
    for name in mcp_refs:
        if name not in policy.mcp:
            raise ChildTurnError(f"unknown MCP '{name}'")
    temps: list[tempfile.TemporaryDirectory[str]] = []
    dirs: list[Path] = []
    cwd_text = payload.get("cwd")
    if cwd_text is None or cwd_text == "":
        temp = tempfile.TemporaryDirectory(prefix="kotoyose-child-chat-")
        temps.append(temp)
        resolved = Path(temp.name)
    else:
        alias_roots = (payload.get("preset") or {}).get("cwd_allowed_roots") or []
        resolved = _resolve_cwd(str(cwd_text), policy, alias_roots=alias_roots)
    prompts = [str(item) for item in payload.get("prompts") or []]
    skills = _skills(payload.get("skills"))
    prompt_dir = Path(tempfile.mkdtemp(prefix="kotoyose-child-prompt-"))
    dirs.append(prompt_dir)
    prompt_files, prompt_refs = _write_prompts(prompt_dir, prompts)
    plugin, skill_refs = _write_skills(prompt_dir, skills)
    alias = str(payload.get("alias") or "")
    route_name = str(preset.get("route") or "route")
    connection_name = str(route.get("connection") or "connection")
    preset_body = _child_preset(
        preset, cwd=str(resolved), prompt_refs=prompt_refs, skill_refs=skill_refs,
        plugins=[str(plugin)] if plugin is not None else [], mcp_refs=mcp_refs,
    )
    config_body = {
        "connections": {connection_name: connection},
        "routes": {route_name: {**route, "connection": connection_name}},
        "models": {alias: preset_body},
        "mcps": {name: _policy_mcp(policy.mcp[name]) for name in mcp_refs},
        "prompt_files": prompt_files,
        "skill_definitions": _skill_definitions(plugin, skill_refs),
    }
    try:
        config = HarnessConfig.model_validate(config_body)
    except Exception as exc:
        _cleanup(temps, dirs)
        raise ChildTurnError(str(exc)) from exc
    fingerprint = hashlib.sha256(json.dumps({
        "alias": alias,
        "cwd": str(resolved),
        "preset": {key: value for key, value in preset.items() if key not in _PRESET_DROP},
        "route": route,
        "connection": connection,
        "prompts": prompts,
        "skills": skills,
        "mcp_refs": mcp_refs,
    }, sort_keys=True, default=str).encode("utf-8")).hexdigest()

    def cleanup() -> None:
        _cleanup(temps, dirs)

    return {
        "alias": alias,
        "config": config,
        "cwd": str(resolved),
        "fingerprint": fingerprint,
        "temps": temps,
        "dirs": dirs,
        "cleanup": cleanup,
    }


def _cleanup(temps: list[tempfile.TemporaryDirectory[str]], dirs: list[Path]) -> None:
    for temp in temps:
        temp.cleanup()
    for path in dirs:
        _remove_tree(path)
    temps.clear()
    dirs.clear()


def _remove_tree(path: Path) -> None:
    if not path.exists():
        return
    for child in sorted(path.rglob("*"), reverse=True):
        if child.is_file() or child.is_symlink():
            child.unlink(missing_ok=True)
        elif child.is_dir():
            child.rmdir()
    path.rmdir()


async def _build_runtime(prepared: dict):
    """登録済み builder を使う。claude だけ、登録が無いとき既存の host builder を遅延 import する。"""
    config: HarnessConfig = prepared["config"]
    alias = prepared["alias"]
    with use_config(config):
        effective = config.preset_for(alias)
        spec = registry.runtime_providers.get(effective.provider)
        if spec is not None:
            built = spec.builder(effective, prepared["cwd"], None, None)
            if asyncio.iscoroutine(built):
                return await built
            return built
        if effective.provider != "claude":
            raise ChildTurnError(f"adapter provider '{effective.provider}' is not available")
        session_mod = importlib.import_module("kotoyose.session")
        return await session_mod._build_claude_runtime_session(
            alias, effective, None, config, config, prepared["cwd"], None, {}, None, alias, None,
        )


def _inside_any(resolved_key: str, roots) -> bool:
    for root in roots:
        try:
            root_resolved = Path(root).resolve(strict=True)
        except (OSError, TypeError):
            continue
        root_key = os.path.normcase(str(root_resolved)).casefold()
        if resolved_key == root_key or resolved_key.startswith(root_key.rstrip(os.sep) + os.sep):
            return True
    return False


def _resolve_cwd(requested: str, policy, *, alias_roots=()) -> Path:
    """cwd を child の filesystem で解決し、方針ファイルの root と alias の許可 root の両方の中に限る。"""
    path = Path(requested)
    try:
        resolved = path.resolve(strict=True)
    except OSError as exc:
        raise ChildTurnError(f"cwd does not exist: {requested}") from exc
    resolved_key = os.path.normcase(str(resolved)).casefold()
    if not _inside_any(resolved_key, policy.workspace_roots):
        raise ChildTurnError(f"cwd is outside workspace_roots: {requested}")
    if not _inside_any(resolved_key, alias_roots):
        raise ChildTurnError(f"cwd is outside the alias cwd_allowed_roots: {requested}")
    return resolved


def _mapping(value: object) -> dict:
    if isinstance(value, dict):
        return dict(value)
    return {}


def _use_local_cli_login(connection: dict) -> dict:
    """child の Claude のサブスクは、この OS user の普段の Claude のログインの場所を使う。

    host は secret もログインの場所も送らないので、そのままでは token を探して失敗する。
    場所は child の process の CLAUDE_CONFIG_DIR、無ければ ~/.claude。host から届く値は使わない。
    """
    if connection.get("provider") == "claude" and connection.get("kind") == "subscription":
        connection["config_dir"] = os.environ.get("CLAUDE_CONFIG_DIR") or str(Path.home() / ".claude")
    return connection


def _strip_connection(connection: dict) -> dict:
    """host が紛れ込ませた secret と login の場所は、child の設定に入れない。"""
    for key in ("secret", "config_dir", "auth_file", "endpoint"):
        connection.pop(key, None)
    return connection


def _reject_launch_definitions(preset: dict) -> None:
    servers = preset.get("mcp_servers") or {}
    if isinstance(servers, dict) and servers:
        raise ChildTurnError("child aliases cannot set mcp_servers")
    preset.pop("mcp_servers", None)
    preset.pop("plugins", None)


def _policy_mcp(spec: dict) -> dict:
    server: dict[str, object] = {"command": spec["command"], "args": list(spec.get("args") or [])}
    env = spec.get("env")
    if isinstance(env, dict) and env:
        server["env"] = dict(env)
    return {"description": spec.get("description") or "", "server": server}


def _skills(value: object) -> list[dict[str, str]]:
    if not isinstance(value, list):
        return []
    skills: list[dict[str, str]] = []
    for item in value:
        if not isinstance(item, dict):
            continue
        name = str(item.get("name") or "").strip()
        if not name or "/" in name or "\\" in name or name in {".", ".."}:
            continue
        skills.append({"name": name, "text": str(item.get("text") or "")})
    return skills


def _write_prompts(root: Path, prompts: list[str]) -> tuple[dict, list[str]]:
    files: dict[str, dict[str, str]] = {}
    refs: list[str] = []
    for index, text in enumerate(prompts):
        name = f"prompt-{index}"
        path = root / f"{name}.txt"
        path.write_text(text, encoding="utf-8")
        files[name] = {"path": str(path)}
        refs.append(name)
    return files, refs


def _write_skills(root: Path, skills: list[dict[str, str]]) -> tuple[Path | None, list[str]]:
    if not skills:
        return None, []
    plugin = root / "plugin"
    (plugin / ".claude-plugin").mkdir(parents=True)
    (plugin / ".claude-plugin" / "plugin.json").write_text("{}\n", encoding="utf-8")
    names: list[str] = []
    for skill in skills:
        folder = plugin / "skills" / skill["name"]
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "SKILL.md").write_text(skill["text"], encoding="utf-8")
        names.append(skill["name"])
    return plugin, names


def _skill_definitions(plugin: Path | None, names: list[str]) -> dict:
    if plugin is None:
        return {}
    return {name: {"plugin": str(plugin), "skill": name} for name in names}


_PRESET_DROP = {
    "cwd", "plugins", "mcp_servers", "codex_home", "prompt_file_refs", "skill_refs",
    "provider", "model", "anthropic_base_url", "anthropic_auth_token_env",
    "anthropic_auth_token_secret", "subscription_only",
}


def _child_preset(preset: dict, *, cwd: str, prompt_refs: list[str], skill_refs: list[str], plugins: list[str], mcp_refs: list[str]) -> dict:
    body = {key: value for key, value in preset.items() if key not in _PRESET_DROP}
    body["cwd"] = cwd
    body["allow_cwd_override"] = True
    body["cwd_allowed_roots"] = [cwd]
    body["mcp_refs"] = mcp_refs
    body["mcp_servers"] = {}
    body["plugins"] = plugins
    body["skill_refs"] = skill_refs
    body["prompt_file_refs"] = prompt_refs
    return body
