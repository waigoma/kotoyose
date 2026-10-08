"""課金 provider を呼ばず、Codex jail・tool・停止の境界を検証する。"""

import asyncio
from dataclasses import replace
import json
import shutil
from pathlib import Path
import subprocess
from unittest.mock import AsyncMock, Mock

import pytest

from harness.config import HarnessConfig, ModelPreset
from harness.execution_jobs import WorkerResult
from harness.execution_resources import NativeRuntimeProfile, NativeExecutionConfig, resolve_agent_model, agent_execution_mode
from harness.native_codex import NativeCodexWorker
from harness.provider_jail import provider_environment, build_jail_command
from tests.test_native_claude import _job


@pytest.fixture
def provider(tmp_path):
    # 真の process / pipe を使い、固定 protocol transcript を provider として再生する。
    launcher = tmp_path / "fake-provider"
    launcher.write_text('''#!/usr/bin/python3
import json,sys,time
def emit(value):
 print(json.dumps(value),flush=True)
def notify(method,params):
 emit({'method':method,'params':params})
for line in sys.stdin:
 m=json.loads(line); method=m.get('method'); p=m.get('params',{})
 if method=='initialize':emit({'id':m['id'],'result':{'userAgent':'fake'}})
 elif method=='thread/start':
  mode=p['developerInstructions']
  assert p['sandbox']=='read-only' and p['ephemeral'] and p['approvalPolicy']=='never'
  assert p['config']['features.shell_tool'] is False
  emit({'id':m['id'],'result':{'thread':{'id':'thread'}}})
 elif method=='turn/start':
  emit({'id':m['id'],'result':{'turn':{'id':'turn'}}})
  if mode=='hang':time.sleep(60)
  elif mode=='missing':sys.exit(0)
  elif mode=='approval':emit({'id':'call','method':'item/commandExecution/requestApproval','params':{'threadId':'thread','turnId':'turn'}})
  elif mode in ['tool-method','tool-mutated']:
   p={'threadId':'thread','turnId':'turn','tool':'sandbox_exec','arguments':{'argv':['true'],'cwd':'.'}}
   emit({'id':'call','method':'item/tool/call','params':p})
   if mode=='tool-mutated':p['arguments']['argv']=['false']
   emit({'id':'call','method':'item/commandExecution/requestApproval' if mode=='tool-method' else 'item/tool/call','params':p})
  elif mode in ['tool-loop','tool-replay']:
   for n in range(3):emit({'id':'call' if mode=='tool-replay' else str(n),'method':'item/tool/call','params':{'threadId':'thread','turnId':'turn','tool':'sandbox_exec','arguments':{'argv':['true'],'cwd':'.'}}})
   notify('item/completed',{'threadId':'thread','turnId':'turn','item':{'type':'agentMessage','id':'a','text':'answer'}})
   notify('turn/completed',{'threadId':'thread','turn':{'id':'turn','status':'completed'}})
  elif mode in ['tool','foreign','bad-cwd','tool-unconfirmed']:
   emit({'id':'call','method':'item/tool/call','params':{'threadId':'foreign' if mode=='foreign' else 'thread','turnId':'turn','tool':'sandbox_exec','arguments':{'argv':['sh','-c','test -z "${OPENAI_API_KEY+x}" && test -z "${GH_TOKEN+x}" && test ! -e /home/user && test ! -e /etc/codex && ! grep -q eth0 /proc/net/dev && printf ok > marker'],'cwd':'../outside' if mode=='bad-cwd' else '.'}}})
  else:
   count=4 if mode=='turns' else 1
   for n in range(count):notify('item/completed',{'threadId':'thread','turnId':'turn','item':{'type':'agentMessage','id':str(n),'phase':'commentary' if mode=='commentary' else 'final_answer','text':'x'*2000 if mode=='overflow' else ('not json' if mode=='invalid-json' else 'answer')}})
   notify('thread/tokenUsage/updated',{'threadId':'thread','turnId':'turn','tokenUsage':{'total':{'inputTokens':7,'outputTokens':5}}})
   notify('turn/completed',{'threadId':'thread','turn':{'id':'turn','status':'failed' if mode=='failed' else 'completed'}})
 elif method is None and m.get('id')=='call' and mode not in ['tool-loop','tool-replay','tool-method','tool-mutated']:
  assert ('error' in m) or m['result']['success'] == (mode=='tool')
  notify('item/completed',{'threadId':'thread','turnId':'turn','item':{'type':'agentMessage','id':'a','text':'answer'}})
  notify('turn/completed',{'threadId':'thread','turn':{'id':'turn','status':'completed'}})
''')
    launcher.chmod(0o700)
    return NativeCodexWorker(launcher)


