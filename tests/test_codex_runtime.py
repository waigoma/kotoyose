"""Codex runtime adapter の最小単体テスト。"""

import asyncio

import pytest

from harness.runtime.codex import (
    CodexRuntimeSession,
    _codex_mcp_config_entries,
    _extract_session_id,
    _extract_text_delta,
    _extract_usage,
    build_codex_session,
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


def _config_flags(cmd: list[str]) -> list[str]:
    """cmd から --config の直後の値 ('key=value' 形式) だけを取り出す。"""
    return [cmd[i + 1] for i, tok in enumerate(cmd) if tok == "--config"]


def test_build_command_includes_developer_instructions_when_instructions_set():
    """instructions 設定時は --config developer_instructions=... が追加される。"""
    session = CodexRuntimeSession(
        model="gpt-5.1-codex", cwd="/tmp/work", instructions="Be terse.",
    )
    cmd = session._build_command()
    assert 'developer_instructions="Be terse."' in _config_flags(cmd)


def test_build_command_omits_developer_instructions_when_unset():
    """instructions 未設定時は従来コマンドと同一 (developer_instructions を追加しない)。"""
    session = CodexRuntimeSession(model="gpt-5.1-codex", cwd="/tmp/work")
    cmd = session._build_command()
    assert not any(flag.startswith("developer_instructions=") for flag in _config_flags(cmd))


def test_build_command_includes_stdio_mcp_config_entries():
    """stdio MCP は --config mcp_servers.<name>.command/args/env の dotted key へ変換される。"""
    session = CodexRuntimeSession(
        model="gpt-5.1-codex",
        cwd="/tmp/work",
        mcp_servers={
            "tool": {
                "command": "npx",
                "args": ["-y", "some-server"],
                "env": {"API_KEY": "xxx"},
            }
        },
    )
    flags = _config_flags(session._build_command())
    assert 'mcp_servers.tool.command="npx"' in flags
    assert 'mcp_servers.tool.args=["-y", "some-server"]' in flags
    assert 'mcp_servers.tool.env.API_KEY="xxx"' in flags


def test_codex_mcp_config_entries_for_stdio_server():
    """stdio server: command / args / env / cwd を dotted key に変換する。"""
    entries = _codex_mcp_config_entries(
        "tool",
        {
            "command": "npx",
            "args": ["-y", "some-server"],
            "env": {"API_KEY": "xxx"},
            "cwd": "/work",
        },
    )
    assert ("mcp_servers.tool.command", '"npx"') in entries
    assert ("mcp_servers.tool.args", '["-y", "some-server"]') in entries
    assert ("mcp_servers.tool.env.API_KEY", '"xxx"') in entries
    assert ("mcp_servers.tool.cwd", '"/work"') in entries


def test_codex_mcp_config_entries_for_http_server():
    """http server: url / headers を dotted key (http_headers.*) に変換する。"""
    entries = _codex_mcp_config_entries(
        "remote",
        {
            "type": "http",
            "url": "https://example.com/mcp",
            "headers": {"Authorization": "Bearer xxx"},
        },
    )
    assert ("mcp_servers.remote.url", '"https://example.com/mcp"') in entries
    assert ("mcp_servers.remote.http_headers.Authorization", '"Bearer xxx"') in entries


def test_codex_mcp_config_entries_rejects_sse_type():
    """sse (codex に相当フラグ無し) は silent ignore せず ValueError。"""
    with pytest.raises(ValueError, match="sse"):
        _codex_mcp_config_entries("remote", {"type": "sse", "url": "https://example.com/mcp"})


def test_codex_mcp_config_entries_rejects_header_template():
    """Claude 専用の {{header:...}} テンプレートは codex では未対応として拒否する。"""
    with pytest.raises(ValueError, match="request header"):
        _codex_mcp_config_entries(
            "remote",
            {
                "type": "http",
                "url": "https://example.com/mcp",
                "headers": {"Authorization": "{{header:x-token}}"},
            },
        )


def test_build_codex_session_resolves_prompt_files_into_instructions(tmp_path, monkeypatch):
    """builder: prompt_file_refs で解決した本文を instructions に載せる。"""
    from harness.config import HarnessConfig, ModelPreset, PromptFileDefinition

    prompt = tmp_path / "role.md"
    prompt.write_text("You are Codex.", encoding="utf-8")
    cfg = HarnessConfig(prompt_files={"role": PromptFileDefinition(path=str(prompt))})
    preset = ModelPreset(provider="codex", cwd=str(tmp_path), prompt_file_refs=["role"])

    monkeypatch.setattr("harness.config._config", cfg)
    session = build_codex_session(preset, None, None)

    assert session.instructions == "You are Codex."


def test_build_codex_session_resolves_mcp_refs_into_mcp_servers(tmp_path, monkeypatch):
    """builder: mcp_refs で解決した MCP 設定を mcp_servers に載せる。"""
    from harness.config import HarnessConfig, McpDefinition, ModelPreset

    cfg = HarnessConfig(mcps={"tool": McpDefinition(server={"command": "some-mcp"})})
    preset = ModelPreset(provider="codex", cwd=str(tmp_path), mcp_refs=["tool"])

    monkeypatch.setattr("harness.config._config", cfg)
    session = build_codex_session(preset, None, None)

    assert session.mcp_servers == {"tool": {"command": "some-mcp"}}


def test_build_codex_session_defaults_instructions_to_none_without_prompt_file_refs(tmp_path, monkeypatch):
    """既存挙動維持: prompt_file_refs 未設定の preset は instructions=None のまま。"""
    from harness.config import HarnessConfig, ModelPreset

    cfg = HarnessConfig()
    preset = ModelPreset(provider="codex", cwd=str(tmp_path))

    monkeypatch.setattr("harness.config._config", cfg)
    session = build_codex_session(preset, None, None)

    assert session.instructions is None
    assert session.mcp_servers == {}


class _FakeStdin:
    """CodexRuntimeSession.stream() の stdin.write/drain/close を模倣する。"""

    def __init__(self) -> None:
        self.written = b""
        self.closed = False

    def write(self, data: bytes) -> None:
        self.written += data

    async def drain(self) -> None:
        return None

    def close(self) -> None:
        self.closed = True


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
        self.stdin = _FakeStdin()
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
    """shutil.which が常に codex 実行パスを返すようにする。"""
    monkeypatch.setattr("harness.runtime.codex.shutil.which", lambda _: "/usr/bin/codex")


async def test_stream_yields_text_and_drains_stderr_concurrently(monkeypatch, patch_which):
    """正常系: stdout の複数行から text を組み立て、stderr も並行して読み切る。"""
    stdout = _make_reader(
        [
            b'{"type": "item.completed", "item": {"type": "agent_message", "text": "hello"}}\n',
            b'{"type": "item.completed", "item": {"type": "agent_message", "text": " world"}}\n',
        ]
    )
    stderr = _make_reader([b"warning: something\n"])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=0)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = CodexRuntimeSession(model="gpt-5.1-codex", cwd="/tmp/work")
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
    assert fake_proc.stdin.written == b"hi"


