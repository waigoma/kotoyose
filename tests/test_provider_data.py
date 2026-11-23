"""Stage C1: data declarations, host delivery, child approval, and a fake CLI."""

from __future__ import annotations

import asyncio
import hashlib
import json
import os
import stat
import subprocess
import sys
import time
from pathlib import Path

import pytest
from fastapi.testclient import TestClient

from kotoyose.app import app
from kotoyose.child_client import ChildRejected, child_session, enroll_child
from kotoyose.child_protocol import decode_frame, encode_frame
from kotoyose.child_server import ChildHub
from kotoyose.child_turn import ChildTurnError, _build_runtime, _prepare
from kotoyose.cli_install_spec import platform_key
from kotoyose.provider_data import parse_declaration, parse_offers, validate_catalog
from kotoyose.provider_data_child import (
    approve,
    host_fingerprint,
    offered,
    preview,
    revoke,
    store_offers,
    use_approved,
)
from kotoyose.provider_data_host import host_catalog, reload_catalog, upload_declaration
from kotoyose.provider_data_runtime import (
    DeclarationRejected,
    data_env,
    install_local,
    operation,
)
from kotoyose.print_cli_profiles import get_print_cli_profile

_FINGERPRINT = "ab" * 32
_OTHER_FINGERPRINT = "cd" * 32


@pytest.fixture(autouse=True)
def isolated_data_dir(monkeypatch, tmp_path):
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "xdg"))
    reload_catalog()
    yield
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "empty-xdg"))
    reload_catalog()


def _declaration(platform: str | None = None, **changes) -> bytes:
    key = platform or "linux-x64"
    body = {
        "schema": "kotoyose.provider-data/1",
        "identity": {
            "id": "fake-cli", "profile_id": "fake-cli",
            "display_name": "Fake CLI", "publisher": "Example",
        },
        "driver": {"id": "cli.acp", "contract_version": 1},
        "platforms": {
            key: {
                "max_capability": "read",
                "install": {
                    "version": "1.0.0",
                    "urls": ["https://example.com/fake-cli"],
                    "sha256": "ab" * 32,
                    "format": "raw",
                    "binary": "fake-cli",
                },
            },
        },
        "connection_kinds": ["subscription"],
        "network": {"download_hosts": ["example.com"], "login_hosts": [], "runtime_hosts": []},
        "operations": {
            "login": {"argv": ["login"], "timeout_seconds": 30},
            "status": {"argv": ["status"], "timeout_seconds": 15},
        },
        "acp": {"argv": ["acp", "--model", "{model}"], "placeholders": ["model"]},
    }
    for key_name, value in changes.items():
        body[key_name] = value
    return json.dumps(body, separators=(",", ":")).encode()


def _mutate(raw: bytes, *path, value) -> bytes:
    body = json.loads(raw)
    cursor = body
    for key in path[:-1]:
        cursor = cursor[key]
    cursor[path[-1]] = value
    return json.dumps(body, separators=(",", ":")).encode()


