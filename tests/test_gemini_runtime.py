"""Gemini runtime adapter の最小単体テスト。"""

import asyncio

import pytest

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


class _FakeProcess:
    """asyncio.subprocess.Process を模倣する最小 stub。

    stdout/stderr には実際の asyncio.StreamReader を使い、feed_data/feed_eof で
    テストごとに出力内容を制御する。kill() の呼び出し有無を検証できるよう
    kill_called フラグを持つ。
    """

    def __init__(
        self,
        stdout: asyncio.StreamReader,
        stderr: asyncio.StreamReader,
        exit_code: int = 0,
    ) -> None:
        self.stdout = stdout
        self.stderr = stderr
        self.returncode: int | None = None
        self._exit_code = exit_code
        self.kill_called = False

    def kill(self) -> None:
        self.kill_called = True
        # 実プロセスを kill すると OS がパイプを閉じ、待機中の read() に EOF が
        # 届く。stub でも同じ挙動にしないと stderr_task が待ち続けてしまう。
        self.stdout.feed_eof()
        self.stderr.feed_eof()

    async def wait(self) -> int:
        if self.returncode is None:
            self.returncode = self._exit_code
        return self.returncode


def _make_reader(chunks: list[bytes], eof: bool = True) -> asyncio.StreamReader:
    """StreamReader に chunks を feed_data し、既定で feed_eof までしておく。"""
    reader = asyncio.StreamReader()
    for chunk in chunks:
        reader.feed_data(chunk)
    if eof:
        reader.feed_eof()
    return reader


@pytest.fixture
def patch_which(monkeypatch):
    """shutil.which が常に gemini 実行パスを返すようにする。"""
    monkeypatch.setattr("harness.runtime.gemini.shutil.which", lambda _: "/usr/bin/gemini")


async def test_stream_yields_text_and_drains_stderr_concurrently(monkeypatch, patch_which):
    """正常系: stdout の複数行から text を組み立て、stderr も並行して読み切る。"""
    stdout = _make_reader(
        [
            b'{"type": "delta", "delta": "hello"}\n',
            b'{"type": "delta", "delta": " world"}\n',
        ]
    )
    stderr = _make_reader([b"warning: something\n"])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=0)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = GeminiRuntimeSession(model="gemini-2.5-flash", cwd="/tmp/work")
    chunks = []
    result = None
    async for item in session.stream("hi"):
        if isinstance(item, str):
            chunks.append(item)
        else:
            result = item

    assert "".join(chunks) == "hello world"
    assert result is not None
    assert result.text == "hello world"
    assert fake_proc.kill_called is False


async def test_stream_raises_runtime_error_with_stderr_on_nonzero_exit(monkeypatch, patch_which):
    """非 0 終了: stderr の内容を含む RuntimeError を送出する。"""
    stdout = _make_reader([])
    stderr = _make_reader([b"boom"])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=1)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = GeminiRuntimeSession(model="gemini-2.5-flash", cwd="/tmp/work")
    with pytest.raises(RuntimeError, match="boom"):
        async for _ in session.stream("hi"):
            pass


async def test_stream_times_out_and_kills_process(monkeypatch, patch_which):
    """idle timeout 超過時 (一度も出力がないまま): プロセスを kill し、provider 名と
    timeout 秒数を含む RuntimeError を送出する。"""
    stdout = _make_reader([], eof=False)  # 進まない stdout
    stderr = _make_reader([], eof=False)
    fake_proc = _FakeProcess(stdout, stderr)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = GeminiRuntimeSession(
        model="gemini-2.5-flash",
        cwd="/tmp/work",
        config={"timeout": 0.05},
    )
    with pytest.raises(RuntimeError, match="gemini"):
        async for _ in session.stream("hi"):
            pass

    assert fake_proc.kill_called is True
