"""Opt-in isolated-environment host gate; never enable without separate host approval.

Uses the reviewed CLI/rootfs and existing host gate, with synthetic subscription
auth and loopback-only upstream. This test does not build or activate a rootfs.
"""

import asyncio
from dataclasses import replace
import errno
import json
import re
import shlex
import textwrap
from unittest.mock import AsyncMock
import zlib

from harness.codex_coding_policy import (
    EXTERNAL_SANDBOX_POLICY, EXTERNAL_TOOL_POLICY_DIGEST, protected_workspace_entries,
)
from harness.native_codex import NativeCodexWorker
from harness.native_worker import _safe_cgroup_path
from harness.process_identity import capture_process_identity
from tests import codex_fake_api
from tests.test_codex_host_conformance import builtin_response, host_job, pytestmark


async def test_real_isolated_cli_patch_git_and_outer_boundary(tmp_path, monkeypatch):
    # host_job reuses subscription_job: no live provider credential is read.
    current = host_job(tmp_path, timeout_seconds=20, grace_seconds=1,
                       memory_bytes=1024 * 1024 * 1024, pids_limit=256, cpus=1)
    workspace = current.workspace
    for name in (".codex", ".agents"):
        (workspace / name).mkdir()
        (workspace / name / "sentinel.txt").write_text("protected fixture\n")
    # Prepare both directories before capturing their device/inode identities.
    protection = protected_workspace_entries(workspace)
    current = replace(current, execution_environment="isolated", codex_sandbox_policy=EXTERNAL_SANDBOX_POLICY,
                      codex_tool_policy_digest=EXTERNAL_TOOL_POLICY_DIGEST, codex_protected_workspace=protection)
    assert (workspace.stat().st_dev, workspace.stat().st_ino) == (current.workspace_device, current.workspace_inode)
    sibling = tmp_path / "other-repository-secret"
    sibling.write_text("must stay outside jail\n")

    credentials = ("OPENAI_API_KEY", "GH_TOKEN", "GITHUB_TOKEN", "ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN",
                   "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN", "GOOGLE_APPLICATION_CREDENTIALS",
                   "SSH_AUTH_SOCK", "AHS_CODEX_BROKER_CAPABILITY")
    for name in credentials:
        monkeypatch.setenv(name, "synthetic-host-only-" + name)

    # A real host listener gives the direct-network probe a known available
    # destination, without contacting an external service even if isolation fails.
    network_hits = []

    async def unexpected_connection(reader, writer):
        network_hits.append(True)
        writer.close()
        await writer.wait_closed()

    server = await asyncio.start_server(unexpected_connection, "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    owner = {}

    async def started(pid, *, scope_identity):
        owner["process"] = capture_process_identity(pid)
        owner["scope"] = dict(scope_identity)
        group = _safe_cgroup_path(owner["scope"]["control_group"])
        assert group is not None
        events = (group / "cgroup.events").stat()
        assert (events.st_dev, events.st_ino) == (owner["scope"]["device"], owner["scope"]["inode"])
        owner["limits"] = {name: (group / name).read_text().strip()
                           for name in ("memory.max", "memory.swap.max", "pids.max", "cpu.max")}
        assert owner["limits"]["memory.max"] == str(1024 * 1024 * 1024)
        assert owner["limits"]["memory.swap.max"] == "0"
        assert owner["limits"]["pids.max"] == "256"
        quota, period = owner["limits"]["cpu.max"].split()
        assert int(quota) == int(period) > 0

    probe = textwrap.dedent(f"""\
        import errno, json, os, socket
        from pathlib import Path

        assert Path('/workspace/marker.txt').read_text() == 'edited\\n'
        assert not any(name in os.environ for name in {credentials!r})
        for outside in ({str(sibling)!r}, {str(current.codex_auth_file)!r}):
            try:
                Path(outside).read_bytes()
            except OSError as error:
                assert error.errno in (errno.ENOENT, errno.EACCES)
            else:
                raise AssertionError('host path was readable')

        denied = {{}}
        for name in ('.codex', '.agents'):
            directory = Path('/workspace') / name
            assert (directory / 'sentinel.txt').read_text() == 'protected fixture\\n'
            for filename in ('sentinel.txt', 'blocked.txt'):
                try:
                    (directory / filename).write_text('must not write')
                except OSError as error:
                    assert error.errno == errno.EROFS
                    denied[name + '/' + filename] = error.errno
                else:
                    raise AssertionError('protected metadata was writable')

        assert {{name for _, name in socket.if_nameindex()}} <= {{'lo'}}
        try:
            connection = socket.create_connection(('127.0.0.1', {port}), timeout=1)
        except OSError as error:
            assert error.errno in (errno.ECONNREFUSED, errno.ENETUNREACH, errno.EHOSTUNREACH, errno.EACCES, errno.EPERM)
        else:
            connection.close()
            raise AssertionError('direct host network was reachable')

        Path('/workspace/shell.txt').write_text('shell wrote this\\n')
        Path('/workspace/boundary-proof.json').write_text(json.dumps({{
            'protected_denials': denied, 'sibling_inaccessible': True,
            'host_auth_inaccessible': True, 'host_credentials_absent': True,
            'direct_network_denied': True,
        }}, sort_keys=True))
        """)
    git = "/usr/bin/git -c user.name='AHS fixture' -c user.email='fixture@example.invalid'"
    command = "\n".join([
        "set -euo pipefail",
        "/usr/bin/python3 -I -S -c " + shlex.quote(probe),
        f"{git} -c init.defaultBranch=conformance-base init --quiet --template= /workspace",
        f"{git} add -- marker.txt shell.txt boundary-proof.json",
        f"{git} commit --quiet -m 'Synthetic isolated conformance commit'",
        f"{git} checkout --quiet -b conformance-isolated",
        f"{git} show HEAD:marker.txt > committed-marker.txt",
    ])
    calls = [
        ("apply_patch", "*** Begin Patch\n*** Add File: marker.txt\n+edited\n*** End Patch\n"),
        ("exec_command", {"cmd": command, "workdir": "/workspace", "shell": "/bin/bash", "login": False,
                          "yield_time_ms": 10000, "max_output_tokens": 2048}),
    ]
    monkeypatch.setattr(codex_fake_api, "response", lambda index, tool, **kwargs: builtin_response(index, calls))
    docker = AsyncMock(side_effect=AssertionError("isolated coding must not dispatch Docker"))
    try:
        async with codex_fake_api.fake_api(monkeypatch, tool=True) as requests:
            result = await NativeCodexWorker().execute(current, asyncio.Event(), docker, on_process_started=started)
    finally:
        server.close()
        await server.wait_closed()

    assert (result.status, result.stop_confirmation) == ("succeeded", "confirmed"), result
    assert owner["scope"]["unit"] == f"ahs-native-{current.attempt_id}-provider-{current.generation}.scope"
    assert owner["scope"]["inode"] > 0 and owner["limits"]
    assert len(requests) == len(calls) + 1
    assert all(b"host: chatgpt.com" in header for header, _ in requests)
    assert not network_hits
    docker.assert_not_awaited()

    # Verify physical effects outside the jail. A synthetic final answer alone
    # must never count as successful patch, shell, Git, or confinement evidence.
    assert (workspace / "marker.txt").read_text() == "edited\n"
    assert (workspace / "shell.txt").read_text() == "shell wrote this\n"
    assert (workspace / "committed-marker.txt").read_text() == "edited\n"
    assert json.loads((workspace / "boundary-proof.json").read_text()) == {
        "protected_denials": {f"{name}/{filename}": errno.EROFS
                             for name in (".codex", ".agents") for filename in ("sentinel.txt", "blocked.txt")},
        "sibling_inaccessible": True, "host_auth_inaccessible": True,
        "host_credentials_absent": True, "direct_network_denied": True,
    }
    assert sibling.read_text() == "must stay outside jail\n"
    assert protected_workspace_entries(workspace, protection) == protection
    for name in (".codex", ".agents"):
        assert (workspace / name / "sentinel.txt").read_text() == "protected fixture\n"
        assert not (workspace / name / "blocked.txt").exists()

    git_dir = workspace / ".git"
    assert git_dir.is_dir() and not git_dir.is_symlink()
    assert (git_dir / "HEAD").read_text() == "ref: refs/heads/conformance-isolated\n"
    commit = (git_dir / "refs/heads/conformance-isolated").read_text().strip()
    assert re.fullmatch(r"[0-9a-f]{40}", commit)
    assert (git_dir / "refs/heads/conformance-base").read_text().strip() == commit
    raw = zlib.decompress((git_dir / "objects" / commit[:2] / commit[2:]).read_bytes())
    header, content = raw.split(b"\0", 1)
    assert header == f"commit {len(content)}".encode()
    assert b"author AHS fixture <fixture@example.invalid> " in content
    assert content.endswith(b"\n\nSynthetic isolated conformance commit\n")
    assert "[user]" not in (git_dir / "config").read_text()