def test_schema_accepts_a_read_only_declaration_and_rejects_everything_else():
    accepted = parse_declaration(_declaration())
    assert accepted.id == "fake-cli"
    assert accepted.sha256 == hashlib.sha256(_declaration()).hexdigest()
    assert accepted.driver == "cli.acp"
    assert accepted.commands("linux-x64")[0]["argv"] == ["fake-cli", "--version"]
    env = data_env()
    assert "PATH" not in env
    assert not any("KEY" in key or "TOKEN" in key or "SECRET" in key for key in env)

    rejected = [
        ("external package schema", _mutate(_declaration(), "schema", value="kotoyose.provider/1"), "schema"),
        ("shell argv", _mutate(_declaration(), "acp", value={"argv": ["bash", "-c", "{model}"], "placeholders": ["model"]}), "shell"),
        ("script suffix", _mutate(_declaration(), "operations", value={
            "login": {"argv": ["login.py"], "timeout_seconds": 30},
            "status": {"argv": ["status"], "timeout_seconds": 15},
        }), "script"),
        ("credential token", _mutate(_declaration(), "operations", value={
            "login": {"argv": ["api-key"], "timeout_seconds": 30},
            "status": {"argv": ["status"], "timeout_seconds": 15},
        }), "credential"),
        ("home override", _mutate(_declaration(), "operations", value={
            "login": {"argv": ["HOME"], "timeout_seconds": 30},
            "status": {"argv": ["status"], "timeout_seconds": 15},
        }), "shell"),
        ("undeclared placeholder", _mutate(_declaration(), "acp", value={
            "argv": ["acp", "--model", "{model}"], "placeholders": ["cwd"],
        }), "placeholder"),
        ("brace placeholder", _mutate(_declaration(), "acp", value={
            "argv": ["acp", "--model", "{cwd}"], "placeholders": ["model"],
        }), "shell"),
        ("http artifact", _mutate(_declaration(), "platforms", value={
            "linux-x64": {"max_capability": "read", "install": {
                "version": "1.0.0", "urls": ["http://example.com/fake-cli"],
                "sha256": "ab" * 32, "format": "raw", "binary": "fake-cli",
            }},
        }), "HTTPS"),
        ("undeclared host", _mutate(_declaration(), "platforms", value={
            "linux-x64": {"max_capability": "read", "install": {
                "version": "1.0.0", "urls": ["https://evil.example/fake-cli"],
                "sha256": "ab" * 32, "format": "raw", "binary": "fake-cli",
            }},
        }), "declared host"),
        ("unknown driver", _mutate(_declaration(), "driver", value={"id": "made.up", "contract_version": 1}), "driver"),
        ("http driver", _mutate(_declaration(), "driver", value={"id": "openai.chat", "contract_version": 1}), "driver"),
        ("unknown field", _declaration()[:-1] + b',"shell":"bash"}', "unknown"),
        ("duplicate key", b'{"schema":"kotoyose.provider-data/1","schema":"kotoyose.provider-data/1"}', "duplicate"),
    ]
    for name, raw, match in rejected:
        with pytest.raises(ValueError, match=match):
            parse_declaration(raw)
    shadowed = parse_declaration(_mutate(_declaration(), "identity", value={
        "id": "agy", "profile_id": "fake-cli", "display_name": "Fake", "publisher": "Example",
    }))
    with pytest.raises(ValueError, match="collision"):
        validate_catalog([shadowed])


def test_host_loader_and_admin_api_keep_auth_and_the_last_valid_catalog(monkeypatch, tmp_path):
    raw = _declaration()
    upload_declaration(raw)
    assert host_catalog().rows[0].id == "fake-cli"
    assert get_print_cli_profile("agy").data_declaration is None
    with pytest.raises(ValueError, match="collision"):
        upload_declaration(_mutate(raw, "identity", value={
            "id": "codex", "profile_id": "fake-codex", "display_name": "Nope", "publisher": "Example",
        }))
    assert [row.id for row in host_catalog().rows] == ["fake-cli"]

    directory = Path(os.environ["XDG_DATA_HOME"]) / "kotoyose" / "provider-declarations"
    (directory / "fake-cli.json").write_bytes(b"{")
    failed = reload_catalog()
    assert failed.error
    assert [row.id for row in failed.rows] == ["fake-cli"]
    (directory / "fake-cli.json").write_bytes(raw)
    assert reload_catalog().error is None

    monkeypatch.setattr("kotoyose.auth.API_KEY", None)
    with TestClient(app) as open_client:
        assert open_client.post("/admin/provider-declarations", content=raw).status_code == 403
        assert open_client.get("/admin/provider-declarations").status_code == 200

    monkeypatch.setattr("kotoyose.auth.API_KEY", "owner-secret")
    monkeypatch.setattr("kotoyose.auth.BASIC_AUTH_USER", "owner-name")
    csrf = {"X-Kotoyose-Admin": "1", "Origin": "http://testserver"}
    with TestClient(app) as client:
        assert client.post("/admin/provider-declarations", content=raw).status_code == 401
        assert client.post(
            "/admin/provider-declarations", content=raw, headers={"Authorization": "Bearer owner-secret"},
        ).status_code == 401
        assert client.post(
            "/admin/provider-declarations", content=raw, auth=("owner-name", "owner-secret"),
        ).status_code == 403
        uploaded = client.post(
            "/admin/provider-declarations", content=raw,
            headers={**csrf, "Content-Type": "application/json"}, auth=("owner-name", "owner-secret"),
        )
        assert uploaded.status_code == 200
        body = uploaded.json()
        assert body["declarations"][0]["sha256"] == hashlib.sha256(raw).hexdigest()
        assert body["declarations"][0]["commands"]
        assert body["declarations"][0]["artifacts"][0]["url"] == "https://example.com/fake-cli"
        denied = client.post(
            "/admin/provider-declarations", content=b'{"schema":"no"}',
            headers={**csrf, "Content-Type": "application/json"}, auth=("owner-name", "owner-secret"),
        )
        assert denied.status_code == 422
        assert client.get("/admin/provider-declarations", auth=("owner-name", "owner-secret")).json()["declarations"]
        removed = client.delete(
            "/admin/provider-declarations/fake-cli", headers=csrf, auth=("owner-name", "owner-secret"),
        )
        assert removed.status_code == 200
        assert removed.json()["declarations"] == []


