"""固定した Codex app-server と journal 付き workspace tool を接続する。"""

from __future__ import annotations

from datetime import datetime, timezone
from .provider_usage_limits import normalize_provider_usage_limit

import asyncio
from collections import deque
from dataclasses import asdict
import contextlib
import json
import math
import secrets
from pathlib import Path
import sys

from .native_claude import NativeAgentJob, NativeAgentResult, _extract_json_object, _valid_argv, _valid_cwd
from .process_identity import capture_process_identity
from .codex_process_stop import stop_codex_process
from .codex_stop_evidence import CleanupObservation, make_stop_evidence
from .provider_jail import provider_environment
from .codex_egress import CodexEgress, retain_unsettled_egress
from .execution_resources import CodexEgressLimits
from .codex_rootfs import validate_rootfs
from .codex_coding_policy import (
    LEGACY_MODE, HOST_MODE, HOST_TOOL_REF, resolve_codex_sandbox,
    validate_mode, validate_thread_sandbox, validate_workspace, validate_coding_policy, protected_workspace_entries,
)
from .codex_provider_scope import CodexProviderScope
from .codex_soft_stop import CodexSoftStop
from .codex_model_policy import model_catalog, validate_reasoning_effort
from .codex_subscription import AUTH_NAME, CAPABILITY_ENV
from .codex_images import image_data_uris
from .codex_request_policy import parse_json
from .execution_resources import codex_execution_failure
from .agent_deadlines import AgentStartRejected
from .runtime.base import RuntimeEvent
from .runtime.codex import _AssistantResponse
from openai_codex.generated.v2_all import AgentMessageThreadItem
from .runtime.resume import ResumeSupport
from .native_codex_diagnostics import NativeCodexLimitError, NativeCodexProviderError


_TOOL_REF = "builtin:sandbox-exec@1"
_SANDBOX_EXEC_INSTRUCTIONS = (
    "AHS workspace tool contract:\n"
    "The Codex provider CLI's read-only sandbox is separate from the admitted AHS workspace "
    "used by sandbox_exec. For the user-authorized task, use sandbox_exec to edit workspace "
    "files and run tests as needed. The provider CLI's read-only metadata does not itself "
    "prohibit these tool operations. Do not conclude that all editing or testing is unavailable "
    "from that metadata alone; report actual tool failures. Pass cwd as a workspace-relative "
    "directory, using '.' "
    "for the workspace root. Respect the task scope, admission restrictions, and actual tool "
    "errors; this contract grants no additional access or permissions."
)
_SANDBOX_EXEC_DESCRIPTION = (
    "Execute commands in the admitted AHS workspace, separately from the provider CLI's "
    "read-only sandbox. Supports workspace edits and tests for the user-authorized task, "
    "subject to admission restrictions and actual tool errors. cwd must be workspace-relative; "
    "use '.' for the workspace root."
)
_PROTOCOL_OVERHEAD = 64 * 1024
_MAX_PENDING = 512
_EXEC_SCHEMA = {
    "type": "object", "additionalProperties": False, "required": ["argv", "cwd"],
    "properties": {"argv": {"type": "array", "minItems": 1, "items": {"type": "string"}},
                   "cwd": {"type": "string"}},
}
# tool set は固定 catalog・環境なし・egress schema で検査し、実操作を AHS に限定する。
_CONFIG = {
    "features.shell_tool": False,
    "features.code_mode_host": False, "features.goals": False, "features.sleep_tool": False,
    "features.view_image": False, "features.unified_exec": False,
    "features.multi_agent": False, "features.apps": False, "web_search": "disabled",
    "tools.update_plan.enabled": False, "tools.experimental_request_user_input.enabled": False,
    "model_provider": "ahs_native",
    "model_providers.ahs_native": {
        "name": "AHS restricted OpenAI", "base_url": "http://127.0.0.1:18080/v1",
        "env_key": "OPENAI_API_KEY", "wire_api": "responses", "requires_openai_auth": False,
        "supports_websockets": False, "supports_standalone_web_search": False,
    },
}


async def _discard_stream(reader) -> None:
    # 終端処理では本文を保持せず pipe を空け、Process.wait の EOF 待ちを詰まらせない。
    while await reader.read(4096):
        pass


