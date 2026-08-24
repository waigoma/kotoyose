"""Cursor subagent model-tier translation tests."""

from harness.runtime.cursor import (
    _cursor_agent_models,
    _to_sdk_agents,
    build_cursor_session,
)


def test_cursor_agent_models_accept_common_tiers():
    assert _cursor_agent_models(
        {
            "haiku": "fast-model",
            "sonnet": "balanced-model",
            "opus": "max-model",
        }
    ) == {
        "haiku": "fast-model",
        "sonnet": "balanced-model",
        "opus": "max-model",
    }


def test_cursor_agent_models_reject_unknown_tier():
    import pytest

    with pytest.raises(ValueError, match="未対応の tier"):
        _cursor_agent_models({"mini": "some-model"})


def test_cursor_agent_models_reject_empty_model_id():
    import pytest

    with pytest.raises(ValueError, match="空でない文字列"):
        _cursor_agent_models({"haiku": ""})


def test_to_sdk_agents_maps_common_tier_to_cursor_model():
    from harness.config import AgentPreset

    agents = _to_sdk_agents(
        {
            "researcher": AgentPreset(
                description="research",
                prompt="research carefully",
                model="haiku",
            ),
            "reviewer": AgentPreset(
                description="review",
                prompt="review carefully",
                model="inherit",
            ),
        },
        {"haiku": "fast-model"},
    )

    assert agents["researcher"].model == "fast-model"
    assert agents["reviewer"].model == "inherit"


def test_unmapped_tier_keeps_parent_model(caplog):
    from harness.config import AgentPreset

    agents = _to_sdk_agents(
        {
            "researcher": AgentPreset(
                description="research",
                prompt="research carefully",
                model="haiku",
            )
        },
        {},
    )

    assert agents["researcher"].model is None
    assert "cursor.agent.model_alias_unsupported" in caplog.text


def test_builder_reads_cursor_agent_model_mapping(tmp_path, monkeypatch):
    from harness.config import AgentPreset, HarnessConfig, ModelPreset

    monkeypatch.setattr("harness.config._config", HarnessConfig())
    session = build_cursor_session(
        ModelPreset(
            provider="cursor",
            cwd=str(tmp_path),
            agents={
                "researcher": AgentPreset(
                    description="research",
                    prompt="research carefully",
                    model="haiku",
                )
            },
            cursor={
                "agent_models": {
                    "haiku": "fast-model",
                    "sonnet": "balanced-model",
                    "opus": "max-model",
                }
            },
        ),
        None,
        None,
    )

    assert session.agents["researcher"].model == "fast-model"


def test_subagent_tools_remain_explicitly_unsupported(caplog):
    """Cursor AgentDefinition has no generic built-in tool allowlist field."""
    from harness.config import AgentPreset

    _to_sdk_agents(
        {
            "researcher": AgentPreset(
                description="research",
                prompt="research carefully",
                tools=["Read", "Grep"],
                model="inherit",
            )
        },
        {},
    )

    assert "cursor.agent.tools_unsupported" in caplog.text