def _child_home(path: Path, fingerprint: str = _FINGERPRINT) -> Path:
    path.mkdir(parents=True, exist_ok=True)
    (path / "host.json").write_text(json.dumps({
        "fingerprint": fingerprint, "address": "127.0.0.1:1", "name": "host", "host_cert_pem": "",
    }), encoding="utf-8")
    (path / "policy.json").write_text(json.dumps({
        "workspace_roots": [str(path)], "adapters": ["fake-cli"], "mcp": {}, "logins": [],
    }), encoding="utf-8")
    return path


def _offer(raw: bytes, home: Path, fingerprint: str = _FINGERPRINT):
    row = parse_declaration(raw)
    store_offers(home, fingerprint, [row.offer()])
    return row


def test_approval_store_is_owner_only_and_stale_after_hash_or_fingerprint_changes(tmp_path):
    home = _child_home(tmp_path / "child")
    raw = _declaration(platform_key())
    row = _offer(raw, home)
    approve(home, row.id, sha256=row.sha256)
    approval = home / "provider-declarations" / "approved" / "fake-cli.json"
    assert stat.S_IMODE(approval.stat().st_mode) == 0o600
    assert stat.S_IMODE(approval.parent.stat().st_mode) == 0o700
    assert preview(home)["offers"][0]["status"] == "approved"

    changed = _mutate(raw, "identity", value={
        "id": "fake-cli", "profile_id": "fake-cli", "display_name": "Fake CLI 2", "publisher": "Example",
    })
    changed_row = _offer(changed, home)
    assert changed_row.sha256 != row.sha256
    assert preview(home)["offers"][0]["status"] == "stale"
    with pytest.raises(DeclarationRejected):
        operation(changed_row, "status", child_home=home)

    (home / "host.json").write_text(json.dumps({"fingerprint": _OTHER_FINGERPRINT}), encoding="utf-8")
    assert preview(home)["offers"][0]["status"] == "stale"
    with pytest.raises(DeclarationRejected):
        operation(row, "status", child_home=home)
    with pytest.raises(ValueError, match="current host"):
        approve(home, row.id, sha256=row.sha256)

    (home / "host.json").write_text(json.dumps({"fingerprint": _FINGERPRINT}), encoding="utf-8")
    _offer(raw, home)
    revoke(home, row.id)
    assert preview(home)["offers"][0]["status"] == "revoked"
    with pytest.raises(DeclarationRejected):
        operation(row, "status", child_home=home)
    approve(home, row.id, sha256=row.sha256)
    assert preview(home)["offers"][0]["status"] == "approved"

    home.chmod(0o777)
    store_offers(home, _FINGERPRINT, [row.offer()])
    assert stat.S_IMODE(home.stat().st_mode) == 0o700
    moved = tmp_path / "moved-declarations"
    stored = home / "provider-declarations"
    stored.rename(moved)
    stored.symlink_to(moved, target_is_directory=True)
    with pytest.raises(ValueError, match="unsafe"):
        store_offers(home, _FINGERPRINT, [row.offer()])


