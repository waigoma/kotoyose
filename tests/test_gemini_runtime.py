"""Gemini runtime adapter の最小単体テスト。"""

import asyncio
import json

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


def test_ignores_non_cli_model_candidate_shape():
    """The CLI schema does not define raw model candidates as answer events."""
    event = {
        "type": "model",
        "candidates": [
            {"content": {"parts": [{"text": "ok"}]}},
        ],
    }
    assert _extract_text_delta(event) == ""


def test_ignores_unofficial_delta_shape():
    """An unknown event named delta does not establish assistant authorship."""
    assert _extract_text_delta({"type": "delta", "delta": "hello"}) == ""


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
            b'{"type": "message", "role": "assistant", "content": "hello"}\n',
            b'{"type": "message", "role": "assistant", "content": " world"}\n',
            b'{"type": "result", "status": "success"}\n',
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


async def test_stream_raises_sanitized_runtime_error_on_nonzero_exit(monkeypatch, patch_which):
    """Do not expose raw stderr diagnostics to the client."""
    stdout = _make_reader([])
    stderr = _make_reader([b"boom"])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=1)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = GeminiRuntimeSession(model="gemini-2.5-flash", cwd="/tmp/work")
    with pytest.raises(RuntimeError, match="exit code 1") as error:
        async for _ in session.stream("hi"):
            pass
    assert "boom" not in str(error.value)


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


async def _run_events(monkeypatch, events, *, code=0, stderr=b"", config=None):
    proc = _FakeProcess(
        _make_reader([(json.dumps(event) + "\n").encode() for event in events]),
        _make_reader([stderr]), exit_code=code,
    )
    async def create(*args, **kwargs):
        return proc
    monkeypatch.setattr(asyncio, "create_subprocess_exec", create)
    session = GeminiRuntimeSession(model=None, cwd="/tmp", config=config or {})
    return session, proc


async def test_official_stream_separates_roles_tools_warnings_and_terminal(monkeypatch, patch_which):
    from harness.runtime.base import RuntimeEvent, RuntimeResult
    events = [
        {"type": "init", "session_id": "session-1", "model": "gemini-test"},
        {"type": "message", "role": "user", "content": "SECRET user prompt"},
        {"type": "message", "role": "assistant", "content": "Hello", "delta": True},
        {"type": "tool_use", "tool_name": "read_file", "tool_id": "tool-1", "parameters": {"secret": "SECRET args"}},
        {"type": "tool_result", "tool_id": "tool-1", "status": "error", "output": "SECRET tool output", "error": {"message": "SECRET"}},
        {"type": "error", "severity": "warning", "message": "SECRET warning"},
        {"type": "unknown", "output": "SECRET unknown", "text": "SECRET"},
        {"response": "SECRET untyped response"},
        {"type": "message", "role": "assistant", "content": " world", "delta": True},
        {"type": "result", "status": "success", "stats": {"input_tokens": 12, "output_tokens": 2}},
    ]
    session, proc = await _run_events(monkeypatch, events)
    items = [item async for item in session.stream("hi")]
    assert [item for item in items if isinstance(item, str)] == ["Hello", " world"]
    activities = [item for item in items if isinstance(item, RuntimeEvent)]
    assert [item.kind for item in activities] == ["tool", "tool", "warning"]
    assert "SECRET" not in repr(activities)
    result = items[-1]
    assert isinstance(result, RuntimeResult)
    assert result.text == "Hello world"
    assert result.runtime_session_id == session.session_id == "session-1"
    assert result.usage == {"input_tokens": 12, "output_tokens": 2}
    assert proc.returncode == 0


@pytest.mark.parametrize("code", [1, 42, 53])
async def test_partial_answer_plus_nonzero_exit_never_succeeds(monkeypatch, patch_which, code):
    from harness.runtime.base import RuntimeResult, RuntimeTurnError
    session, proc = await _run_events(monkeypatch, [
        {"type": "message", "role": "assistant", "content": "partial"},
        {"type": "result", "status": "success", "stats": {"input_tokens": 5}},
    ], code=code, stderr=b"SECRET bearer key")
    items = []
    with pytest.raises(RuntimeTurnError) as error:
        async for item in session.stream("hi"):
            items.append(item)
    assert items == ["partial"]
    assert not any(isinstance(item, RuntimeResult) for item in items)
    assert error.value.partial_result.text == "partial"
    assert error.value.partial_result.usage == {"input_tokens": 5}
    assert error.value.terminal_reason == "process_exit_error"
    assert "SECRET" not in str(error.value)


@pytest.mark.parametrize("ending", [
    [], [{"type": "result", "status": "error", "error": {"message": "SECRET"}}],
    [{"type": "result"}], [{"type": "result", "status": "unknown"}],
    [{"type": "error", "severity": "error", "message": "SECRET"}, {"type": "result", "status": "success"}],
])
async def test_missing_or_failed_terminal_is_not_success(monkeypatch, patch_which, ending):
    from harness.runtime.base import RuntimeTurnError
    session, proc = await _run_events(monkeypatch, [
        {"type": "message", "role": "assistant", "content": "partial"}, *ending,
    ])
    with pytest.raises(RuntimeTurnError) as error:
        await session.ask("hi")
    assert error.value.partial_result.text == "partial"
    assert "SECRET" not in str(error.value)
    assert proc.returncode == 0


