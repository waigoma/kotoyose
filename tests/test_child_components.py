"""Provider discovery stays on the fixed catalog and does not launch CLIs until asked."""

import json
import os
from pathlib import Path
import subprocess

import pytest

from kotoyose.child_components import _windows_system_cli, cli_choice, probe, providers
from kotoyose.child_ops import resolve_child_binary


def test_cli_choice_ignores_invalid_app_json(tmp_path):
    assert cli_choice(tmp_path, "claude") == "bundled"
    for raw in ("{", "[]", '"system"', "null"):
        (tmp_path / "app.json").write_text(raw, encoding="utf-8")
        assert cli_choice(tmp_path, "claude") == "bundled"
    (tmp_path / "app.json").write_text('{"claude_cli": "system", "codex_cli": "nope"}', encoding="utf-8")
    assert cli_choice(tmp_path, "claude") == "system"
    assert cli_choice(tmp_path, "codex") == "bundled"


def test_system_cli_prefers_exe_over_an_earlier_cmd(monkeypatch, tmp_path):
    earlier = tmp_path / "earlier"
    later = tmp_path / "later"
    earlier.mkdir()
    later.mkdir()
    cmd = earlier / "codex.cmd"
    exe = later / "codex.exe"
    cmd.write_text("@echo off\r\n", encoding="utf-8")
    exe.write_bytes(b"MZ")
    cmd.chmod(0o755)
    exe.chmod(0o755)
    monkeypatch.setenv("PATH", os.pathsep.join((str(earlier), str(later))))
    monkeypatch.delenv("USERPROFILE", raising=False)
    row = next(row for row in providers() if row["id"] == "codex")
    assert _windows_system_cli(row) == exe


def test_probe_reports_presence_without_running_a_cli(monkeypatch, tmp_path):
    calls = []

    def fake_run(args, **_kwargs):
        calls.append(list(args))
        return subprocess.CompletedProcess(args, 1)

    cli = tmp_path / "claude"
    cli.write_text("#!/bin/sh\necho leaked\n", encoding="utf-8")
    cli.chmod(0o755)
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.setattr("kotoyose.child_components.subprocess.run", fake_run)
    rows = {row["id"]: row for row in probe(tmp_path, versions=False)}
    assert calls == []
    assert rows["claude"]["system_cli"] is True
    assert rows["claude"]["system_version"] is None
    assert "path" not in rows["claude"]
    checked = {row["id"]: row for row in probe(tmp_path, versions=True)}
    assert calls == [[str(cli), "--version"]]
    assert checked["claude"]["system_cli"] is True
    assert checked["claude"]["system_version"] is None


def test_resolve_child_binary_uses_the_exe_inside_a_cmd_shim(monkeypatch, tmp_path):
    monkeypatch.setattr("kotoyose.child_ops.sys.platform", "win32")
    exe = tmp_path / "codex.exe"
    shim = tmp_path / "codex.cmd"
    exe.write_bytes(b"MZ")
    shim.write_text(f'@"{exe}" %*\r\n', encoding="utf-8")
    monkeypatch.setattr("kotoyose.child_components.selected_cli", lambda *_args, **_kwargs: shim)
    assert resolve_child_binary("codex", None, tmp_path) == exe

    script = tmp_path / "cli.js"
    script.write_text("", encoding="utf-8")
    shim.write_text(f'@"{script}" %*\r\n', encoding="utf-8")
    with pytest.raises(FileNotFoundError, match="did not resolve to an .exe"):
        resolve_child_binary("codex", None, tmp_path)


def test_installer_names_every_provider_repair_marker():
    root = Path(__file__).resolve().parents[1]
    installer = (root / "child-app/installer/setup.nsi").read_text(encoding="utf-8")
    catalog = json.loads((root / "src/kotoyose/child_components.json").read_text(encoding="utf-8"))
    assert [row["id"] for row in catalog] == [row["id"] for row in providers()]
    for row in catalog:
        assert f'{row["id"]}.needs-reinstall' in installer
