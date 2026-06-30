"""Cursor runtime adapter の最小単体テスト。"""

from harness.runtime.cursor import (
    CursorRuntimeSession,
    _extract_session_id,
    _extract_text_delta,
    _extract_usage,
)


def test_extracts_cursor_chat_session_id():
    """Cursor JSONL の chat_id を runtime_session_id として扱う。"""
    assert _extract_session_id({
        "type": "chat.started",
        "chat_id": "chat_abc",
    }) == "chat_abc"


def test_extracts_message_content_text():
    """message.content 形式の assistant 出力を応答として扱う。"""
    event = {
        "type": "assistant.message",
        "message": {"content": "ok"},
    }
    assert _extract_text_delta(event) == "ok"


def test_extracts_delta_text():
    """stream-json で一般的な delta 形式をテキスト chunk として扱う。"""
    assert _extract_text_delta({"type": "delta", "delta": "hello"}) == "hello"


def test_extracts_openai_style_choice_delta_text():
    """choices[].delta.content 形式もテキスト chunk として扱う。"""
    event = {"choices": [{"delta": {"content": "hi"}}, {"delta": {"content": " there"}}]}
    assert _extract_text_delta(event) == "hi there"


def test_extracts_usage_dict():
    """usage が dict の場合は RuntimeResult.usage に使う。"""
    usage = {"input_tokens": 12, "output_tokens": 3}
    assert _extract_usage({"type": "result", "usage": usage}) == usage


def test_build_command_for_new_cursor_print_mode():
    """新規実行は `cursor-agent -p <prompt>` を headless JSONL で呼ぶ。"""
    session = CursorRuntimeSession(
        model="gpt-5.1",
        cwd="/tmp/work",
        config={"force": True, "stream_partial_output": True},
    )
    cmd = session._build_command("Return ok")
    assert cmd[0] == "cursor-agent"
    assert "--model" in cmd
    assert "--output-format" in cmd
    assert "stream-json" in cmd
    assert "--stream-partial-output" in cmd
    assert "--workspace" in cmd
    assert cmd[cmd.index("--workspace") + 1] == "/tmp/work"
    assert "--force" in cmd
    assert cmd[-2:] == ["-p", "Return ok"]


def test_build_command_for_resume_uses_resume_flag():
    """resume は Cursor 側の session id を --resume に渡す。"""
    session = CursorRuntimeSession(
        model=None,
        cwd="/tmp/work",
        session_id="chat_abc",
    )
    cmd = session._build_command("continue")
    assert "--resume" in cmd
    assert cmd[cmd.index("--resume") + 1] == "chat_abc"