async def test_plain_diagnostic_lines_are_not_answer_text(monkeypatch, patch_which):
    session, proc = await _run_events(monkeypatch, [])
    proc.stdout = _make_reader([b'SECRET diagnostic\n', b'{"type":"result","status":"success"}\n'])
    assert (await session.ask("hi")).text == ""


async def test_explicit_json_format_handles_pretty_json(monkeypatch, patch_which):
    session, proc = await _run_events(monkeypatch, [], config={"output_format": "json"})
    proc.stdout = _make_reader([json.dumps({"response": "answer", "session_id": "json-session", "stats": {"total_tokens": 8}}, indent=2).encode()])
    result = await session.ask("hi")
    assert result.text == "answer"
    assert result.runtime_session_id == "json-session"
    assert result.usage == {"total_tokens": 8}


async def test_generator_close_kills_and_reaps_process(monkeypatch, patch_which):
    session, proc = await _run_events(monkeypatch, [{"type": "message", "role": "assistant", "content": "partial"}])
    stream = session.stream("hi")
    assert await anext(stream) == "partial"
    await stream.aclose()
    assert proc.kill_called
    assert proc.returncode is not None


async def test_terminal_followed_by_hung_process_is_bounded_and_reaped(monkeypatch, patch_which):
    from harness.runtime.base import RuntimeTurnError
    session, proc = await _run_events(monkeypatch, [{"type": "result", "status": "success"}])
    proc.stderr = _make_reader([], eof=False)
    monkeypatch.setattr("harness.runtime.gemini._PROCESS_EXIT_TIMEOUT_SECONDS", 0.01)
    with pytest.raises(RuntimeTurnError) as error:
        await session.ask("hi")
    assert error.value.terminal_reason == "process_exit_timeout"
    assert proc.kill_called
    assert proc.returncode is not None


@pytest.mark.parametrize("exit_code", [0, 42])
async def test_real_jsonl_subprocess_drains_stderr_and_checks_exit(tmp_path, exit_code):
    """Real local Python process, not Gemini or a paid provider invocation."""
    import sys
    from harness.runtime.base import RuntimeTurnError
    script = tmp_path / "fake_gemini.py"
    script.write_text(
        'import json, sys\n'
        'sys.stderr.write("x" * 1000000)\n'
        'print(json.dumps({"type":"message","role":"user","content":"PRIVATE"}))\n'
        'print(json.dumps({"type":"message","role":"assistant","content":"answer"}))\n'
        'print(json.dumps({"type":"result","status":"success"}))\n'
        f'sys.exit({exit_code})\n', encoding="utf-8",
    )
    session = GeminiRuntimeSession(model=None, cwd=str(tmp_path), config={"command": [sys.executable, str(script)]})
    if exit_code:
        with pytest.raises(RuntimeTurnError) as error:
            await session.ask("hello")
        assert error.value.partial_result.text == "answer"
    else:
        assert (await session.ask("hello")).text == "answer"


async def test_real_jsonl_subprocess_close_reaps_child(tmp_path, monkeypatch):
    import sys
    real_create = asyncio.create_subprocess_exec
    processes = []
    async def create(*args, **kwargs):
        proc = await real_create(*args, **kwargs)
        processes.append(proc)
        return proc
    monkeypatch.setattr(asyncio, "create_subprocess_exec", create)
    script = tmp_path / "fake_gemini_hang.py"
    script.write_text(
        'import json, time\n'
        'print(json.dumps({"type":"message","role":"assistant","content":"partial"}), flush=True)\n'
        'time.sleep(60)\n', encoding="utf-8",
    )
    session = GeminiRuntimeSession(model=None, cwd=str(tmp_path), config={"command": [sys.executable, str(script)]})
    stream = session.stream("hello")
    assert await anext(stream) == "partial"
    await stream.aclose()
    assert len(processes) == 1
    assert processes[0].returncode is not None


@pytest.mark.parametrize("event", [
    {"type": {}}, {"type": []}, {"type": "tool_result", "status": []},
    {"type": "delta", "delta": "SECRET"}, {"type": "model", "text": "SECRET"},
])
async def test_malformed_or_unofficial_event_cannot_become_answer(monkeypatch, patch_which, event):
    session, _ = await _run_events(monkeypatch, [event, {"type": "result", "status": "success"}])
    assert (await session.ask("hi")).text == ""


@pytest.mark.parametrize("output_format", ["stream-json", "json", "text"])
async def test_slow_consumer_is_not_cancelled_by_provider_idle_timeout(monkeypatch, patch_which, output_format):
    from harness.runtime.base import RuntimeResult
    session, proc = await _run_events(monkeypatch, [
        {"type": "message", "role": "assistant", "content": "answer"},
        {"type": "result", "status": "success"},
    ], config={"timeout": 0.01, "output_format": output_format})
    if output_format == "json":
        proc.stdout = _make_reader([b'{"response":"answer"}\n'])
    elif output_format == "text":
        proc.stdout = _make_reader([b"answer"])
    stream = session.stream("hi")
    try:
        assert await anext(stream) == "answer"
        # No provider deadline may remain armed while the caller handles a chunk.
        await asyncio.sleep(0.03)
        assert isinstance(await anext(stream), RuntimeResult)
        await asyncio.sleep(0.03)
        with pytest.raises(StopAsyncIteration):
            await anext(stream)
    finally:
        await stream.aclose()
    assert not proc.kill_called
