"""Alias skill prefixes at the host CLI and child turn boundaries."""

import json
from pathlib import Path
import sys
from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest

from kotoyose import child_turn, provider_data_runtime, session
from kotoyose.child_protocol import PROMPT_PREFIX_SKILLS_FEATURE, decode_frame, encode_frame
from kotoyose.child_sdk_skills import MAX_SKILL_BYTES, MAX_SKILLS, MAX_SKILLS_BYTES, MAX_TURN_FILE_BYTES
from kotoyose.config import HarnessConfig
from kotoyose.provider_data_child import approve, use_approved
from kotoyose.runtime import acp, print_cli
from kotoyose.runtime.base import RuntimeTurnError, SDKConnectionError
from kotoyose.runtime.child import build_turn_payload
from tests.test_acp import FAKE_ACP, seen
from tests.test_provider_data import _child_home, _declaration, _offer


_PREFIX = "## Skill: review\n\n要約\n\n## Skill: demo\n\n本文"
_INSTRUCTIONS = f"{_PREFIX}\n\n先\n\n後"
_TURN = f"{_INSTRUCTIONS}\n\nquestion"


@pytest.fixture
def cli_alias(tmp_path, monkeypatch):
    home = _child_home(tmp_path / "child")
    login = tmp_path / "login"
    login.mkdir()
    monkeypatch.setenv("HOME", str(login))
    plugin = tmp_path / "plugin"
    (plugin / ".claude-plugin").mkdir(parents=True)
    (plugin / ".claude-plugin/plugin.json").write_text('{"name":"fixture"}')
    folder = plugin / "skills/demo"
    folder.mkdir(parents=True)
    (folder / "SKILL.md").write_bytes("---\r\nname: demo\r\ndescription: Trigger\r\n---\r\n本文\r\n".encode())
    fallback = tmp_path / "fallback.md"
    fallback.write_text("要約\n", encoding="utf-8")
    first, second = tmp_path / "first.txt", tmp_path / "second.txt"
    first.write_bytes("先\r\n".encode())
    second.write_text("後", encoding="utf-8")

    fake = tmp_path / "fake-cli"
    fake.write_text(f"#!{sys.executable}\n" + f"""
import json, runpy, sys
if sys.argv[1:2] in (["acp"], ["agent"]):
    sys.argv[1:] = []
    runpy.run_path({str(FAKE_ACP)!r}, run_name="__main__")
elif not sys.argv[1:]:
    sys.stdout.write(sys.stdin.read())
else:
    print(json.dumps({{"type": "result", "subtype": "success", "result": sys.argv[-1]}}))
""")
    fake.chmod(0o700)
    monkeypatch.setattr(acp, "resolve_print_cli_binary", lambda *_: fake)
    monkeypatch.setattr(print_cli, "resolve_print_cli_binary", lambda *_: fake)
    monkeypatch.setattr(provider_data_runtime, "managed_binary", lambda *_: fake)

    def config(driver, declaration=None):
        provider = declaration.id if declaration else ("grok" if driver == "cli.acp" else "cursor")
        on = "child:box" if declaration else "local"
        connection = {"kind": "subscription", "provider": provider, "profile": provider, "on": on, "data_policy": "no_training"}
        if not declaration:
            connection["config_dir"] = str(login)
        return HarnessConfig.model_validate({
            "connections": {"c": connection},
            "routes": {"r": {"driver": driver, "profile": provider, "connection": "c", "model": "model-x"}},
            "models": {"dev": {"on": on, "route": "r", "skill_refs": ["summary", "example"], "prompt_file_refs": ["first", "second"]}},
            "skill_definitions": {
                "summary": {"plugin": str(plugin), "skill": "review", "fallback_prompt": str(fallback)},
                "example": {"plugin": str(plugin), "skill": "demo"},
            },
            "prompt_files": {"first": {"path": str(first)}, "second": {"path": str(second)}},
        })

    return home, config


def _payload(config, *, features=(PROMPT_PREFIX_SKILLS_FEATURE,), prompt="question"):
    return decode_frame(encode_frame(1, "turn", build_turn_payload(
        alias="dev", config=config, preset=config.models["dev"], conversation_key=None, cwd=None, prompt=prompt,
        live=SimpleNamespace(name="box", platform=provider_data_runtime.platform_key(), features=features),
    ))).payload


