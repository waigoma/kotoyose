"""Claude SDK option factory の単体テスト。"""

import pytest

from harness.config import AgentPreset, HarnessConfig, ModelPreset
from harness.runtime.claude_options import build_claude_options


def test_build_claude_options_translates_preset_without_global_config():
    """明示された config と preset だけから SDK option を構築する。"""
    preset = ModelPreset(
        model="claude-sonnet-5",
        thinking="enabled",
        thinking_budget_tokens=2048,
        agents={
            "reviewer": AgentPreset(
                description="review code",
                prompt="Review carefully",
                model="sonnet",
            )
        },
    )
    config = HarnessConfig(models={"coding": preset})

    options = build_claude_options(
        config,
        preset,
        model_name="coding",
        cwd_override=None,
        request_headers=None,
        env={"ANTHROPIC_API_KEY": "token"},
        session_store=None,
    )

    assert options.model == "claude-sonnet-5"
    assert options.thinking == {"type": "enabled", "budget_tokens": 2048}
    assert options.agents["reviewer"].model == "sonnet"
    assert options.env == {"ANTHROPIC_API_KEY": "token"}


def test_build_claude_options_keeps_cwd_gate_fail_closed(tmp_path):
    """Facade を迂回しても未許可の cwd override を拒否する。"""
    preset = ModelPreset(allow_cwd_override=False)
    config = HarnessConfig(models={"chat": preset})

    with pytest.raises(ValueError, match="allow_cwd_override=False"):
        build_claude_options(
            config,
            preset,
            model_name="chat",
            cwd_override=str(tmp_path),
            request_headers=None,
            env={},
            session_store=None,
        )