def job(tmp_path, mode="answer", **values):
    return _job(tmp_path, **{"model": "gpt-6-luna", "credential_name": "OPENAI_API_KEY", "instructions": mode,
                            "cli_binary": Path("/usr/bin/sh"), **values})


async def run(provider, tmp_path, mode="answer", **values):
    callback = AsyncMock(return_value=WorkerResult("succeeded", 0, b"ok", b"", "confirmed", "done"))
    result = await provider.execute(job(tmp_path, mode, **values), asyncio.Event(), callback,
                                    on_process_started=AsyncMock())
    return result, callback


async def test_transcript_completes_with_reported_tokens_and_observed_stop(provider, tmp_path):
    result, callback = await run(provider, tmp_path)
    assert (result.status, result.content, result.stop_confirmation) == ("succeeded", b"answer", "confirmed")
    assert result.usage == {"source": "reported", "cost": None, "input_tokens": 7, "output_tokens": 5}
    callback.assert_not_awaited()


async def test_workspace_tool_uses_the_admitted_callback(provider, tmp_path):
    result, callback = await run(provider, tmp_path, "tool", tool_refs=("builtin:sandbox-exec@1",))
    assert result.status == "succeeded"
    callback.assert_awaited_once_with(("sh", "-c", 'test -z "${OPENAI_API_KEY+x}" && test -z "${GH_TOKEN+x}" && test ! -e /home/user && test ! -e /etc/codex && ! grep -q eth0 /proc/net/dev && printf ok > marker'), ".")


@pytest.mark.skipif(shutil.which("bwrap") is None, reason="Real provider jail requires bwrap")
async def test_real_codex_launcher_protocol_roundtrip(provider, tmp_path):
    callback = AsyncMock(return_value=WorkerResult("succeeded", 0, b"ok", b"", "confirmed", "done"))
    result = await NativeCodexWorker().execute(
        job(tmp_path, "tool", cli_binary=provider.launcher_path, tool_refs=("builtin:sandbox-exec@1",)),
        asyncio.Event(), callback, on_process_started=AsyncMock(),
    )
    assert (result.status, result.stop_confirmation) == ("succeeded", "confirmed")
    callback.assert_awaited_once()


async def test_failed_output_is_retained_as_evidence(provider, tmp_path):
    result, _ = await run(provider, tmp_path, "failed")
    assert result.status == "failed" and result.content == b"answer"


async def test_commentary_only_is_evidence_and_cannot_succeed(provider, tmp_path):
    result, _ = await run(provider, tmp_path, "commentary")
    assert (result.status, result.reason, result.content) == ("failed", "missing_completion", b"answer")


async def test_turn_budget_stops_repeated_tools_before_new_dispatch(provider, tmp_path):
    result, callback = await run(provider, tmp_path, "tool-loop", max_turns=1, tool_refs=("builtin:sandbox-exec@1",))
    assert (result.status, result.reason) == ("failed", "turn_limit_exceeded")
    assert callback.await_count == 1


async def test_duplicate_tool_rpc_does_not_repeat_an_effect(provider, tmp_path):
    result, callback = await run(provider, tmp_path, "tool-replay", tool_refs=("builtin:sandbox-exec@1",))
    assert result.status == "succeeded"
    assert callback.await_count == 1


