"""固定した Codex app-server と journal 付き workspace tool を接続する。"""

from __future__ import annotations

import asyncio
from collections import deque
import contextlib
import json
import math
import secrets
from pathlib import Path
import sys

from .native_claude import NativeAgentJob, NativeAgentResult, _extract_json_object, _valid_argv, _valid_cwd
from .process_identity import capture_process_identity
from .codex_process_stop import stop_codex_process
from .provider_jail import provider_environment
from .codex_egress import CodexEgress
from .codex_rootfs import validate_rootfs
from .codex_model_policy import model_catalog, validate_reasoning_effort
from .codex_subscription import AUTH_NAME, CAPABILITY_ENV
from .codex_images import image_data_uris
from .codex_request_policy import parse_json
from .execution_resources import codex_execution_failure
from .runtime.base import RuntimeEvent
from .runtime.codex import _AssistantResponse
from openai_codex.generated.v2_all import AgentMessageThreadItem
from .runtime.resume import ResumeSupport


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


class _Protocol:
    def __init__(self, process, limit: int, image_uris: tuple[str, ...] = (), prompt: str = ""):
        self.process = process
        self.limit = limit
        self.bytes = 0
        self.sequence = 0
        self.pending = deque()
        self.image_uris = image_uris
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

    def consume(self, count: int) -> None:
        self.bytes += count
        if self.bytes > self.limit:
            raise ValueError("output_limit_exceeded")

    async def send(self, message: dict) -> None:
        self.process.stdin.write((json.dumps(message, separators=(",", ":")) + "\n").encode())
        await self.process.stdin.drain()

    async def read(self) -> dict:
        raw = await self.process.stdout.readline()
        if not raw:
            raise ValueError("missing_completion")
        value = parse_json(raw)
        if not isinstance(value, dict):
            raise ValueError("invalid_protocol")
        self.consume(len(raw) - self._image_echo_bytes(value))
        return value

    async def request(self, method: str, params: dict) -> dict:
        self.sequence += 1
        request_id = f"ahs-{self.sequence}"
        await self.send({"id": request_id, "method": method, "params": params})
        while True:
            message = await self.read()
            if message.get("id") == request_id and "method" not in message:
                if "error" in message or not isinstance(message.get("result"), dict):
                    raise ValueError("provider_error")
                return message["result"]
            if len(self.pending) >= _MAX_PENDING:
                raise ValueError("output_limit_exceeded")
            self.pending.append(message)

    async def next(self) -> dict:
        return self.pending.popleft() if self.pending else await self.read()

    async def drain_stderr(self) -> None:
        while data := await self.process.stderr.read(4096):
            self.consume(len(data))