def _fake_cli(path: Path) -> bytes:
    path.write_text(
        f"#!{sys.executable}\n"
        "import json, sys\n"
        "args = sys.argv[1:]\n"
        "if args == ['--version']:\n"
        "    print('1.0.0')\n"
        "    raise SystemExit(0)\n"
        "if args in (['login'], ['status']):\n"
        "    raise SystemExit(0)\n"
        "if len(args) >= 2 and args[0] == 'acp' and args[1] == '--model':\n"
        "    for line in sys.stdin:\n"
        "        message = json.loads(line)\n"
        "        ident = message.get('id')\n"
        "        if ident is None:\n"
        "            continue\n"
        "        method = message.get('method')\n"
        "        if method == 'initialize':\n"
        "            result = {'protocolVersion': 1, 'agentCapabilities': {}}\n"
        "        elif method == 'session/new':\n"
        "            result = {'sessionId': 's1'}\n"
        "        elif method == 'session/prompt':\n"
        "            note = {'jsonrpc': '2.0', 'method': 'session/update', 'params': {\n"
        "                'sessionId': 's1', 'update': {'sessionUpdate': 'agent_message_chunk',\n"
        "                'content': {'type': 'text', 'text': 'fake-ok'}}}}\n"
        "            sys.stdout.write(json.dumps(note) + '\\n')\n"
        "            sys.stdout.flush()\n"
        "            result = {'stopReason': 'end_turn'}\n"
        "        else:\n"
        "            sys.stdout.write(json.dumps({'jsonrpc': '2.0', 'id': ident, 'error': {'code': -32601, 'message': 'no'}}) + '\\n')\n"
        "            sys.stdout.flush()\n"
        "            continue\n"
        "        sys.stdout.write(json.dumps({'jsonrpc': '2.0', 'id': ident, 'result': result}) + '\\n')\n"
        "        sys.stdout.flush()\n"
        "    raise SystemExit(0)\n"
        "raise SystemExit(2)\n",
        encoding="utf-8",
    )
    path.chmod(0o700)
    return path.read_bytes()


def _pinned(artifact: bytes, platform: str) -> bytes:
    body = json.loads(_declaration(platform))
    body["platforms"][platform]["install"]["sha256"] = hashlib.sha256(artifact).hexdigest()
    return json.dumps(body, separators=(",", ":")).encode()


def test_unapproved_declaration_never_starts_a_process(monkeypatch, tmp_path):
    started = []

    def refuse(*_args, **_kwargs):
        started.append(True)
        raise AssertionError("unapproved declaration started a process")

    monkeypatch.setattr(subprocess, "run", refuse)
    monkeypatch.setattr(subprocess, "Popen", refuse)
    monkeypatch.setattr(asyncio, "create_subprocess_exec", refuse)
    home = _child_home(tmp_path / "child")
    raw = _declaration(platform_key())
    row = parse_declaration(raw)
    store_offers(home, _FINGERPRINT, [row.offer()])
    artifact = tmp_path / "fake-cli"
    artifact.write_bytes(b"#!/bin/sh\necho 1.0.0\n")
    with pytest.raises(DeclarationRejected):
        install_local(row, artifact, child_home=home)
    with pytest.raises(DeclarationRejected):
        operation(row, "login", child_home=home)
    payload = {
        "alias": "chat",
        "preset": {"route": "chat", "place": "host"},
        "route": {"driver": "cli.acp", "profile": "fake-cli", "connection": "main", "model": "fake"},
        "connection": {
            "provider": "fake-cli", "kind": "subscription", "data_policy": "unknown", "profile": "fake-cli",
        },
        "declaration_sha256": row.sha256, "capability": "read",
        "prompt": {"text": "hello"},
    }
    with use_approved(home), pytest.raises(ChildTurnError, match="unapproved or changed"):
        _prepare(home, payload)
    assert started == []