class _Protocol:
    def __init__(self, process, limit: int, image_uris: tuple[str, ...] = (), prompt: str = ""):
        self.process = process
        self.limit = limit
        self.bytes = 0
        self.sequence = 0
        self.pending = deque()
        self.pending_bytes = 0
        self.frame_bytes = 0
        self.image_uris = image_uris
        self.line_limit = limit + sum(len(uri.encode("ascii")) for uri in image_uris)
        self.prompt = prompt
        self.thread_id = None
        self.turn_id = None
        self.echo_item_id = None
        self.echo_methods = set()

    def _image_echo_bytes(self, value: dict) -> int:
        params = value.get("params", {})
        item = params.get("item", {}) if isinstance(params, dict) else {}
        if not self.image_uris or not isinstance(item, dict) or item.get("type") != "userMessage":
            return 0
        method = value.get("method")
        if (set(value) - {"method", "params", "emittedAtMs"}
                or value.get("emittedAtMs") is not None and (not isinstance(value["emittedAtMs"], int)
                    or isinstance(value["emittedAtMs"], bool) or value["emittedAtMs"] < 0)
                or method not in {"item/started", "item/completed"}
                or method in self.echo_methods or params.get("threadId") != self.thread_id
                or not isinstance(params.get("turnId"), str)
                or self.turn_id is not None and params["turnId"] != self.turn_id
                or set(params) - {"threadId", "turnId", "item", "startedAtMs", "completedAtMs"}
                or any(not isinstance(params[key], int) or isinstance(params[key], bool)
                       for key in ("startedAtMs", "completedAtMs") if params.get(key) is not None)
                or set(item) - {"type", "id", "content", "clientId"} or item.get("clientId") is not None
                or not isinstance(item.get("id"), str)
                or self.echo_item_id is not None and self.echo_item_id != item["id"]):
            raise ValueError("invalid_protocol")
        content = item.get("content")
        if not isinstance(content, list) or len(content) != len(self.image_uris) + 1:
            raise ValueError("invalid_protocol")
        text = content[0]
        if (not isinstance(text, dict) or text.get("type") != "text" or text.get("text") != self.prompt
                or set(text) - {"type", "text", "text_elements"} or text.get("text_elements", []) != []):
            raise ValueError("invalid_protocol")
        for part, uri in zip(content[1:], self.image_uris, strict=True):
            if (not isinstance(part, dict) or set(part) - {"type", "url", "detail"}
                    or part.get("type") != "image" or part.get("url") != uri or part.get("detail") is not None):
                raise ValueError("invalid_protocol")
        self.echo_item_id = item["id"]
        self.echo_methods.add(method)
        self.turn_id = params["turnId"]
        # 大きな raw/base64 は pending queue、journal、event に保持しない。
        item["content"] = [text, *({"type": "image"} for _ in self.image_uris)]
        return sum(len(uri.encode("ascii")) for uri in self.image_uris)

    async def send(self, message: dict) -> None:
        self.process.stdin.write((json.dumps(message, separators=(",", ":")) + "\n").encode())
        await self.process.stdin.drain()

    async def read(self) -> dict:
        try:
            raw = await self.process.stdout.readuntil(b"\n")
        except asyncio.LimitOverrunError as exc:
            # readline は量を持たない ValueError に変換するため、元の有限境界で分類する。
            raise NativeCodexLimitError("protocol_line_bytes", exc.consumed, self.line_limit) from None
        except asyncio.IncompleteReadError as exc:
            raise ValueError("invalid_protocol" if exc.partial else "missing_completion") from None
        value = parse_json(raw)
        if not isinstance(value, dict):
            raise ValueError("invalid_protocol")
        size = len(raw) - self._image_echo_bytes(value)
        if size > self.limit:
            raise NativeCodexLimitError("protocol_frame_bytes", size, self.limit)
        # 累積値は観測用だけ。処理済み frame は保持せず、保存予算による通信打切りに使わない。
        self.bytes += size
        self.frame_bytes = size
        return value

    async def request(self, method: str, params: dict) -> dict:
        self.sequence += 1
        request_id = f"ahs-{self.sequence}"
        await self.send({"id": request_id, "method": method, "params": params})
        while True:
            message = await self.read()
            if message.get("id") == request_id and "method" not in message:
                if "error" in message or not isinstance(message.get("result"), dict):
                    raise NativeCodexProviderError("rpc_response", message.get("error"))
                return message["result"]
            if len(self.pending) >= _MAX_PENDING:
                raise NativeCodexLimitError("rpc_pending_count", len(self.pending) + 1, _MAX_PENDING)
            held = self.pending_bytes + self.frame_bytes
            if held > self.limit:
                raise NativeCodexLimitError("rpc_pending_bytes", held, self.limit)
            self.pending.append((self.frame_bytes, message))
            self.pending_bytes = held

    async def next(self) -> dict:
        if not self.pending:
            return await self.read()
        self.frame_bytes, message = self.pending.popleft()
        self.pending_bytes -= self.frame_bytes
        return message

    async def drain_stderr(self) -> None:
        while data := await self.process.stderr.read(4096):
            # stderr は保存しない。排出を続け、pipe の逆流や累積保存量で停止させない。
            self.bytes += len(data)


