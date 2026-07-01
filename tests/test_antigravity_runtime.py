"""Antigravity runtime adapter の最小単体テスト。"""

from harness.runtime.antigravity import (
    AntigravityRuntimeSession,
    _extract_session_id,
    _extract_text_delta,
    _extract_usage,
)


def test_extracts_antigravity_conversation_id():
    """Antigravity JSON 出力の conversation を runtime_session_id として扱う。"""
    assert _extract_session_id({
        "conversation": "conv_abc",
        "text": "ok",
    }) == "conv_abc"


def test_extracts_plain_text_fields():
    """JSON 出力が来た場合は text / response 系フィールドを応答として扱う。"""
    assert _extract_text_delta({"response": "ok"}) == "ok"


def test_extracts_usage_stats():
    """stats が dict の場合は RuntimeResult.usage に使う。"""
    stats = {"input_tokens": 10, "output_tokens": 2}
    assert _extract_usage({"stats": stats}) == stats


def test_build_command_for_new_print_run():
    """新規実行は `agy --print <prompt>` を headless 実行で呼ぶ。"""
    session = AntigravityRuntimeSession(
        model="Gemini 3.5 Flash (High)",
        cwd="/tmp/work",
        config={
            "print_timeout": "30s",
            "dangerously_skip_permissions": True,
            "sandbox": True,
        },
    )
    cmd = session._build_command("Return ok")
    assert cmd[0] == "agy"
    assert cmd[:3] == ["agy", "--model", "Gemini 3.5 Flash (High)"]
    assert cmd[cmd.index("--print-timeout") + 1] == "30s"
    assert "--dangerously-skip-permissions" in cmd
    assert "--sandbox" in cmd
    assert cmd[-2:] == ["--print", "Return ok"]


def test_build_command_for_resume_uses_conversation_flag():
    """resume は Antigravity 側の conversation id を --conversation に渡す。"""
    session = AntigravityRuntimeSession(
        model=None,
        cwd="/tmp/work",
        session_id="conv_abc",
    )
    cmd = session._build_command("continue")
    assert "--conversation" in cmd
    assert cmd[cmd.index("--conversation") + 1] == "conv_abc"