@pytest.mark.parametrize("mode", ["tool-method", "tool-mutated"])
async def test_changed_rpc_method_or_arguments_cannot_reuse_cached_success(provider, tmp_path, mode):
    result, callback = await run(provider, tmp_path, mode, tool_refs=("builtin:sandbox-exec@1",))
    assert (result.status, result.reason) == ("failed", "invalid_protocol")
    assert callback.await_count == 1


@pytest.mark.parametrize("mode", ["foreign", "bad-cwd", "tool"])
async def test_unscoped_tool_is_denied_before_any_operation(provider, tmp_path, mode):
    result, callback = await run(provider, tmp_path, mode,
                                 tool_refs=("builtin:sandbox-exec@1",) if mode != "tool" else ())
    assert result.stop_confirmation == "confirmed"
    callback.assert_not_awaited()


@pytest.mark.parametrize("mode,reason", [
    ("missing", "missing_completion"), ("failed", "provider_error"), ("overflow", "output_limit_exceeded"),
    ("turns", "turn_limit_exceeded"), ("invalid-json", "invalid_json_output"), ("approval", "tool_denied"),
])
async def test_incomplete_over_budget_and_builtin_requests_cannot_succeed(provider, tmp_path, mode, reason):
    result, callback = await run(provider, tmp_path, mode, output_contract="json" if mode == "invalid-json" else "text")
    assert (result.status, result.reason, result.stop_confirmation) == ("failed", reason, "confirmed")
    callback.assert_not_awaited()


async def test_cancel_and_deadline_stop_the_provider(provider, tmp_path):
    cancel = asyncio.Event()
    started = asyncio.Event()

    async def observe(pid):
        started.set()

    task = asyncio.create_task(provider.execute(job(tmp_path, "hang"), cancel, AsyncMock(), on_process_started=observe))
    await started.wait()
    cancel.set()
    result = await task
    assert (result.status, result.stop_confirmation) == ("cancelled", "confirmed")
    result, _ = await run(provider, tmp_path, "hang", timeout_seconds=0.05)
    assert (result.status, result.stop_confirmation) == ("timeout", "confirmed")


async def test_unconfirmed_workspace_stop_never_becomes_success(provider, tmp_path):
    callback = AsyncMock(return_value=WorkerResult("succeeded", 0, b"", b"", "unconfirmed", "unknown"))
    cancel = asyncio.Event()
    result = await provider.execute(job(tmp_path, "tool-unconfirmed", tool_refs=("builtin:sandbox-exec@1",)),
                                    cancel, callback, on_process_started=AsyncMock())
    assert result.status != "succeeded" and cancel.is_set()


@pytest.mark.parametrize("values", [{"resume_mode": "native"}, {"provider_session_ref": "old"},
                                    {"base_url": "https://host.invalid"}, {"tool_refs": ("external",)}])
async def test_unsupported_job_stops_before_process_start(provider, tmp_path, values):
    started = AsyncMock()
    result = await provider.execute(job(tmp_path, **values), asyncio.Event(), AsyncMock(), on_process_started=started)
    assert (result.status, result.reason) == ("failed", "invalid_job")
    started.assert_not_awaited()


def test_no_native_session_claim_for_disposable_codex_state(provider):
    assert provider.resume_support().modes == ("durable_state",)
    assert provider.resume_session_ref("observed-id") is None


def test_codex_environment_is_exact_and_cannot_inherit_host_state():
    environment = provider_environment({"OPENAI_API_KEY": "fake", "HOME": "/host", "CODEX_HOME": "/host-config",
                                        "OPENAI_BASE_URL": "https://host.invalid", "LD_PRELOAD": "/host.so",
                                        "CLAUDE_CODE_OAUTH_TOKEN": "other-provider", "GH_TOKEN": "host"}, provider="codex")
    assert set(environment) == {"OPENAI_API_KEY", "PATH", "HOME", "LANG", "CODEX_HOME"}
    assert environment["HOME"] == "/home/ahs" and environment["CODEX_HOME"] == "/home/ahs/.codex"