class NativeCodexWorker:
    """空の jail で provider を実行し、固定された tool だけを AHS へ戻す。

    job は admission 済みの NativeAgentJob。credential は provider 環境だけに渡す。
    各 tool 呼出しは execute_tool に委ねる。再開は検証済み durable_state のみ。
    """

    def __init__(self, launcher_path: Path | None = None, *, session_root: Path | None = None) -> None:
        repository = Path(__file__).resolve().parents[2] / "scripts" / "native-codex"
        installed = Path(sys.executable).parent / "harness-native-codex"
        self.launcher_path = launcher_path or (repository if repository.is_file() else installed)
        self._namespace_policy = "fixture_process" if launcher_path is not None else "private_pid"
        self._late_cleanup_tasks = set()
        from .native_sessions import CodexSessionDirectory
        self.sessions = CodexSessionDirectory(session_root) if session_root is not None else None

    def resume_support(self) -> ResumeSupport:
        """公式sessionsのprivate保存先を明示した構成だけnativeを広告する。"""
        return ResumeSupport(("native", "durable_state") if self.sessions is not None else ("durable_state",),
                             "provider_session_state_not_retained")

    def resume_session_ref(self, session_id: str | None) -> str | None:
        """executeで存在を確認した公式rollout locatorだけを再開refにする。"""
        return session_id if self.sessions is not None else None

    async def can_resume_session(self, scope: str, ref: str) -> bool:
        """保持した公式rolloutが所有領域に存在するときだけresumeを許可する。"""
        return self.sessions is not None and self.sessions.retained(scope, ref)

    async def execute(self, job: NativeAgentJob, cancel, execute_tool, *, on_process_started) -> NativeAgentResult:
        """provider の停止を観測して返す。停止未確認の成功は worker_lost へ落とす。"""
        usage = {"source": "unknown", "cost": None, "input_tokens": None, "output_tokens": None}
        content = b""
        messages = {}
        process = identity = stderr = operation = cancellation = broker_failure = None
        egress = None
        scope = None
        ownership = None
        cleanup = CleanupObservation()
        coding = False
        scope_launch_attempted = False
        launch_attempted = False
        startup_cancel = None
        launch_task = None
        egress_closed = False
        egress_confirmation = "confirmed"
        confirmation = "confirmed"
        status, reason = "failed", "invalid_job"
        prestart_rejection = None
        diagnostic = None
        provider_limit = None
        rpc = None
        tool_idle = job.tool_stop_idle or asyncio.Event()
        tool_idle.set()

        async def tracked_tool(argv, cwd):
            tool_idle.clear()
            try:
                return await execute_tool(argv, cwd)
            finally:
                # Executor は実停止を journal 保存より前に通知する。
                # 旧 callback には通知口がないため、完了を保守的に待つ。
                if job.tool_stop_idle is None:
                    tool_idle.set()

        try:
            coding = validate_mode(job.codex_execution_mode)
            limits = (CodexEgressLimits.model_validate(job.codex_egress_limits)
                      if job.codex_egress_limits is not None else None)
            if limits is not None and not coding:
                raise ValueError("invalid_job")
            resolve_codex_sandbox(job.codex_execution_mode, job.codex_sandbox)
            subscription = job.credential_name == AUTH_NAME
            if coding:
                if not subscription or set(job.tool_refs) != {HOST_TOOL_REF}:
                    raise ValueError("invalid_job")
                external = validate_coding_policy(job.execution_environment, job.codex_sandbox_policy, job.codex_tool_policy_digest)
                validate_workspace(job.workspace, device=job.workspace_device, inode=job.workspace_inode)
                if external:
                    if job.codex_protected_workspace is None:
                        raise ValueError("invalid_job")
                    protected_workspace_entries(job.workspace, job.codex_protected_workspace)
                scope = CodexProviderScope(job)
            elif (job.workspace is not None or job.codex_tool_policy_digest is not None or job.soft_deadline_monotonic is not None
                    or job.execution_environment is not None or job.codex_sandbox_policy is not None
                    or job.codex_protected_workspace is not None):
                raise ValueError("invalid_job")
            if ((subscription and (job.credential_value or job.codex_auth_file is None or not job.codex_auth_identity))
                    or (not subscription and (job.credential_name != "OPENAI_API_KEY" or not job.credential_value
                                             or job.codex_auth_file is not None or job.codex_auth_identity is not None))
                    or job.base_url is not None or job.client_tool_specs
                    or job.approval_bindings or set(job.tool_refs) - ({HOST_TOOL_REF} if coding else {_TOOL_REF})
                    or (job.resume_mode == "native" or job.provider_session_ref is not None) and self.sessions is None
                    or not job.model or "\x00" in job.model or not job.cli_binary.is_absolute()
                    or job.output_contract not in {"text", "json"}
                    or not isinstance(job.max_turns, int) or isinstance(job.max_turns, bool) or job.max_turns < 1
                    or not isinstance(job.output_limit_bytes, int) or isinstance(job.output_limit_bytes, bool)
                    or job.output_limit_bytes < 1
                    or not all(isinstance(value, (int, float)) and not isinstance(value, bool)
                               and math.isfinite(value) and value >= 0
                               for value in (job.timeout_seconds, job.grace_seconds))
                    or job.timeout_seconds <= 0):
                raise ValueError("invalid_job")
            if job.reasoning_effort is not None:
                validate_reasoning_effort(job.model, job.reasoning_effort)
            deadline = (job.deadline_monotonic if job.work_remaining is not None and job.deadline_monotonic is not None
                        else asyncio.get_running_loop().time() + job.timeout_seconds)
            if job.deadline_monotonic is not None:
                if (isinstance(job.deadline_monotonic, bool)
                        or not isinstance(job.deadline_monotonic, (int, float))
                        or not math.isfinite(job.deadline_monotonic)):
                    raise ValueError("invalid_job")
                deadline = min(deadline, job.deadline_monotonic)
            if job.soft_deadline_monotonic is not None:
                CodexSoftStop(job.soft_deadline_monotonic)
                if job.soft_deadline_monotonic > deadline:
                    raise ValueError("invalid_job")
            if deadline <= asyncio.get_running_loop().time():
                raise TimeoutError
            if coding:
                owner = asyncio.current_task()
                async def cancel_owner():
                    await cancel.wait()
                    owner.cancel()
                startup_cancel = asyncio.create_task(cancel_owner())
            image_uris = image_data_uris(job.image_inputs)
            # 実 OAuth は broker が所有する。CLI は実行限定 capability だけを受け取る。
            credential = secrets.token_urlsafe(32) if subscription else job.credential_value
            environment = provider_environment({CAPABILITY_ENV if subscription else "OPENAI_API_KEY": credential}, provider="codex")
            config = dict(_CONFIG)
            if coding:
                config.update({"features.shell_tool": True, "features.unified_exec": True,
                               "shell_environment_policy.inherit": "none",
                               "shell_environment_policy.set": {"PATH": "/usr/bin:/bin", "HOME": "/home/ahs", "LANG": "C.UTF-8"},
                               "sandbox_workspace_write.network_access": False})
            if job.reasoning_effort is not None:
                config["model_reasoning_effort"] = job.reasoning_effort
            if subscription:
                config["model_providers.ahs_native"] = {
                    **_CONFIG["model_providers.ahs_native"], "env_key": CAPABILITY_ENV,
                    "name": "AHS ChatGPT subscription broker", "request_max_retries": 0, "stream_max_retries": 0,
                }
            rootfs = validate_rootfs(job.codex_rootfs, job.codex_rootfs_digest, coding=coding)
            remaining = deadline - asyncio.get_running_loop().time()
            if remaining <= 0:
                raise TimeoutError
            egress = CodexEgress(remaining, max(1048576, job.output_limit_bytes * 8),
                                 job.model, credential,
                                 _EXEC_SCHEMA if _TOOL_REF in job.tool_refs else None,
                                 auth_file=job.codex_auth_file, auth_identity=job.codex_auth_identity,
                                 authorize=job.provider_authorize, image_uris=image_uris,
                                  image_request_limit=min(32, job.max_turns + 1), reasoning_effort=job.reasoning_effort, coding=coding,
                                  limits=limits)
            async with asyncio.timeout_at(deadline if coding or job.limits_mode else None):
                socket_path = await egress.start()
            catalog = Path(egress.directory.name) / "models.json"
            catalog.write_text(json.dumps(model_catalog(job.model, images=bool(image_uris), reasoning_effort=job.reasoning_effort, coding=coding)))
            catalog.chmod(0o600)
            environment["AHS_NATIVE_CODEX_BINARY"] = str(job.cli_binary)
            environment["AHS_NATIVE_CODEX_ROOTFS"] = str(rootfs)
            environment["AHS_NATIVE_CODEX_ROOTFS_DIGEST"] = job.codex_rootfs_digest
            environment["AHS_NATIVE_CODEX_EGRESS_SOCKET"] = str(socket_path)
            environment["AHS_NATIVE_CODEX_MODEL_CATALOG"] = str(catalog)
            if self.sessions is not None and job.session_scope is not None:
                environment['AHS_NATIVE_CODEX_SESSION_DIR'] = str(self.sessions.directory(job.session_scope))
            if coding:
                environment["AHS_NATIVE_CODEX_MODE"] = HOST_MODE
                environment["AHS_NATIVE_CODEX_WORKSPACE"] = str(job.workspace)
                if external:
                    environment["AHS_NATIVE_CODEX_ENVIRONMENT"] = "isolated"
                    environment["AHS_NATIVE_CODEX_PROTECTED_WORKSPACE"] = json.dumps(job.codex_protected_workspace)
            # launcher の execve で HOME/CODEX_HOME と loader を含む全 host 環境を破棄する。
            if deadline <= asyncio.get_running_loop().time():
                raise TimeoutError
            if cancel.is_set():
                raise asyncio.CancelledError
            argv = [str(self.launcher_path), "app-server", "--listen", "stdio://",
                    "--config", 'model_catalog_json="/runtime/models.json"',
                    *(argument for key, value in config.items() if isinstance(value, bool)
                      for argument in ("--config", f"{key}={json.dumps(value)}"))]
            if scope is not None:
                argv = scope.command(argv)
                environment = scope.environment(environment)
            if job.validate_start is not None:
                await job.validate_start()
            if scope is not None:
                scope_launch_attempted = True
                confirmation = "unconfirmed"
            async with asyncio.timeout_at(deadline if coding else None):
                launch_attempted = True
                launch = asyncio.create_subprocess_exec(
                    *argv,
                    stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
                    env=environment, limit=job.output_limit_bytes + _PROTOCOL_OVERHEAD
                        + sum(len(uri.encode("ascii")) for uri in image_uris),
                )
                if coding:
                    launch_task = asyncio.create_task(launch)
                    process = await asyncio.shield(launch_task)
                else:
                    process = await launch
            if coding and cancel.is_set():
                raise asyncio.CancelledError
            if coding and asyncio.get_running_loop().time() >= deadline:
                raise TimeoutError
            confirmation = "unconfirmed"
            identity = capture_process_identity(process.pid)
            async with asyncio.timeout_at(deadline) as runtime_timeout:
                if scope is not None:
                    await scope.capture(process.pid)
                if scope is not None:
                    scope_identity = scope.identity()
                    ownership = {**asdict(identity), "codex_provider_scope": scope_identity}
                    await on_process_started(process.pid, scope_identity=scope_identity)
                else:
                    await on_process_started(process.pid)
                if job.work_remaining is not None:
                    deadline = asyncio.get_running_loop().time() + job.work_remaining()
                    runtime_timeout.reschedule(deadline)
                rpc = _Protocol(process, job.output_limit_bytes + _PROTOCOL_OVERHEAD, image_uris, job.prompt)
                stderr = asyncio.create_task(rpc.drain_stderr())
                operation = asyncio.create_task(self._run(rpc, job, cancel, tracked_tool if job.on_runtime_stopped else execute_tool, usage, messages, config))
                cancellation = asyncio.create_task(cancel.wait())
                awaited = {operation, cancellation, stderr}
                if coding or image_uris or job.reasoning_effort is not None:
                    broker_failure = asyncio.create_task(egress.failure_event.wait())
                    awaited.add(broker_failure)
                done, _ = await asyncio.wait(awaited, return_when=asyncio.FIRST_COMPLETED)
                if cancellation in done and cancel.is_set():
                    status, reason = "cancelled", "cancelled"
                elif broker_failure in done:
                    status, reason = "failed", egress.failure_reason
                elif stderr in done:
                    stderr.result()
                    raise ValueError("missing_completion")
                else:
                    content = operation.result()
                    status, reason = "succeeded", "completed"
        except TimeoutError:
            status, reason = "timeout", "timeout"
            if job.limits_mode and process is None and not launch_attempted and job.validate_start is not None:
                try:
                    await job.validate_start()
                except AgentStartRejected as exc:
                    prestart_rejection = exc
                    status, reason = "failed", exc.code
        except asyncio.CancelledError:
            status, reason = "cancelled", "cancelled"
        except Exception as exc:
            if isinstance(exc, AgentStartRejected) and process is None and not launch_attempted:
                prestart_rejection = exc
                status, reason = "failed", exc.code
            else:
                # provider の例外本文には secret や project text が入り得るため保存しない。
                reason = (None if isinstance(exc, AgentStartRejected) else codex_execution_failure(exc)) or (str(exc) if isinstance(exc, ValueError) and str(exc) in {
                    "invalid_job", "invalid_protocol", "provider_error", "missing_completion",
                    "output_limit_exceeded", "turn_limit_exceeded", "tool_denied", "invalid_json_output",
                    "builtin_tool_failed", "soft_timeout", "provider_scope_unavailable",
                    "sandbox_policy_mismatch",
                } else "provider_error")
                if reason == "provider_error":
                    diagnostic = exc if isinstance(exc, NativeCodexProviderError) else NativeCodexProviderError("unknown")
                    if job.limits_mode:
                        provider_limit = normalize_provider_usage_limit("codex", {"code": diagnostic.classification.code,
                            "http_status": diagnostic.classification.http_status_code}, datetime.now(timezone.utc))
                        if provider_limit:
                            reason = "provider_usage_limit"
                elif reason == "output_limit_exceeded":
                    diagnostic = exc if isinstance(exc, NativeCodexLimitError) else NativeCodexLimitError("unknown")
        finally:
            stop_observer = None
            if job.limits_mode and launch_attempted and process is None:
                confirmation = "unconfirmed"
            try:
                # Coding effects belong to the provider tree. Start hard cleanup now,
                # before waiting on cooperative Python tasks; grace is not more work time.
                process_stop = (asyncio.create_task(stop_codex_process(identity, 0 if coding else job.grace_seconds,
                                    self._namespace_policy, **({'namespace_init': scope.namespace_init}
                                    if scope is not None else {})))
                                if identity is not None and (coding or job.on_runtime_stopped is not None) else None)
                scope_stop = (asyncio.create_task(scope.stop_retaining_evidence(0))
                              if coding and scope is not None and scope_launch_attempted else None)
                egress_stop = asyncio.create_task(egress.close(0)) if coding and egress is not None else None
                async def observe_runtime_stop():
                    # Provider tree と通常 tool の停止が確定した時点を、
                    # coroutine や broker の後処理より先に時計へ通知する。
                    try:
                        provider_stop = await asyncio.shield(process_stop)
                        scope_result = await asyncio.shield(scope_stop) if scope_stop is not None else "confirmed"
                        await tool_idle.wait()
                        if provider_stop == "confirmed" and scope_result == "confirmed":
                            job.on_runtime_stopped()
                    except Exception:
                        pass  # 最終の停止証拠は既存の cleanup 経路で評価する。

                stop_observer = (asyncio.create_task(observe_runtime_stop())
                                 if process_stop is not None and job.on_runtime_stopped is not None else None)
                if launch_task is not None and process is None:
                    launch_task.cancel()
                    # Keep ownership of a cancelled launch even when its coroutine
                    # returns a process late. The Attempt remains unknown throughout.
                    self._retain_late_launch(launch_task, scope, job.grace_seconds)
                tasks = [task for task in (operation, cancellation, stderr, broker_failure, startup_cancel) if task is not None]
                for task in tasks:
                    task.cancel()
                if tasks:
                    # Tool 停止の収束を確認するまで provider だけの終了を完了証明にしない。
                    _, pending = await asyncio.wait(tasks, timeout=job.grace_seconds)
                    for task in tasks:
                        if task.done():
                            with contextlib.suppress(BaseException):
                                task.result()
                else:
                    pending = set()
                if egress_stop is not None:
                    try:
                        egress_confirmation = await egress_stop
                    except Exception:
                        egress_confirmation = "unconfirmed"
                        cleanup.egress = "exception"
                    egress_closed = True
                if not egress_closed and egress is not None and job.image_inputs and status in {"cancelled", "timeout"}:
                    # 取消後は pending provider 接続も直ちに閉じ、停止待ち中の retry を許さない。
                    egress_confirmation = await egress.close(job.grace_seconds)
                    egress_closed = True
                if process is not None:
                    if process_stop is not None:
                        try:
                            confirmation = await process_stop
                            cleanup.provider = confirmation
                        except Exception:
                            confirmation = "unconfirmed"
                            cleanup.provider = "exception"
                    elif identity is not None:
                        confirmation = await stop_codex_process(identity, job.grace_seconds, self._namespace_policy)
                    if process.returncode is None:
                        with contextlib.suppress(ProcessLookupError):
                            process.kill()
                    drains = [asyncio.create_task(_discard_stream(reader)) for reader, owner in (
                        (process.stdout, operation), (process.stderr, stderr),
                    ) if reader is not None and owner not in pending]
                    try:
                        await asyncio.wait_for(process.wait(), timeout=max(0.1, job.grace_seconds))
                        cleanup.pipes = "confirmed"
                    except Exception as exc:
                        confirmation = "unconfirmed"
                        cleanup.pipes = "timeout" if isinstance(exc, TimeoutError) else "exception"
                    finally:
                        for drain in drains:
                            drain.cancel()
                        await asyncio.gather(*drains, return_exceptions=True)
                if scope_stop is not None:
                    try:
                        cleanup.scope = await scope_stop
                        if cleanup.scope != "confirmed":
                            confirmation = "unconfirmed"
                    except Exception:
                        confirmation = "unconfirmed"
                        cleanup.scope = "exception"
                if stop_observer is not None:
                    await asyncio.wait({stop_observer}, timeout=0.01)
                    if not stop_observer.done():
                        stop_observer.cancel()
                    await asyncio.gather(stop_observer, return_exceptions=True)
                    stop_observer = None
                cleanup.pending_tasks = len(pending)
                if pending:
                    cleanup.tasks = "pending"
                    confirmation = "unconfirmed"
                if (coding and egress is not None and egress_closed and egress_confirmation == "unconfirmed"
                        and cleanup.provider == "confirmed" and (scope_stop is None or cleanup.scope == "confirmed")):
                    # 即時の close は 0.1 秒しか待たない。provider tree の停止を確かめた後なら、
                    # 残りは自 process 内の接続の後始末だけなので、grace の範囲でもう一度収束を待つ。
                    try:
                        egress_confirmation = await egress.close(job.grace_seconds)
                    except Exception:
                        egress_confirmation = "unconfirmed"
                        cleanup.egress = "exception"
                if coding and egress is not None and egress_closed and egress_confirmation != "confirmed":
                    # 停止の照合が同じ process で収束を確かめられるよう、記録の前に参照を残す。
                    retain_unsettled_egress(job.attempt_id, egress)
                if egress is not None and not egress_closed:
                    try:
                        egress_confirmation = await egress.close(job.grace_seconds)
                    except Exception:
                        if prestart_rejection is None:
                            raise
                        egress_confirmation = "unconfirmed"
                        cleanup.egress = "exception"
                if egress_confirmation != "confirmed":
                    confirmation = "unconfirmed"
                    if cleanup.egress == "confirmed":
                        cleanup.egress = "unconfirmed"
                if coding and scope_launch_attempted:
                    if ownership is None or job.record_codex_stop is None:
                        confirmation = "unconfirmed"
                        with contextlib.suppress(Exception):
                            self._emit(job, RuntimeEvent(kind="codex_stop_diagnostic", payload={
                                "schema_version": "1", "stage": "scope" if ownership is None else "persistence",
                                "reason": "unavailable", "pending_tasks": cleanup.pending_tasks,
                            }))
                    else:
                        try:
                            proof = make_stop_evidence({
                                "attempt_id": job.attempt_id, "generation": job.generation,
                                "workspace_device": job.workspace_device, "workspace_inode": job.workspace_inode,
                            }, ownership, cleanup.components(), cleanup.pending_tasks)
                            # FD を手放す前に保存する。保存待ちは実行時間の延長に使用しない。
                            await asyncio.wait_for(job.record_codex_stop(proof.model_dump()), max(.1, job.grace_seconds))
                            if not proof.confirmed():
                                confirmation = "unconfirmed"
                        except Exception as exc:
                            confirmation = "unconfirmed"
                            with contextlib.suppress(Exception):
                                self._emit(job, RuntimeEvent(kind="codex_stop_diagnostic", payload={
                                    "schema_version": "1", "stage": "persistence",
                                    "reason": "timeout" if isinstance(exc, TimeoutError) else "exception",
                                    "pending_tasks": cleanup.pending_tasks,
                                }))
            finally:
                if stop_observer is not None:
                    stop_observer.cancel()
                    await asyncio.gather(stop_observer, return_exceptions=True)
                if scope is not None:
                    try:
                        await scope.aclose()
                    except Exception:
                        if prestart_rejection is None:
                            raise
                        confirmation = "unconfirmed"
        if not content and messages:
            content = "\n".join(messages.values()).encode()[:job.output_limit_bytes]
        if egress is not None:
            content = egress.redact(content)
            if len(content) > job.output_limit_bytes:
                diagnostic = NativeCodexLimitError("redacted_output_bytes", len(content), job.output_limit_bytes)
                content = content[:job.output_limit_bytes]
                status, reason = "failed", "output_limit_exceeded"
            if prestart_rejection is None and egress.failure_reason is not None and not (job.image_inputs and status in {"cancelled", "timeout"}):
                status, reason = "failed", egress.failure_reason
                if job.limits_mode and egress.failure_limit is not None:
                    provider_limit = egress.failure_limit
                    reason = "provider_usage_limit"
                if reason == "provider_error":
                    diagnostic = NativeCodexProviderError("broker", http_status=egress.failure_http_status,
                                                          broker_diagnostic=egress.failure_diagnostic)
            elif status == "succeeded" and job.image_inputs and (egress.image_requests_completed == 0
                    or egress.image_requests_completed != egress.connections):
                # 接続開始は最初の await 前に記録される。cleanup の取消も未完要求を消せない。
                status, reason = "failed", ("image_delivery_missing" if egress.image_requests_completed == 0
                                            else "image_delivery_incomplete")
        elif job.credential_value:
            content = content.replace(job.credential_value.encode(), b"[redacted]")
        if reason == "soft_timeout":
            status = "timeout"
        if cancel.is_set() and status == "succeeded":
            status, reason = "cancelled", "cancelled"
        if status == "succeeded" and confirmation != "confirmed":
            status, reason = "worker_lost", "worker_lost"
        if reason in {"provider_error", "output_limit_exceeded"} and diagnostic is not None:
            # 診断の観測先が壊れても、既に得た終端結果や停止証拠を変更しない。
            with contextlib.suppress(Exception):
                self._emit(job, diagnostic.as_event())
        retained = getattr(rpc, 'session_ref', None)
        if retained and not await self.can_resume_session(job.session_scope, retained):
            retained = None
        if provider_limit is not None:
            provider_limit = provider_limit.model_copy(update={"resume": "native" if retained else "unavailable",
                "unavailable_reason": None if retained else ("not_retained" if getattr(rpc, "session_ref", None) else "no_session")})
        if job.limits_mode and reason == "output_limit_exceeded" and isinstance(diagnostic, NativeCodexLimitError) and diagnostic.stage == "tool_result_bytes":
            reason = "tool_output_limit_exceeded"
        counter = getattr(egress, "response_counter", None)
        return NativeAgentResult(status, reason, content, confirmation, usage, provider_session_id=retained,
                                 provider_limit=provider_limit, output_bytes=getattr(rpc, "output_bytes", 0),
                                 turns=0 if job.limits_mode and not launch_attempted else counter.value() if counter is not None else None,
                                 launch_outcome="started" if process is not None else "unknown" if launch_attempted else "not_started",
                                 codex_egress_metrics=(egress.metrics() if egress is not None
                                                      and job.codex_egress_limits is not None else None))

    def _retain_late_launch(self, launch_task, scope, grace) -> None:
        async def cleanup():
            try:
                late = await launch_task
            except BaseException:
                return
            try:
                identity = capture_process_identity(late.pid)
                await stop_codex_process(identity, 0, self._namespace_policy)
            except (OSError, ValueError, RuntimeError):
                pass
            finally:
                if late.returncode is None:
                    with contextlib.suppress(ProcessLookupError):
                        late.kill()
                with contextlib.suppress(TimeoutError):
                    await asyncio.wait_for(late.wait(), max(.1, grace))
                # A launch may have outlived the earlier scope kill. Re-target
                # only that deterministic owned unit; never upgrade stop proof.
                await scope.worker._control("kill", "--kill-whom=all", "--signal=KILL", scope.unit)
        task = asyncio.create_task(cleanup())
        self._late_cleanup_tasks.add(task)
        def finished(done):
            self._late_cleanup_tasks.discard(done)
            with contextlib.suppress(BaseException):
                done.result()
        task.add_done_callback(finished)

    async def _apply_external_policy(self, rpc, thread_id: str) -> None:
        policy = {"type": "externalSandbox", "networkAccess": "restricted"}
        await rpc.request("thread/settings/update", {
            "threadId": thread_id, "cwd": "/workspace", "approvalPolicy": "never", "sandboxPolicy": policy,
        })
        # The empty RPC response only acknowledges queuing. Use the same reader
        # and wait for the actual applied-settings notification before any turn.
        deferred = []
        deferred_bytes = 0
        for _ in range(_MAX_PENDING):
            message = await rpc.next()
            if message.get("method") == "thread/settings/updated":
                params = message.get("params", {})
                settings = params.get("threadSettings") if isinstance(params, dict) else None
                if (not isinstance(params, dict) or not isinstance(settings, dict)
                        or params.get("threadId") != thread_id or settings.get("cwd") != "/workspace"
                        or settings.get("approvalPolicy") != "never" or settings.get("sandboxPolicy") != policy):
                    raise ValueError("sandbox_policy_mismatch")
                rpc.pending.extendleft(reversed(deferred))
                rpc.pending_bytes += deferred_bytes
                return
            if ("id" in message or not isinstance(message.get("method"), str)
                    or message["method"].startswith(("turn/", "item/"))
                    or message.get("method") == "error"):
                raise ValueError("invalid_protocol")
            # 待機中データだけを制限し、処理済み通信量とは結びつけない。
            held = deferred_bytes + rpc.pending_bytes + rpc.frame_bytes
            if held > rpc.limit:
                raise NativeCodexLimitError("settings_pending_bytes", held, rpc.limit)
            deferred.append((rpc.frame_bytes, message))
            deferred_bytes += rpc.frame_bytes
        raise NativeCodexLimitError("settings_pending_count", len(deferred), _MAX_PENDING)

    async def _run(self, rpc, job, cancel, execute_tool, usage, messages, config) -> bytes:
        await rpc.request("initialize", {"clientInfo": {"name": "ahs-native-codex", "version": "1"},
                                        "capabilities": {"experimentalApi": True}})
        await rpc.send({"method": "initialized"})
        coding = validate_mode(job.codex_execution_mode)
        sandbox = resolve_codex_sandbox(job.codex_execution_mode, job.codex_sandbox)
        external = coding and validate_coding_policy(
            job.execution_environment, job.codex_sandbox_policy, job.codex_tool_policy_digest)
        if external:
            # No model input is sent before official external delegation is applied.
            sandbox = "read-only"
        resuming = job.resume_mode == 'native'
        if resuming and (not job.session_scope or not job.provider_session_ref
                         or not await self.can_resume_session(job.session_scope, job.provider_session_ref)):
            raise ValueError('provider_session_unavailable')
        thread = await rpc.request("thread/resume" if resuming else "thread/start", {
            "model": job.model, "cwd": "/workspace" if coding else "/tmp",
            **({'threadId': job.provider_session_ref.split(':', 2)[1], 'excludeTurns': True} if resuming else
               {'ephemeral': self.sessions is None or job.session_scope is None}),
            "sandbox": sandbox,
            "modelProvider": "ahs_native", **({} if coding or resuming else {"environments": []}),
            "approvalPolicy": "never", "developerInstructions": (
                job.instructions + "\n\n" + _SANDBOX_EXEC_INSTRUCTIONS if _TOOL_REF in job.tool_refs else job.instructions
            ),
            "config": config, **({"dynamicTools": ([{
                "type": "function", "name": "sandbox_exec", "description": _SANDBOX_EXEC_DESCRIPTION,
                "inputSchema": _EXEC_SCHEMA,
            }] if _TOOL_REF in job.tool_refs else [])} if not resuming else {}),
        })
        if (thread.get("model") != job.model or thread.get("modelProvider") != "ahs_native"
                or job.reasoning_effort is not None and thread.get("reasoningEffort") != job.reasoning_effort):
            raise NativeCodexProviderError("thread_start")
        if coding and (job.codex_sandbox is not None or external):
            validate_thread_sandbox(thread, sandbox)
        thread_id = thread["thread"]["id"]
        if resuming and thread_id != job.provider_session_ref.split(':', 2)[1]:
            raise ValueError("invalid_protocol")
        rpc.thread_id = thread_id
        if self.sessions is not None and job.session_scope is not None:
            rpc.session_ref = (job.provider_session_ref if resuming else
                               self.sessions.reference(thread_id, thread['thread'].get('path')))
        if external:
            await self._apply_external_policy(rpc, thread_id)
        turn = await rpc.request("turn/start", {"threadId": thread_id,
            **({"effort": job.reasoning_effort} if job.reasoning_effort is not None else {}),
            "input": [{"type": "text", "text": job.prompt},
                      *({"type": "image", "url": uri} for uri in rpc.image_uris)]})
        turn_id = turn["turn"]["id"]
        if rpc.turn_id is not None and rpc.turn_id != turn_id:
            raise ValueError("invalid_protocol")
        rpc.turn_id = turn_id
        rpc.output_bytes = 0
        assistant_items = set()
        tool_calls = {}
        semantic_calls = {}
        response_body = _AssistantResponse()
        tool_bytes = 0
        builtin_items = set()
        # soft は controller の進捗保存要求。provider turn を中断する期限にはしない。
        # hard deadline と所有 process tree の停止処理は外側で引き続き強制する。
        soft = CodexSoftStop(None)
        interrupt_id = None
        read_task = None
        try:
            while True:
                if not coding or rpc.pending:
                    message = await rpc.next()
                else:
                    soft.mark_ready()
                    if read_task is None:
                        read_task = asyncio.create_task(rpc.next())
                    if not read_task.done() and soft.claim_interrupt(asyncio.get_running_loop().time()):
                        rpc.sequence += 1
                        interrupt_id = f"ahs-{rpc.sequence}"
                        await rpc.send({"id": interrupt_id, "method": "turn/interrupt",
                                        "params": {"threadId": thread_id, "turnId": turn_id}})
                    done, _ = await asyncio.wait({read_task}, timeout=soft.wake_timeout(asyncio.get_running_loop().time()))
                    if not done:
                        continue
                    message = read_task.result()
                    read_task = None
                if interrupt_id is not None and message.get("id") == interrupt_id and "method" not in message:
                    # Acknowledgment is not a process-stop proof. Never retry it.
                    continue
                method, params = message.get("method"), message.get("params", {})
                if "id" in message and method is not None:
                    call_id = message["id"]
                    if not isinstance(call_id, (str, int)) or isinstance(call_id, bool):
                        raise ValueError("invalid_protocol")
                    if (isinstance(params.get("threadId"), str) and params.get("threadId") != thread_id
                            or isinstance(params.get("turnId"), str) and params.get("turnId") != turn_id):
                        await rpc.send({"id": call_id, "result": {
                            "contentItems": [{"type": "inputText", "text": "tool_denied"}], "success": False}})
                        continue
                    fingerprint = json.dumps({"method": method, "params": params}, sort_keys=True, separators=(",", ":"))
                    if call_id in tool_calls:
                        previous, cached = tool_calls[call_id]
                        if previous != fingerprint:
                            raise ValueError("invalid_protocol")
                        await rpc.send({"id": call_id, "result": cached})
                        continue
                    response = {"contentItems": [{"type": "inputText", "text": "tool_denied"}], "success": False}
                    admitted = False
                    in_scope = params.get("threadId") == thread_id and params.get("turnId") == turn_id
                    call = params.get("callId")
                    semantic_key = (thread_id, turn_id, call) if isinstance(call, str) and call else None
                    if in_scope and semantic_key in semantic_calls:
                        previous, cached = semantic_calls[semantic_key]
                        if previous != fingerprint:
                            raise ValueError("invalid_protocol")
                        tool_calls[call_id] = (fingerprint, cached)
                        await rpc.send({"id": call_id, "result": cached})
                        continue
                    if (method == "item/tool/call" and params.get("threadId") == thread_id
                            and params.get("turnId") == turn_id and params.get("tool") == "sandbox_exec"
                            and params.get("namespace") is None and semantic_key is not None
                            and _TOOL_REF in job.tool_refs and not cancel.is_set()):
                        arguments = params.get("arguments")
                        if (isinstance(arguments, dict) and set(arguments) == {"argv", "cwd"}
                                and _valid_argv(arguments["argv"]) and _valid_cwd(arguments["cwd"])):
                            admitted = True
                            if len(assistant_items) + len(semantic_calls) >= job.max_turns:
                                raise ValueError("turn_limit_exceeded")
                            result = await execute_tool(tuple(arguments["argv"]), arguments["cwd"])
                            if result.stop_confirmation != "confirmed":
                                cancel.set()
                                raise ValueError("provider_error")
                            text = json.dumps({"status": result.status, "exit_code": result.exit_code,
                                               "stdout": result.stdout.decode("utf-8", errors="replace"),
                                               "stderr": result.stderr.decode("utf-8", errors="replace")})
                            tool_bytes += len(text.encode())
                            rpc.output_bytes = tool_bytes + sum(len(value.encode()) for value in messages.values())
                            if tool_bytes > job.output_limit_bytes:
                                raise NativeCodexLimitError("tool_result_bytes", tool_bytes, job.output_limit_bytes)
                            response = {"contentItems": [{"type": "inputText", "text": text}],
                                        "success": result.status == "succeeded"}
                            self._emit(job, RuntimeEvent(kind="tool_result", tool_name="sandbox_exec", summary=result.status))
                    # Unknown approval/permission requests receive an RPC error, never an accept response.
                    if method != "item/tool/call":
                        await rpc.send({"id": message["id"], "error": {"code": -32601, "message": "tool_denied"}})
                        raise ValueError("tool_denied")
                    tool_calls[call_id] = (fingerprint, response)
                    if in_scope and semantic_key is not None:
                        semantic_calls[semantic_key] = (fingerprint, response)
                    await rpc.send({"id": call_id, "result": response})
                    if not admitted:
                        raise ValueError("tool_denied")
                    continue
                if (params.get("threadId") != thread_id
                        or params.get("turnId", params.get("turn", {}).get("id")) != turn_id):
                    continue
                if method in {"item/started", "item/completed"}:
                    item = params.get("item", {})
                    if coding:
                        soft.observe(method, item)
                    if item.get("type") == "agentMessage":
                        assistant_items.add(item["id"])
                        if len(assistant_items) + (len(builtin_items) if coding else len(semantic_calls)) > job.max_turns:
                            raise ValueError("turn_limit_exceeded")
                        if method == "item/completed":
                            value = item.get("text", "")
                            if not isinstance(value, str):
                                raise ValueError("invalid_protocol")
                            response_body.add_item(AgentMessageThreadItem.model_validate(item), completed=True)
                            messages[item["id"]] = value
                            rpc.output_bytes = tool_bytes + sum(len(value.encode()) for value in messages.values())
                            retained = sum(len(text.encode()) for text in messages.values()) + tool_bytes
                            if retained > job.output_limit_bytes:
                                raise NativeCodexLimitError("agent_message_bytes", retained, job.output_limit_bytes)
                    elif coding and item.get("type") in {"commandExecution", "fileChange"}:
                        item_id = item.get("id")
                        if not isinstance(item_id, str) or not item_id:
                            raise ValueError("invalid_protocol")
                        builtin_items.add(item_id)
                        if len(assistant_items) + len(builtin_items) > job.max_turns:
                            raise ValueError("turn_limit_exceeded")
                        if method == "item/completed":
                            state = item.get("status")
                            self._emit(job, RuntimeEvent(kind="tool_result", tool_name=item["type"], summary=str(state)))
                            if state not in {"completed", "failed", "declined"}:
                                raise ValueError("invalid_protocol")
                            # Ordinary failed tests/patches stay visible to the SDK's
                            # repair loop. A final answer is not a verification receipt.
                    elif item.get("type") not in {"userMessage", "reasoning", "dynamicToolCall", "contextCompaction"}:
                        raise ValueError("tool_denied")
                elif method == "thread/tokenUsage/updated":
                    tokens = params.get("tokenUsage", {}).get("total", {})
                    for key, target in (("inputTokens", "input_tokens"), ("outputTokens", "output_tokens")):
                        value = tokens.get(key)
                        if isinstance(value, int) and not isinstance(value, bool) and value >= 0:
                            usage[target] = value
                            usage["source"] = "reported"
                elif method == "turn/completed":
                    if soft.interrupt_claimed and params.get("turn", {}).get("status") == "interrupted":
                        raise ValueError("soft_timeout")
                    if params.get("turn", {}).get("status") != "completed":
                        turn = params.get("turn", {})
                        raise NativeCodexProviderError("turn_completed", turn.get("error"), turn_status=turn.get("status"))
                    final, _ = response_body.final_response()
                    if not final:
                        raise ValueError("missing_completion")
                    text = (final.replace(job.credential_value, "[redacted]") if job.credential_value else final).encode()
                    if len(text) + tool_bytes > job.output_limit_bytes:
                        raise NativeCodexLimitError("final_response_bytes", len(text) + tool_bytes, job.output_limit_bytes)
                    if job.output_contract == "json":
                        text = _extract_json_object(text)
                        if text is None:
                            raise ValueError("invalid_json_output")
                    return text
                elif method == "error" and not params.get("willRetry", False):
                    raise NativeCodexProviderError("error_notification", params.get("error"))

        finally:
            if read_task is not None:
                read_task.cancel()
                await asyncio.gather(read_task, return_exceptions=True)

    @staticmethod
    def _emit(job, event) -> None:
        for callback in (job.activity_event, job.progress_event):
            if callback is not None:
                callback(event)