class NativeCodexWorker:
    """空の jail で provider を実行し、固定された tool だけを AHS へ戻す。

    job は admission 済みの NativeAgentJob。credential は provider 環境だけに渡す。
    各 tool 呼出しは execute_tool に委ねる。再開は検証済み durable_state のみ。
    """

    def __init__(self, launcher_path: Path | None = None) -> None:
        repository = Path(__file__).resolve().parents[2] / "scripts" / "native-codex"
        installed = Path(sys.executable).parent / "harness-native-codex"
        self.launcher_path = launcher_path or (repository if repository.is_file() else installed)
        self._namespace_policy = "fixture_process" if launcher_path is not None else "private_pid"

    def resume_support(self) -> ResumeSupport:
        """tmpfs の会話を保持しないため native 再開は公開しない。"""
        return ResumeSupport(("durable_state",), "provider_session_state_not_retained")

    def resume_session_ref(self, session_id: str | None) -> None:
        """観測した thread ID は永続再開の証拠にはならない。"""
        return None

    async def execute(self, job: NativeAgentJob, cancel, execute_tool, *, on_process_started) -> NativeAgentResult:
        """provider の停止を観測して返す。停止未確認の成功は worker_lost へ落とす。"""
        usage = {"source": "unknown", "cost": None, "input_tokens": None, "output_tokens": None}
        content = b""
        messages = {}
        process = identity = stderr = operation = cancellation = broker_failure = None
        egress = None
        egress_closed = False
        egress_confirmation = "confirmed"
        confirmation = "confirmed"
        status, reason = "failed", "invalid_job"
        try:
            subscription = job.credential_name == AUTH_NAME
            if ((subscription and (job.credential_value or job.codex_auth_file is None or not job.codex_auth_identity))
                    or (not subscription and (job.credential_name != "OPENAI_API_KEY" or not job.credential_value
                                             or job.codex_auth_file is not None or job.codex_auth_identity is not None))
                    or job.base_url is not None or job.client_tool_specs
                    or job.approval_bindings or set(job.tool_refs) - {_TOOL_REF}
                    or job.resume_mode == "native" or job.provider_session_ref is not None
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
            deadline = asyncio.get_running_loop().time() + job.timeout_seconds
            if job.deadline_monotonic is not None:
                if (isinstance(job.deadline_monotonic, bool)
                        or not isinstance(job.deadline_monotonic, (int, float))
                        or not math.isfinite(job.deadline_monotonic)):
                    raise ValueError("invalid_job")
                deadline = min(deadline, job.deadline_monotonic)
            if deadline <= asyncio.get_running_loop().time():
                raise TimeoutError
            image_uris = image_data_uris(job.image_inputs)
            # 実 OAuth は broker が所有する。CLI は実行限定 capability だけを受け取る。
            credential = secrets.token_urlsafe(32) if subscription else job.credential_value
            environment = provider_environment({CAPABILITY_ENV if subscription else "OPENAI_API_KEY": credential}, provider="codex")
            config = dict(_CONFIG)
            if job.reasoning_effort is not None:
                config["model_reasoning_effort"] = job.reasoning_effort
            if subscription:
                config["model_providers.ahs_native"] = {
                    **_CONFIG["model_providers.ahs_native"], "env_key": CAPABILITY_ENV,
                    "name": "AHS ChatGPT subscription broker", "request_max_retries": 0, "stream_max_retries": 0,
                }
            rootfs = validate_rootfs(job.codex_rootfs, job.codex_rootfs_digest)
            remaining = deadline - asyncio.get_running_loop().time()
            if remaining <= 0:
                raise TimeoutError
            egress = CodexEgress(remaining, max(1048576, job.output_limit_bytes * 8),
                                 job.model, credential,
                                 _EXEC_SCHEMA if _TOOL_REF in job.tool_refs else None,
                                 auth_file=job.codex_auth_file, auth_identity=job.codex_auth_identity,
                                 authorize=job.provider_authorize, image_uris=image_uris,
                                 image_request_limit=min(32, job.max_turns + 1), reasoning_effort=job.reasoning_effort)
            socket_path = await egress.start()
            catalog = Path(egress.directory.name) / "models.json"
            catalog.write_text(json.dumps(model_catalog(job.model, images=bool(image_uris), reasoning_effort=job.reasoning_effort)))
            catalog.chmod(0o600)
            environment["AHS_NATIVE_CODEX_BINARY"] = str(job.cli_binary)
            environment["AHS_NATIVE_CODEX_ROOTFS"] = str(rootfs)
            environment["AHS_NATIVE_CODEX_ROOTFS_DIGEST"] = job.codex_rootfs_digest
            environment["AHS_NATIVE_CODEX_EGRESS_SOCKET"] = str(socket_path)
            environment["AHS_NATIVE_CODEX_MODEL_CATALOG"] = str(catalog)
            # launcher の execve で HOME/CODEX_HOME と loader を含む全 host 環境を破棄する。
            if deadline <= asyncio.get_running_loop().time():
                raise TimeoutError
            if cancel.is_set():
                return NativeAgentResult("cancelled", "cancelled", b"", "confirmed", usage)
            process = await asyncio.create_subprocess_exec(
                str(self.launcher_path), "app-server", "--listen", "stdio://",
                "--config", 'model_catalog_json="/runtime/models.json"',
                *(argument for key, value in _CONFIG.items() if isinstance(value, bool)
                  for argument in ("--config", f"{key}={json.dumps(value)}")),
                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
                env=environment, limit=job.output_limit_bytes + _PROTOCOL_OVERHEAD
                    + sum(len(uri.encode("ascii")) for uri in image_uris),
            )
            confirmation = "unconfirmed"
            identity = capture_process_identity(process.pid)
            async with asyncio.timeout_at(deadline):
                await on_process_started(process.pid)
                rpc = _Protocol(process, job.output_limit_bytes + _PROTOCOL_OVERHEAD, image_uris, job.prompt)
                stderr = asyncio.create_task(rpc.drain_stderr())
                operation = asyncio.create_task(self._run(rpc, job, cancel, execute_tool, usage, messages, config))
                cancellation = asyncio.create_task(cancel.wait())
                awaited = {operation, cancellation, stderr}
                if image_uris or job.reasoning_effort is not None:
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
        except asyncio.CancelledError:
            status, reason = "cancelled", "cancelled"
        except Exception as exc:
            # provider の例外本文には secret や project text が入り得るため保存しない。
            reason = codex_execution_failure(exc) or (str(exc) if isinstance(exc, ValueError) and str(exc) in {
                "invalid_job", "invalid_protocol", "provider_error", "missing_completion",
                "output_limit_exceeded", "turn_limit_exceeded", "tool_denied", "invalid_json_output",
            } else "provider_error")
        finally:
            tasks = [task for task in (operation, cancellation, stderr, broker_failure) if task is not None]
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
            if egress is not None and job.image_inputs and status in {"cancelled", "timeout"}:
                # 取消後は pending provider 接続も直ちに閉じ、停止待ち中の retry を許さない。
                egress_confirmation = await egress.close(job.grace_seconds)
                egress_closed = True
            if process is not None:
                if identity is not None:
                    confirmation = await stop_codex_process(identity, job.grace_seconds, self._namespace_policy)
                if process.returncode is None:
                    with contextlib.suppress(ProcessLookupError):
                        process.kill()
                try:
                    await asyncio.wait_for(process.wait(), timeout=max(0.1, job.grace_seconds))
                except TimeoutError:
                    confirmation = "unconfirmed"
            if pending:
                confirmation = "unconfirmed"
            if egress is not None and not egress_closed:
                egress_confirmation = await egress.close(job.grace_seconds)
            if egress_confirmation != "confirmed":
                confirmation = "unconfirmed"
        if not content and messages:
            content = "\n".join(messages.values()).encode()[:job.output_limit_bytes]
        if egress is not None:
            content = egress.redact(content)
            if len(content) > job.output_limit_bytes:
                content = content[:job.output_limit_bytes]
                status, reason = "failed", "output_limit_exceeded"
            if egress.failure_reason is not None and not (job.image_inputs and status in {"cancelled", "timeout"}):
                status, reason = "failed", egress.failure_reason
            elif status == "succeeded" and job.image_inputs and (egress.image_requests_completed == 0
                    or egress.image_requests_completed != egress.connections):
                # 接続開始は最初の await 前に記録される。cleanup の取消も未完要求を消せない。
                status, reason = "failed", ("image_delivery_missing" if egress.image_requests_completed == 0
                                            else "image_delivery_incomplete")
        elif job.credential_value:
            content = content.replace(job.credential_value.encode(), b"[redacted]")
        if cancel.is_set() and status == "succeeded":
            status, reason = "cancelled", "cancelled"
        if status == "succeeded" and confirmation != "confirmed":
            status, reason = "worker_lost", "worker_lost"
        return NativeAgentResult(status, reason, content, confirmation, usage)

    async def _run(self, rpc, job, cancel, execute_tool, usage, messages, config) -> bytes:
        await rpc.request("initialize", {"clientInfo": {"name": "ahs-native-codex", "version": "1"},
                                        "capabilities": {"experimentalApi": True}})
        await rpc.send({"method": "initialized"})
        thread = await rpc.request("thread/start", {
            "model": job.model, "cwd": "/tmp", "ephemeral": True, "sandbox": "read-only",
            "modelProvider": "ahs_native", "environments": [],
            "approvalPolicy": "never", "developerInstructions": (
                job.instructions + "\n\n" + _SANDBOX_EXEC_INSTRUCTIONS if _TOOL_REF in job.tool_refs else job.instructions
            ),
            "config": config, "dynamicTools": ([{
                "type": "function", "name": "sandbox_exec", "description": _SANDBOX_EXEC_DESCRIPTION,
                "inputSchema": _EXEC_SCHEMA,
            }] if _TOOL_REF in job.tool_refs else []),
        })
        if (thread.get("model") != job.model or thread.get("modelProvider") != "ahs_native"
                or job.reasoning_effort is not None and thread.get("reasoningEffort") != job.reasoning_effort):
            raise ValueError("provider_error")
        thread_id = thread["thread"]["id"]
        rpc.thread_id = thread_id
        turn = await rpc.request("turn/start", {"threadId": thread_id,
            **({"effort": job.reasoning_effort} if job.reasoning_effort is not None else {}),
            "input": [{"type": "text", "text": job.prompt},
                      *({"type": "image", "url": uri} for uri in rpc.image_uris)]})
        turn_id = turn["turn"]["id"]
        if rpc.turn_id is not None and rpc.turn_id != turn_id:
            raise ValueError("invalid_protocol")
        rpc.turn_id = turn_id
        assistant_items = set()
        tool_calls = {}
        semantic_calls = {}
        response_body = _AssistantResponse()
        tool_bytes = 0
        while True:
            message = await rpc.next()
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
                        if tool_bytes > job.output_limit_bytes:
                            raise ValueError("output_limit_exceeded")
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
                if item.get("type") == "agentMessage":
                    assistant_items.add(item["id"])
                    if len(assistant_items) + len(semantic_calls) > job.max_turns:
                        raise ValueError("turn_limit_exceeded")
                    if method == "item/completed":
                        value = item.get("text", "")
                        if not isinstance(value, str):
                            raise ValueError("invalid_protocol")
                        response_body.add_item(AgentMessageThreadItem.model_validate(item), completed=True)
                        messages[item["id"]] = value
                        if sum(len(text.encode()) for text in messages.values()) + tool_bytes > job.output_limit_bytes:
                            raise ValueError("output_limit_exceeded")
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
                if params.get("turn", {}).get("status") != "completed":
                    raise ValueError("provider_error")
                final, _ = response_body.final_response()
                if not final:
                    raise ValueError("missing_completion")
                text = (final.replace(job.credential_value, "[redacted]") if job.credential_value else final).encode()
                if len(text) + tool_bytes > job.output_limit_bytes:
                    raise ValueError("output_limit_exceeded")
                if job.output_contract == "json":
                    text = _extract_json_object(text)
                    if text is None:
                        raise ValueError("invalid_json_output")
                return text
            elif method == "error" and not params.get("willRetry", False):
                raise ValueError("provider_error")

    @staticmethod
    def _emit(job, event) -> None:
        for callback in (job.activity_event, job.progress_event):
            if callback is not None:
                callback(event)