@pytest.mark.skipif(shutil.which("bwrap") is None, reason="Real provider jail requires bwrap")
def test_real_provider_jail_hides_host_config_and_workspace(tmp_path):
    command = build_jail_command(Path("/usr/bin/sh"), ["-c", '''
test "$OPENAI_API_KEY" = fake && test "$CODEX_HOME" = /home/ahs/.codex &&
test ! -e /home/user && test ! -e /workspace && test ! -e /etc/codex &&
test -z "${GH_TOKEN+x}" && test -z "${ANTHROPIC_API_KEY+x}"
'''], provider="codex")
    result = subprocess.run(command, env=provider_environment({"OPENAI_API_KEY": "fake"}, provider="codex"),
                            capture_output=True, timeout=10)
    assert result.returncode == 0, result.stderr


def test_codex_launcher_without_bwrap_refuses_host_fallback(monkeypatch):
    from harness import codex_provider_jail
    monkeypatch.setenv("AHS_NATIVE_CODEX_BINARY", "/usr/bin/sh")
    monkeypatch.setenv("OPENAI_API_KEY", "fake")
    monkeypatch.setattr(codex_provider_jail.shutil, "which", lambda name: None)
    execve = Mock(side_effect=RuntimeError("host_exec_called"))
    monkeypatch.setattr(codex_provider_jail.os, "execve", execve)
    with pytest.raises(RuntimeError, match="bubblewrap"):
        codex_provider_jail.main()
    execve.assert_not_called()


def test_only_explicit_sandbox_mapping_changes_codex_alias_execution(tmp_path):
    profile = NativeRuntimeProfile(provider="codex", model="gpt-6-luna", cli_binary=Path("/usr/bin/sh"),
                                   credential_mode="environment", credential_env="FIXTURE_CODEX_TOKEN",
                                   credential_name="OPENAI_API_KEY")
    config = HarnessConfig(models={"normal": ModelPreset(provider="codex", model="gpt-6-luna"),
                                   "automatic": ModelPreset(provider="codex", model="gpt-6-luna",
                                                            codex={"sandbox": "danger-full-access"})})
    settings = NativeExecutionConfig(schema_version="1", image_id="sha256:" + "a" * 64,
        callers={"fixture": {"token_env": "FIXTURE_CALLER_TOKEN", "workspace_roots": [tmp_path],
                            "agent_models": ["automatic"], "env_keys": [], "provenance": ["project"],
                            "max_seconds": 10, "max_memory_bytes": 64*1024*1024, "max_pids": 10,
                            "max_cpus": 1, "max_concurrent": 1}},
        runtime_profiles={"reviewed": profile}, agent_sandbox_profiles={"automatic": "reviewed"}, agent_cli_binary=None)
    assert resolve_agent_model("automatic", settings, config=config) == profile
    assert agent_execution_mode("automatic", settings, config=config) == "sandbox"
    assert agent_execution_mode("normal", settings, config=config) == "host"
    config.models["automatic"].model = "other"
    assert agent_execution_mode("automatic", settings, config=config) is None


@pytest.mark.parametrize("values", [{"credential_mode": "runtime_managed", "credential_env": None},
                                    {"credential_name": "ANTHROPIC_API_KEY"}, {"base_url": "https://host.invalid"}])
def test_codex_profile_rejects_implicit_auth_and_endpoint(values):
    with pytest.raises(ValueError):
        NativeRuntimeProfile(**{"provider": "codex", "model": "gpt-6-luna", "cli_binary": "/usr/bin/sh",
                               "credential_mode": "environment", "credential_env": "FIXTURE_CODEX_TOKEN",
                               "credential_name": "OPENAI_API_KEY", **values})