def _acp_prompt(runtime):
    return next(row["params"]["prompt"][0]["text"] for row in seen(runtime.cwd) if row.get("method") == "session/prompt")


async def test_same_alias_prefix_reaches_host_acp_host_print_and_child_acp(cli_alias):
    home, config = cli_alias
    cfg = config("cli.acp")
    runtime = acp.build_acp_session(cfg.models["dev"], None, None, None, config=cfg)
    try:
        await runtime.ask("question")
        assert _acp_prompt(runtime).encode() == _TURN.encode()
    finally:
        await runtime.disconnect()
    cfg = config("cli.print")
    runtime = print_cli.build_print_cli_session(cfg.models["dev"], None, None, None, config=cfg)
    assert (await runtime.ask("question")).text.encode() == _TURN.encode()

    row = _offer(_declaration(provider_data_runtime.platform_key()), home)
    approve(home, row.id, sha256=row.sha256)
    with use_approved(home):
        payload = _payload(config("cli.acp", row))
        assert payload["skill_format"] == "prompt_prefix"
        assert payload["skills"] == [{"name": "review", "text": "要約"}, {"name": "demo", "text": "本文"}]
        prepared = child_turn._prepare(home, payload)
        runtime = await child_turn._build_runtime(prepared)
        try:
            await runtime.ask("question")
            assert _acp_prompt(runtime).encode() == _TURN.encode()
            assert not prepared["config"].skill_definitions
        finally:
            await runtime.disconnect()
            prepared["cleanup"]()


async def test_data_print_uses_child_local_login_and_stdin(cli_alias):
    home, config = cli_alias
    document = json.loads(_declaration(provider_data_runtime.platform_key()))
    del document["acp"]
    document["driver"]["id"] = "cli.print"
    document["print"] = {"argv": [], "placeholders": ["prompt"], "prompt": "stdin"}
    row = _offer(json.dumps(document).encode(), home)
    approve(home, row.id, sha256=row.sha256)
    with use_approved(home):
        prepared = child_turn._prepare(home, _payload(config("cli.print", row)))
        try:
            runtime = await child_turn._build_runtime(prepared)
            assert runtime.login_home == Path.home()
            assert (await runtime.ask("question")).text == _TURN
        finally:
            prepared["cleanup"]()


async def test_host_acp_reuses_a_session_until_skill_text_changes(cli_alias, monkeypatch):
    _, config = cli_alias
    cfg = config("cli.acp")
    for name in ("sessions", "session_last_used", "session_cache_identities"):
        monkeypatch.setattr(session, name, {})
    lookup = AsyncMock(return_value=None)
    monkeypatch.setattr(session, "lookup_runtime_session", lookup)
    first, _ = await session.get_or_resume_client("conversation", "dev", config_snapshot=cfg)
    try:
        same, _ = await session.get_or_resume_client("conversation", "dev", config_snapshot=cfg)
        assert same is first
        assert first.instructions == _INSTRUCTIONS
        Path(cfg.skill_definitions["summary"].fallback_prompt).write_text("新版", encoding="utf-8")
        current, _ = await session.get_or_resume_client("conversation", "dev", config_snapshot=cfg)
        try:
            assert current is not first
            assert current.instructions == _INSTRUCTIONS.replace("要約", "新版")
            lookup.assert_awaited_once()
        finally:
            await current.disconnect()
    finally:
        await first.disconnect()


async def test_child_proxy_refreshes_when_alias_skill_order_changes(cli_alias, monkeypatch):
    home, config = cli_alias
    row = _offer(_declaration(provider_data_runtime.platform_key()), home)
    approve(home, row.id, sha256=row.sha256)
    for name in ("sessions", "session_last_used", "session_cache_identities"):
        monkeypatch.setattr(session, name, {})
    monkeypatch.setattr(session, "require_child_link", lambda *_: None)
    with use_approved(home):
        cfg = config("cli.acp", row)
        first, _ = await session.get_or_resume_client("conversation", "dev", config_snapshot=cfg)
        changed = cfg.model_copy(deep=True)
        changed.models["dev"].skill_refs.reverse()
        current, _ = await session.get_or_resume_client("conversation", "dev", config_snapshot=changed)
        assert current is not first
        assert current.preset.skill_refs == ["example", "summary"]
        await current.disconnect()