@pytest.mark.asyncio
async def test_fake_provider_is_served_approved_and_used_for_one_turn(tmp_path):
    key = platform_key()
    artifact_path = tmp_path / "artifact"
    pinned = _pinned(_fake_cli(artifact_path), key)
    row = parse_declaration(pinned)
    upload_declaration(pinned)
    home = _child_home(tmp_path / "child")
    store_offers(home, _FINGERPRINT, [row.offer()])
    approve(home, row.id, sha256=row.sha256)
    with use_approved(home):
        installed = install_local(row, artifact_path, child_home=home)
        assert installed.is_file()
        assert operation(row, "login", child_home=home) is True
        assert operation(row, "status", child_home=home) is True
        payload = {
            "alias": "chat",
            "preset": {"route": "chat", "place": "host"},
            "route": {"driver": "cli.acp", "profile": row.profile_id, "connection": "main", "model": "fake"},
            "connection": {
                "provider": row.id, "kind": "subscription", "data_policy": "no_training", "profile": row.profile_id,
            },
            "declaration_sha256": row.sha256, "capability": "read",
            "prompt": {"text": "hello"},
        }
        prepared = _prepare(home, payload)
        runtime = await _build_runtime(prepared)
        try:
            result = await runtime.ask("hello")
        finally:
            await runtime.disconnect()
            prepared["cleanup"]()
    assert result.text == "fake-ok"

    changed = _mutate(pinned, "identity", value={
        "id": row.id, "profile_id": row.profile_id, "display_name": "Changed", "publisher": "Example",
    })
    changed_row = parse_declaration(changed)
    store_offers(home, _FINGERPRINT, [changed_row.offer()])
    with pytest.raises(DeclarationRejected):
        operation(changed_row, "status", child_home=home)


@pytest.mark.asyncio
async def test_catalog_frame_is_offered_only_to_children_that_negotiate_it(tmp_path):
    raw = _declaration()
    upload_declaration(raw)
    expected = hashlib.sha256(raw).hexdigest()
    hub = ChildHub(tmp_path / "host-hub", heartbeat_interval=0.05)
    await hub.start("127.0.0.1", 0)
    home = tmp_path / "child"
    try:
        await enroll_child(hub.issue_enrollment_code(f"127.0.0.1:{hub.port}"), home, name="box")
        async with child_session(home, heartbeat_interval=0.05) as session:
            await session.catalog_received.wait()
            assert "provider_catalog" in session.control_kinds
            fingerprint, rows = offered(home)
            assert fingerprint == host_fingerprint(home)
            assert rows[0].sha256 == expected
        async with child_session(
            home, heartbeat_interval=0.05, features=["codex-turns", "login-status"],
        ) as old:
            await old.ready.wait()
            await asyncio.sleep(0.05)
            assert "provider_catalog" not in old.control_kinds
        with pytest.raises(ChildRejected, match="version mismatch"):
            async with child_session(
                home, package_version="0.0.0-old", features=["codex-turns", "login-status"],
            ):
                pass
        received: list[dict] = []
        async with child_session(
            home, package_version="0.0.0-mixed", heartbeat_interval=0.05, received_turns=received,
        ) as mixed:
            await mixed.ready.wait()
            live = hub.live_for("box")
            assert live is not None and live.package_match is False
            assert await hub.send_frame("box", 4, "turn", {"alias": "chat"}) is True
            frame = live.mux.queue(4).get_nowait()
            assert frame.kind == "error" and frame.payload["message"] == "package version mismatch"
            await asyncio.sleep(0.05)
            assert received == []
            assert await hub.send_frame("box", 5, "login", {"provider": "fake-cli"}) is True
            login = live.mux.queue(5).get_nowait()
            assert login.kind == "login_error"
            assert await hub.send_frame("box", 0, "heartbeat", {}) is True
            assert await hub.send_frame("box", 0, "provider_catalog", {"offers": []}) is True
            assert await hub.send_frame("box", 8, "cancel", {}) is True
            assert live.mux.queue(8).empty()
            assert await hub.send_frame("box", 9, "release", {"conversation_key": "none"}) is True
            refused = live.mux.queue(9).get_nowait()
            assert refused.kind == "error"
            assert refused.payload["message"] == "package version mismatch"
    finally:
        await hub.stop()