async def test_stream_raises_runtime_error_with_stderr_on_nonzero_exit(monkeypatch, patch_which):
    """非 0 終了: stderr の内容を含む RuntimeError を送出する。"""
    stdout = _make_reader([])
    stderr = _make_reader([b"boom"])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=1)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = CodexRuntimeSession(model="gpt-5.1-codex", cwd="/tmp/work")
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

    session = CodexRuntimeSession(
        model="gpt-5.1-codex",
        cwd="/tmp/work",
        config={"timeout": 0.05},
    )
    with pytest.raises(RuntimeError, match="codex"):
        async for _ in session.stream("hi"):
            pass

    assert fake_proc.kill_called is True


async def _feed_over_time(reader: asyncio.StreamReader, chunks: list[bytes], interval: float) -> None:
    """chunks を interval 秒間隔で feed_data し、最後に feed_eof する。

    idle timeout の reschedule が効いていることを、chunk 間隔より長い timeout
    では合計時間が timeout を超えてもタイムアウトしないことで証明するための
    ヘルパー。
    """
    for chunk in chunks:
        await asyncio.sleep(interval)
        reader.feed_data(chunk)
    reader.feed_eof()


async def test_stream_reschedules_idle_timeout_on_each_line(monkeypatch, patch_which):
    """出力が途切れない限り idle timeout がリセットされ、合計時間が timeout を
    超えてもタイムアウトしないことを検証する (asyncio.timeout().reschedule() の証明)。"""
    stdout = asyncio.StreamReader()
    stderr = _make_reader([])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=0)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    # 0.01 秒間隔で 20 行 (計 0.2 秒) 流す。timeout(0.05) より各間隔は短いので
    # reschedule が効いていればタイムアウトしないはず。
    chunks = [f'{{"type": "delta", "delta": "{i}"}}\n'.encode() for i in range(20)]
    feeder = asyncio.create_task(_feed_over_time(stdout, chunks, 0.01))

    session = CodexRuntimeSession(
        model="gpt-5.1-codex",
        cwd="/tmp/work",
        config={"timeout": 0.05},
    )
    result = None
    async for item in session.stream("hi"):
        if not isinstance(item, str):
            result = item

    await feeder
    assert result is not None
    assert result.text == "".join(str(i) for i in range(20))
    assert fake_proc.kill_called is False


async def test_stream_kills_process_on_generator_close(monkeypatch, patch_which):
    """generator が中断 (aclose) された場合もプロセスを kill する (孤児プロセス防止)。"""
    stdout = _make_reader(
        [b'{"type": "item.completed", "item": {"type": "agent_message", "text": "partial"}}\n'],
        eof=False,  # まだ CLI 実行中を模倣する
    )
    stderr = _make_reader([], eof=False)
    fake_proc = _FakeProcess(stdout, stderr)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = CodexRuntimeSession(model="gpt-5.1-codex", cwd="/tmp/work")
    agen = session.stream("hi")
    first = await agen.__anext__()
    assert first == "partial"

    await agen.aclose()

    assert fake_proc.kill_called is True


async def test_stream_kills_process_on_task_cancellation_without_false_timeout(
    monkeypatch, patch_which
):
    """外部 Task cancel でも kill されるが、timeout 未到達なら CancelledError の
    ままにする (asyncio.timeout() が無関係な cancel まで TimeoutError に
    誤変換しないことを確認する)。"""
    stdout = _make_reader([], eof=False)  # 進まない stdout
    stderr = _make_reader([], eof=False)
    fake_proc = _FakeProcess(stdout, stderr)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    # timeout 自体は長く設定し、外部からの cancel だけが起こるようにする
    session = CodexRuntimeSession(
        model="gpt-5.1-codex",
        cwd="/tmp/work",
        config={"timeout": 60},
    )

    async def consume() -> None:
        async for _ in session.stream("hi"):
            pass

    task = asyncio.create_task(consume())
    await asyncio.sleep(0.01)  # stdout 待ちで suspend するのを待つ
    task.cancel()

    with pytest.raises(asyncio.CancelledError):
        await task

    assert fake_proc.kill_called is True
