"""Gemini runtime adapter の最小単体テスト。"""

from harness.runtime.gemini import (
    GeminiRuntimeSession,
    _extract_session_id,
    _extract_text_delta,
    _extract_usage,
)


def test_extracts_gemini_session_id():
    """Gemini JSONL の sessionId を runtime_session_id として扱う。"""
    assert _extract_session_id({
        "type": "session.started",
        "sessionId": "sess_abc",
    }) == "sess_abc"


def test_extracts_text_from_content_parts():
    """Gemini content.parts 形式の assistant 出力を応答として扱う。"""
    event = {
        "type": "model",
        "candidates": [
            {"content": {"parts": [{"text": "ok"}]}},
        ],
    }
    assert _extract_text_delta(event) == "ok"


def test_extracts_delta_text():
    """stream-json で一般的な delta 形式をテキスト chunk として扱う。"""
    assert _extract_text_delta({"type": "delta", "delta": "hello"}) == "hello"


def test_extracts_usage_metadata():
    """usageMetadata は RuntimeResult.usage に使う。"""
    usage = {"promptTokenCount": 12, "candidatesTokenCount": 3}
    assert _extract_usage({"type": "result", "usageMetadata": usage}) == usage


def test_extracts_stats_as_usage():
    """Gemini CLI の JSON stats も RuntimeResult.usage に使う。"""
    stats = {"input_tokens": 12, "output_tokens": 3}
    assert _extract_usage({"type": "result", "stats": stats}) == stats


def test_build_command_for_new_headless_run():
    """新規実行は `gemini --prompt <prompt>` を headless JSONL で呼ぶ。"""
    session = GeminiRuntimeSession(
        model="gemini-2.5-flash",
        cwd="/tmp/work",
        config={"skip_trust": True, "approval_mode": "plan"},
    )
    cmd = session._build_command("Return ok")
    assert cmd[0] == "gemini"
    assert cmd[:3] == ["gemini", "--model", "gemini-2.5-flash"]
    assert "--output-format" in cmd
    assert "stream-json" in cmd
    assert "--skip-trust" in cmd
    assert cmd[cmd.index("--approval-mode") + 1] == "plan"
    assert cmd[-2:] == ["--prompt", "Return ok"]


def test_build_command_for_resume_uses_resume_flag():
    """resume は Gemini 側の session id を --resume に渡す。"""
    session = GeminiRuntimeSession(
        model=None,
        cwd="/tmp/work",
        session_id="sess_abc",
    )
    cmd = session._build_command("continue")
    assert "--resume" in cmd
    assert cmd[cmd.index("--resume") + 1] == "sess_abc"