def test_catalog_frame_bounds_are_enforced():
    empty = decode_frame(encode_frame(0, "provider_catalog", {"offers": []}))
    assert empty.kind == "provider_catalog"
    huge = {"id": "fake-cli", "sha256": "ab" * 32, "document": "x" * (16 * 1024 + 1)}
    with pytest.raises(ValueError, match="catalog"):
        decode_frame(encode_frame(0, "provider_catalog", {"offers": [huge]}))
    with pytest.raises(ValueError, match="catalog"):
        parse_offers([{"id": "fake-cli", "sha256": "nope", "document": _declaration().decode()}])


def _print_declaration(argv, **print_fields) -> bytes:
    body = json.loads(_declaration())
    body["driver"] = {"id": "cli.print", "contract_version": 1}
    del body["acp"]
    body["print"] = {
        "argv": list(argv), "placeholders": ["prompt"], "parser": "text", "mode": "read", **print_fields,
    }
    return json.dumps(body, separators=(",", ":")).encode()


def test_offer_id_must_match_identity_and_the_approval_filename(tmp_path):
    row = parse_declaration(_declaration())
    forged = row.offer()
    forged["id"] = "other-cli"
    with pytest.raises(ValueError, match="identity"):
        parse_offers([forged])
    home = _child_home(tmp_path / "child")
    stored = _offer(_declaration(platform_key()), home)
    approve(home, stored.id, sha256=stored.sha256)
    directory = home / "provider-declarations" / "approved"
    (directory / "fake-cli.json").rename(directory / "other-cli.json")
    from kotoyose.provider_data_child import approvals

    assert approvals(home) == ()


def test_preview_is_only_the_validated_view_for_this_os(tmp_path):
    body = json.loads(_declaration(platform_key()))
    body["output_guard_env"] = ["FAKE_GUARD"]
    body["platforms"]["windows-x64"] = {
        "max_capability": "read",
        "install": {
            "version": "1.0.0", "urls": ["https://example.com/fake-cli.exe"],
            "sha256": "ab" * 32, "format": "raw", "binary": "fake-cli.exe",
        },
    }
    raw = json.dumps(body, separators=(",", ":")).encode()
    home = _child_home(tmp_path / "child")
    _offer(raw, home)
    offer = preview(home)["offers"][0]
    assert "document" not in offer
    assert offer["binary"] == "fake-cli"
    assert offer["version"] == "1.0.0"
    assert offer["output_guard_env"] == ["FAKE_GUARD"]
    assert offer["artifacts"] == [{
        "url": "https://example.com/fake-cli", "sha256": "sha256:" + "ab" * 32,
        "version": "1.0.0", "platform": platform_key(),
    }]
    assert offer["commands"][0]["argv"] == ["fake-cli", "--version"]
    assert offer["network"]["download_hosts"] == ["example.com"]
    assert "not sandboxed" in offer["rights"]


def test_display_name_and_publisher_reject_bidi_and_zero_width_characters():
    base = {
        "id": "fake-cli", "profile_id": "fake-cli", "display_name": "Fake CLI", "publisher": "Example",
    }
    for field, value in (
        ("display_name", "Fake\u202eCLI"),
        ("publisher", "Ex\u200bample"),
        ("display_name", "Fake\u2066CLI"),
        ("publisher", "A\ufeffB"),
    ):
        identity = {**base, field: value}
        with pytest.raises(ValueError, match="display"):
            parse_declaration(_mutate(_declaration(), "identity", value=identity))


def test_prompt_placeholder_cannot_become_an_option():
    for argv in (["{prompt}"], ["--prompt", "{prompt}"], ["-p", "{prompt}"]):
        with pytest.raises(ValueError, match="option"):
            parse_declaration(_print_declaration(argv))
    assert parse_declaration(_print_declaration(["--", "{prompt}"])).print_argv == ("--", "{prompt}")
    bound = parse_declaration(_print_declaration(["--prompt={prompt}"]))
    assert bound.print_argv == ("--prompt={prompt}",)
    stdin = parse_declaration(_print_declaration([], prompt="stdin"))
    assert stdin.prompt_via == "stdin"
    assert stdin.print_argv == ()


def test_model_value_starting_with_a_dash_is_rejected_before_substitution():
    from kotoyose.acp_spec import AcpSpec
    from kotoyose.print_cli_profiles import get_print_cli_profile

    with pytest.raises(ValueError, match="option"):
        AcpSpec(("acp", "--model", "{model}")).arguments("-evil")
    with pytest.raises(ValueError, match="option"):
        get_print_cli_profile("agy").render_argv(
            model="-grok", prompt="hello", timeout_seconds=1, surface="read",
        )


