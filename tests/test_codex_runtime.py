"""Codex runtime adapter の最小単体テスト。"""

from harness.runtime.codex import (
    CodexRuntimeSession,
    _extract_session_id,
    _extract_text_delta,
    _extract_usage,
)


def test_extracts_thread_started_session_id():
    """Codex JSONL の thread.started から thread_id を取り出す。"""
    assert _extract_session_id({
        "type": "thread.started",
        "thread_id": "thread_abc",
    }) == "thread_abc"


def test_extracts_agent_message_text():
    """実機確認済みの item.completed agent_message text を応答として扱う。"""
    event = {
        "type": "item.completed",
        "item": {"type": "agent_message", "text": "ok"},
    }
    assert _extract_text_delta(event) == "ok"


def test_extracts_turn_completed_usage():
    """turn.completed の usage は RuntimeResult.usage に使う。"""
    usage = {"input_tokens": 10, "output_tokens": 2}
    assert _extract_usage({"type": "turn.completed", "usage": usage}) == usage


def test_build_command_for_new_exec_places_parent_options_before_prompt():
    """新規実行は `codex exec` の親 options の後に stdin prompt を渡す。"""
    session = CodexRuntimeSession(
        model="gpt-5.1-codex",
        cwd="/tmp/work",
        config={"sandbox": "read-only", "skip_git_repo_check": True},
    )
    cmd = session._build_command()
    assert cmd[:3] == ["codex", "exec", "--model"]
    assert "--cd" in cmd
    assert "--json" in cmd
    assert cmd[-1] == "-"


def test_build_command_for_resume_uses_exec_subcommand():
    """resume は `codex exec` 親 options の後に subcommand と session id を置く。"""
    session = CodexRuntimeSession(
        model="gpt-5.1-codex",
        cwd="/tmp/work",
        session_id="thread_abc",
    )
    cmd = session._build_command()
    assert "resume" in cmd
    assert cmd[-3:] == ["resume", "thread_abc", "-"]
