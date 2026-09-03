"""Optional Antigravity SDK backend translation tests without installing the SDK."""

from __future__ import annotations

from enum import Enum
from types import SimpleNamespace

import pytest

from harness.runtime.antigravity_sdk import (
    _build_sdk_config_kwargs,
    _normalize_usage,
)
from harness.runtime.translation import RuntimeSkill, TranslatedRuntimeConfig


class _BuiltinTools(str, Enum):
    VIEW_FILE = "view_file"
    FIND_FILE = "find_file"
    SEARCH_DIR = "search_directory"
    RUN_COMMAND = "run_command"
    CREATE_FILE = "create_file"
    EDIT_FILE = "edit_file"
    SEARCH_WEB = "search_web"
    READ_URL_CONTENT = "read_url_content"

    @classmethod
    def read_only(cls):
        return [cls.VIEW_FILE, cls.FIND_FILE, cls.SEARCH_DIR, cls.READ_URL_CONTENT]


class _Record:
    def __init__(self, **kwargs):
        self.kwargs = kwargs


class _Types:
    BuiltinTools = _BuiltinTools
    McpStdioServer = _Record
    McpStreamableHttpServer = _Record
    SubagentCapabilities = _Record
    SubagentConfig = _Record


class _Capabilities(_Record):
    pass


class _Policy:
    @staticmethod
    def allow_all():
        return "allow-all"


def _translated(tmp_path):
    skill = tmp_path / "skill" / "SKILL.md"
    skill.parent.mkdir()
    skill.write_text("# skill", encoding="utf-8")
    agent = SimpleNamespace(
        description="Research",
        prompt="Inspect safely.",
        tools=["Read", "Grep"],
    )
    return TranslatedRuntimeConfig(
        instructions="system",
        plugin_paths=(),
        mcp_servers={
            "local": {
                "type": "stdio",
                "command": "python3",
                "args": ["server.py"],
                "env": {"TOKEN": "x"},
                "enabled_tools": ["search"],
                "timeout_seconds": 12,
            },
            "remote": {
                "type": "http",
                "url": "https://example.test/mcp",
                "headers": {"Authorization": "Bearer token"},
                "disabled_tools": ["write"],
            },
        },
        skills=(RuntimeSkill(name="review", path=str(skill)),),
        agents={"researcher": agent},
        effort="high",
        timeout_seconds=600,
        unsupported_fields=(),
    )


def test_sdk_config_translates_resources_and_autonomous_policy(tmp_path):
    sdk = {
        "types": _Types,
        "CapabilitiesConfig": _Capabilities,
        "policy": _Policy,
    }
    kwargs = _build_sdk_config_kwargs(
        sdk=sdk,
        model="gemini-3.8-flash",
        cwd=str(tmp_path),
        translated=_translated(tmp_path),
        config={"allow_all": True},
    )

    assert kwargs["model"] == "gemini-3.8-flash"
    assert kwargs["workspaces"] == [str(tmp_path)]
    assert kwargs["system_instructions"] == "system"
    assert kwargs["skills_paths"] == [str(tmp_path / "skill")]
    assert kwargs["policies"] == ["allow-all"]
    assert isinstance(kwargs["capabilities"], _Capabilities)

    local, remote = kwargs["mcp_servers"]
    assert local.kwargs["name"] == "local"
    assert local.kwargs["enabled_tools"] == ["search"]
    assert local.kwargs["timeout_seconds"] == 12
    assert remote.kwargs["url"] == "https://example.test/mcp"
    assert remote.kwargs["disabled_tools"] == ["write"]

    subagent = kwargs["subagents"][0]
    enabled = subagent.kwargs["capabilities"].kwargs["enabled_tools"]
    assert _BuiltinTools.VIEW_FILE in enabled
    assert _BuiltinTools.SEARCH_DIR in enabled


def test_sdk_api_key_env_is_resolved_without_storing_secret(tmp_path, monkeypatch):
    monkeypatch.setenv("TEST_GEMINI_KEY", "secret-value")
    kwargs = _build_sdk_config_kwargs(
        sdk={"types": _Types, "CapabilitiesConfig": _Capabilities, "policy": _Policy},
        model=None,
        cwd=str(tmp_path),
        translated=TranslatedRuntimeConfig(
            instructions=None,
            plugin_paths=(),
            mcp_servers={},
            skills=(),
            agents={},
            effort=None,
            timeout_seconds=None,
            unsupported_fields=(),
        ),
        config={"api_key_env": "TEST_GEMINI_KEY"},
    )
    assert kwargs["api_key"] == "secret-value"
    assert kwargs["capabilities"].kwargs["enabled_tools"] == _BuiltinTools.read_only()


def test_sdk_rejects_legacy_sse_mcp_transport(tmp_path):
    translated = _translated(tmp_path)
    translated.mcp_servers["remote"] = {
        "type": "sse",
        "url": "https://example.test/sse",
    }

    with pytest.raises(ValueError, match="legacy SSE"):
        _build_sdk_config_kwargs(
            sdk={
                "types": _Types,
                "CapabilitiesConfig": _Capabilities,
                "policy": _Policy,
            },
            model=None,
            cwd=str(tmp_path),
            translated=translated,
            config={},
        )


def test_sdk_vertex_config_does_not_require_api_key(tmp_path):
    kwargs = _build_sdk_config_kwargs(
        sdk={"types": _Types, "CapabilitiesConfig": _Capabilities, "policy": _Policy},
        model=None,
        cwd=str(tmp_path),
        translated=TranslatedRuntimeConfig(
            instructions=None,
            plugin_paths=(),
            mcp_servers={},
            skills=(),
            agents={},
            effort=None,
            timeout_seconds=None,
            unsupported_fields=(),
        ),
        config={"vertex": True, "project": "p", "location": "us-central1"},
    )
    assert kwargs["vertex"] is True
    assert kwargs["project"] == "p"
    assert "api_key" not in kwargs


def test_sdk_usage_is_normalized_for_ahs_accounting():
    usage = SimpleNamespace(
        prompt_token_count=100,
        cached_content_token_count=40,
        candidates_token_count=20,
        thoughts_token_count=5,
        total_token_count=125,
    )
    assert _normalize_usage(usage) == {
        "input_tokens": 100,
        "output_tokens": 20,
        "thinking_tokens": 5,
        "cache_read_tokens": 40,
        "total_tokens": 125,
    }