def test_data_env_drops_credential_names_and_keeps_the_login_location(monkeypatch):
    monkeypatch.setenv("HOME", "/home/owner")
    monkeypatch.setenv("USERPROFILE", r"C:\Users\owner")
    monkeypatch.setenv("AWS_SECRET_ACCESS_KEY", "sekrit")
    monkeypatch.setenv("GITHUB_TOKEN", "tok")
    monkeypatch.setenv("PATH", "/usr/bin")
    monkeypatch.setenv("LANG", "C.UTF-8")
    env = data_env()
    assert env["HOME"] == "/home/owner"
    assert env["USERPROFILE"] == r"C:\Users\owner"
    assert env["LANG"] == "C.UTF-8"
    assert "PATH" not in env
    assert "AWS_SECRET_ACCESS_KEY" not in env
    assert "GITHUB_TOKEN" not in env


def test_read_surface_denies_write_and_execute_and_there_is_no_os_sandbox():
    from kotoyose.provider_data_runtime import read_permission_policy

    policy = read_permission_policy()
    options = [
        {"kind": "allow_once", "optionId": "yes"},
        {"kind": "reject_once", "optionId": "no"},
    ]
    for kind in ("edit", "delete", "execute"):
        _response, event = policy.decide({"toolCall": {"kind": kind, "title": kind}, "options": options})
        assert event.summary == "denied"
    _response, event = policy.decide({"toolCall": {"kind": "read", "title": "read"}, "options": options})
    assert event.summary == "allowed"
    with pytest.raises(ModuleNotFoundError):
        import kotoyose.provider_data_sandbox  # noqa: F401


def test_artifact_urls_reject_encoded_dot_and_slash_and_non_https():
    for url in (
        "https://example.com/%2e%2e/fake-cli",
        "https://example.com/a%2fb",
        "https://example.com/%2Fsecret",
        "http://example.com/fake-cli",
    ):
        raw = _mutate(_declaration(), "platforms", value={
            "linux-x64": {"max_capability": "read", "install": {
                "version": "1.0.0", "urls": [url], "sha256": "ab" * 32, "format": "raw", "binary": "fake-cli",
            }},
        })
        with pytest.raises(ValueError, match="URL"):
            parse_declaration(raw)


def test_windows_storage_is_rejected_until_c4(monkeypatch, tmp_path):
    real_name = os.name
    monkeypatch.setattr(os, "name", "nt")
    try:
        home = _child_home(tmp_path / "child")
        row = parse_declaration(_declaration())
        with pytest.raises(ValueError, match="C4"):
            store_offers(home, _FINGERPRINT, [row.offer()])
        with pytest.raises(ValueError, match="C4"):
            approve(home, row.id, sha256=row.sha256)
    finally:
        monkeypatch.setattr(os, "name", real_name)


@pytest.mark.asyncio
async def test_upload_rejects_an_oversized_content_length_before_reading():
    from fastapi import HTTPException

    from kotoyose.routes.admin_provider_data import read_declaration_body

    class Request:
        def __init__(self, length, chunks):
            self.headers = {"content-length": str(length)}
            self._chunks = chunks
            self.reads = 0

        async def stream(self):
            for chunk in self._chunks:
                self.reads += 1
                yield chunk

    oversized = Request(16 * 1024 + 1, [b"x"])
    with pytest.raises(HTTPException) as caught:
        await read_declaration_body(oversized)
    assert caught.value.status_code == 413
    assert oversized.reads == 0

    streaming = Request(4, [b"abcd", b"e" * 20_000])
    with pytest.raises(HTTPException) as caught:
        await read_declaration_body(streaming)
    assert caught.value.status_code == 413
    assert streaming.reads == 2