@pytest.mark.parametrize("case, error", [
    ("name", "invalid child skill name"), ("reserved", "invalid child skill name"),
    ("duplicate", "duplicate child skill name"), ("count", f"up to {MAX_SKILLS} skills"),
    ("single", f"exceeds {MAX_SKILL_BYTES} bytes"), ("total", f"exceed {MAX_SKILLS_BYTES} bytes"),
    ("combined", f"exceed {MAX_TURN_FILE_BYTES} bytes"),
])
def test_prefix_caps_and_names_are_checked_on_both_sides(cli_alias, case, error):
    home, config = cli_alias
    row = _offer(_declaration(provider_data_runtime.platform_key()), home)
    approve(home, row.id, sha256=row.sha256)
    with use_approved(home):
        child_cfg = config("cli.acp", row)
        host_cfg = config("cli.print")
        payload = _payload(child_cfg)
        skills = payload["skills"]
        match case:
            case "name" | "reserved" | "duplicate":
                skills[0]["name"] = {"name": "../bad", "reserved": "NUL", "duplicate": "DEMO"}[case]
            case "count":
                skills = [{"name": f"s{i}", "text": "x"} for i in range(MAX_SKILLS + 1)]
            case "single":
                skills[0]["text"] = "日" * (MAX_SKILL_BYTES // 3 + 1)
            case "total":
                skills = [{"name": f"s{i}", "text": "x" * MAX_SKILL_BYTES} for i in range(MAX_SKILLS_BYTES // MAX_SKILL_BYTES + 1)]
            case "combined":
                payload["prompts"] = ["x" * MAX_TURN_FILE_BYTES]
                Path(child_cfg.prompt_files["first"].path).write_text(payload["prompts"][0])
                child_cfg.models["dev"].prompt_file_refs = host_cfg.models["dev"].prompt_file_refs = ["first"]
        for cfg in (host_cfg, child_cfg):
            definition = cfg.skill_definitions["summary"]
            cfg.models["dev"].skill_refs = []
            for i, skill in enumerate(skills):
                path = home / f"fallback-{i}.md"
                path.write_text(skill["text"], encoding="utf-8")
                ref = f"ref-{i}"
                cfg.skill_definitions[ref] = definition.model_copy(update={"skill": skill["name"], "fallback_prompt": str(path)})
                cfg.models["dev"].skill_refs.append(ref)
        with pytest.raises(SDKConnectionError, match=error):
            print_cli.build_print_cli_session(host_cfg.models["dev"], None, None, None, config=host_cfg)
        with pytest.raises(ValueError, match=error):
            _payload(child_cfg)
        with pytest.raises(child_turn.ChildTurnError, match=error):
            child_turn._prepare(home, {**payload, "skills": skills})


async def test_old_link_keeps_legacy_data_turn_and_cli_enforces_composed_limit(cli_alias):
    home, config = cli_alias
    row = _offer(_declaration(provider_data_runtime.platform_key()), home)
    approve(home, row.id, sha256=row.sha256)
    with use_approved(home):
        cfg = config("cli.acp", row)
        old = _payload(cfg, features=())
        assert "skill_format" not in old and old["skills"] == []
        old["skills"] = [{"name": "summary", "text": "old host's fallback"}]
        prepared = child_turn._prepare(home, old)
        try:
            runtime = await child_turn._build_runtime(prepared)
            assert runtime.instructions == "先\n\n後"
        finally:
            prepared["cleanup"]()
        with pytest.raises(ValueError, match="child turn frame exceeds"):
            _payload(cfg, prompt="\x01" * (192 * 1024))
    for driver, builder in [("cli.acp", acp.build_acp_session), ("cli.print", print_cli.build_print_cli_session)]:
        cfg = config(driver)
        runtime = builder(cfg.models["dev"], None, None, None, config=cfg)
        try:
            prompt = "x" * runtime.profile.max_prompt_bytes
            with pytest.raises(RuntimeTurnError) as error:
                await runtime.ask(prompt)
            assert error.value.terminal_reason == "unsupported_input"
        finally:
            await runtime.disconnect()
