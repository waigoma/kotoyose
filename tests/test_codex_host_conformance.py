"""Opt-in host gate: pinned real CLI, real workspace-write/bwrap/systemd, synthetic subscription upstream.

Never enable in a restricted executor or with live provider/auth data. The rootfs
must be a separately reviewed artifact. These tests do not build or deploy it.
"""

import asyncio
import json
import os
from pathlib import Path
from unittest.mock import AsyncMock

import pytest

from harness.native_codex import NativeCodexWorker
from harness.codex_process_stop import _children
from harness.process_identity import capture_process_identity
from tests.test_codex_host_coding import job
from tests.codex_subscription_fixture import subscription_job
from tests import codex_fake_api

BINARY = os.environ.get("HARNESS_CODEX_CONFORMANCE_BINARY")
ROOTFS = os.environ.get("HARNESS_CODEX_HOST_ROOTFS")
DIGEST = os.environ.get("HARNESS_CODEX_HOST_ROOTFS_DIGEST")
ENABLED = os.environ.get("HARNESS_CODEX_HOST_CODING_TESTS") == "1" and BINARY and ROOTFS and DIGEST
pytestmark = pytest.mark.skipif(not ENABLED, reason="Separately approved Linux host, pinned CLI/rootfs and user systemd required")


def builtin_response(index, calls, **kwargs):
    if index > len(calls):
        return ORIGINAL_RESPONSE(index, False, answer="fixture answer")
    name, arguments = calls[index - 1]
    item = {"id": f"tool-{index}", "call_id": f"call-{index}", "type": "function_call", "name": name,
            "arguments": json.dumps(arguments)}
    if name == "apply_patch":
        item.update(type="custom_tool_call", input=arguments)
        item.pop("arguments")
    events = [{"type": "response.created", "response": {"id": f"resp-{index}", "status": "in_progress", "output": []}},
              {"type": "response.output_item.added", "output_index": 0, "item": item},
              {"type": "response.output_item.done", "output_index": 0, "item": item},
              {"type": "response.completed", "response": {"id": f"resp-{index}", "status": "completed", "output": [],
                 "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}}}]
    return "".join("event: " + event["type"] + "\ndata: " + json.dumps(event) + "\n\n" for event in events).encode()


ORIGINAL_RESPONSE = codex_fake_api.response


def host_job(tmp_path, **overrides):
    return job(tmp_path, **{"cli_binary": Path(BINARY), "codex_rootfs": Path(ROOTFS), "codex_rootfs_digest": DIGEST,
                           "timeout_seconds": 15, "grace_seconds": 1, "max_turns": 12,
                           **subscription_job(tmp_path), **overrides})


async def test_real_cli_patch_shell_single_workspace_and_no_other_repo(tmp_path, monkeypatch):
    sibling = tmp_path / "other-repository-secret"
    sibling.write_text("must stay outside jail")
    script = ("from pathlib import Path; import os; "
              f"assert not Path({str(sibling)!r}).exists(); "
              "assert not any(k in os.environ for k in ('OPENAI_API_KEY','AHS_CODEX_BROKER_CAPABILITY','GH_TOKEN')); "
              "assert Path('/workspace/marker.txt').read_text() == 'edited\\n'; "
              "Path('/workspace/checked.txt').write_text('ok')")
    import shlex
    calls = [("apply_patch", "*** Begin Patch\n*** Add File: marker.txt\n+edited\n*** End Patch\n"),
             ("exec_command", {"cmd": "/usr/bin/python3 -I -S -c " + shlex.quote(script),
                               "workdir": "/workspace", "shell": "/bin/bash", "login": False,
                               "yield_time_ms": 1000, "max_output_tokens": 1024})]
    monkeypatch.setattr(codex_fake_api, "response", lambda index, tool, **kwargs: builtin_response(index, calls))
    docker = AsyncMock(side_effect=AssertionError("coding must not dispatch Docker"))
    async with codex_fake_api.fake_api(monkeypatch, tool=True) as requests:
        result = await NativeCodexWorker().execute(host_job(tmp_path), asyncio.Event(), docker, on_process_started=AsyncMock())
    assert (result.status, result.stop_confirmation) == ("succeeded", "confirmed"), result
    assert (tmp_path / "workspace/checked.txt").read_text() == "ok"
    assert len(requests) == 3 and sibling.read_text() == "must stay outside jail"
    assert all(b"host: chatgpt.com" in header for header, _ in requests)
    docker.assert_not_awaited()


async def test_real_cancel_stops_detached_provider_descendants(tmp_path, monkeypatch):
    import shlex
    script = ("import os,signal,time; from pathlib import Path; "
              "pid=os.fork(); os.setsid() if pid == 0 else None; signal.signal(signal.SIGTERM,signal.SIG_IGN); "
              "Path('/workspace/started-'+str(os.getpid())).write_text(str(pid)); time.sleep(120)")
    calls = [("exec_command", {"cmd": "/usr/bin/python3 -I -S -c " + shlex.quote(script), "workdir": "/workspace",
                               "shell": "/bin/bash", "login": False, "yield_time_ms": 1000, "max_output_tokens": 1024})]
    monkeypatch.setattr(codex_fake_api, "response", lambda index, tool, **kwargs: builtin_response(index, calls))
    cancel = asyncio.Event()
    owner = {}
    async def started(pid, *, scope_identity):
        owner["identity"] = capture_process_identity(pid)
        owner["scope"] = scope_identity
        from harness.native_worker import _safe_cgroup_path
        group = _safe_cgroup_path(scope_identity["control_group"])
        assert group is not None
        assert (group / "memory.max").read_text().strip() == str(128 * 1024 * 1024)
        assert (group / "memory.swap.max").read_text().strip() == "0"
        assert (group / "pids.max").read_text().strip() == "32"
        quota, period = (group / "cpu.max").read_text().split()
        assert int(quota) / int(period) == .5
    async with codex_fake_api.fake_api(monkeypatch, tool=True):
        task = asyncio.create_task(NativeCodexWorker().execute(host_job(tmp_path), cancel, AsyncMock(), on_process_started=started))
        async with asyncio.timeout(10):
            while len(list((tmp_path / "workspace").glob("started-*"))) < 2:
                if task.done():
                    pytest.fail(f"provider ended before descendant fixture: {task.result()}")
                await asyncio.sleep(.02)
        children = _children(owner["identity"])
        cancel.set()
        result = await asyncio.wait_for(task, 10)
    assert (result.status, result.stop_confirmation) == ("cancelled", "confirmed"), result
    assert children and owner["scope"]["inode"] > 0
    for child in children:
        with pytest.raises((RuntimeError, ValueError)):
            capture_process_identity(child.pid)