def test_validate_command_is_the_only_gate_for_an_offer():
    row = parse_declaration(_declaration())
    forged = row.offer()
    forged["id"] = "other-cli"
    rejected = subprocess.run(
        [sys.executable, "-I", "-m", "kotoyose.provider_data_child", "validate"],
        input=json.dumps({"action": "offers", "offers": [forged]}).encode(),
        capture_output=True, check=False,
    )
    assert rejected.returncode != 0
    assert b"identity" in rejected.stderr
    accepted = subprocess.run(
        [sys.executable, "-I", "-m", "kotoyose.provider_data_child", "validate"],
        input=json.dumps({"action": "offers", "offers": [row.offer()]}).encode(),
        capture_output=True, check=False,
    )
    assert accepted.returncode == 0
    assert json.loads(accepted.stdout)["offers"][0]["id"] == "fake-cli"


def _operation_script(path: Path, mode_file: Path, marker: Path) -> bytes:
    path.write_text(
        f"#!{sys.executable}\n"
        "import os, subprocess, sys, time\n"
        "from pathlib import Path\n"
        f"mode = Path({str(mode_file)!r}).read_text(encoding='utf-8').strip()\n"
        "args = sys.argv[1:]\n"
        "if args == ['--version']:\n"
        "    print('1.0.0')\n"
        "    raise SystemExit(0)\n"
        "if args == ['login']:\n"
        "    raise SystemExit(0)\n"
        "if args != ['status']:\n"
        "    raise SystemExit(2)\n"
        "if mode == 'group':\n"
        f"    Path({str(marker)!r}).write_text(f'{{os.getpid()}} {{os.getpgrp()}}', encoding='utf-8')\n"
        "    raise SystemExit(0)\n"
        "if mode == 'big':\n"
        "    sys.stdout.write('x' * 200000)\n"
        "    raise SystemExit(0)\n"
        "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])\n"
        f"Path({str(marker)!r}).write_text(str(child.pid), encoding='utf-8')\n"
        "time.sleep(30)\n",
        encoding="utf-8",
    )
    path.chmod(0o700)
    return path.read_bytes()


def _installed(tmp_path: Path, mode: str):
    mode_file = tmp_path / "mode"
    marker = tmp_path / "child-pid"
    mode_file.write_text(mode, encoding="utf-8")
    artifact = tmp_path / "fake-cli"
    raw = _pinned(_operation_script(artifact, mode_file, marker), platform_key())
    body = json.loads(raw)
    body["operations"]["status"]["timeout_seconds"] = 1 if mode == "sleep" else 15
    raw = json.dumps(body, separators=(",", ":")).encode()
    row = parse_declaration(raw)
    home = _child_home(tmp_path / "child")
    store_offers(home, _FINGERPRINT, [row.offer()])
    approve(home, row.id, sha256=row.sha256)
    install_local(row, artifact, child_home=home)
    return home, row, marker


def test_declared_command_runs_in_its_own_group_and_caps_output(tmp_path):
    home, row, marker = _installed(tmp_path, "group")
    assert operation(row, "status", child_home=home) is True
    pid, group = marker.read_text(encoding="utf-8").split()
    assert pid == group
    (tmp_path / "mode").write_text("big", encoding="utf-8")
    with pytest.raises(ValueError, match="output"):
        operation(row, "status", child_home=home)


def test_revoke_and_timeout_stop_the_declared_process_group(tmp_path):
    home, row, marker = _installed(tmp_path, "sleep")
    import threading

    box: dict[str, object] = {}

    def run() -> None:
        try:
            box["ok"] = operation(row, "status", child_home=home)
        except Exception as exc:  # noqa: BLE001 - the timeout path reports the failure
            box["error"] = exc

    worker = threading.Thread(target=run)
    worker.start()
    deadline = time.time() + 5
    while not marker.exists() and time.time() < deadline:
        time.sleep(0.02)
    assert marker.exists()
    grandchild = int(marker.read_text(encoding="utf-8"))
    try:
        revoke(home, row.id)
        worker.join(5)
        assert not worker.is_alive()
        deadline = time.time() + 2
        while Path(f"/proc/{grandchild}").exists() and time.time() < deadline:
            time.sleep(0.02)
        assert not Path(f"/proc/{grandchild}").exists()
    finally:
        if Path(f"/proc/{grandchild}").exists():
            os.kill(grandchild, 9)
