"""Antigravity runtime adapter の最小単体テスト。"""

import asyncio

import pytest

from harness.runtime.antigravity import (
    AntigravityRuntimeSession,
    _extract_session_id,
    _extract_text_delta,
    _extract_usage,
    build_antigravity_session,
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
    """shutil.which が常に agy 実行パスを返すようにする。"""
    monkeypatch.setattr("harness.runtime.antigravity.shutil.which", lambda _: "/usr/bin/agy")


async def test_stream_yields_text_and_drains_stderr_concurrently(monkeypatch, patch_which):
    """正常系: stdout 全体から text を組み立て、stderr も並行して読み切る。"""
    stdout = _make_reader([b'{"response": "hello world"}'])
    stderr = _make_reader([b"warning: something\n"])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=0)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = AntigravityRuntimeSession(model="Gemini 3.5 Flash (High)", cwd="/tmp/work")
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

    session = AntigravityRuntimeSession(model="Gemini 3.5 Flash (High)", cwd="/tmp/work")
    with pytest.raises(RuntimeError, match="boom"):
        async for _ in session.stream("hi"):
            pass


async def test_stream_times_out_and_kills_process(monkeypatch, patch_which):
    """idle timeout 超過時 (一度も出力がないまま): プロセスを kill し、provider 名と
    timeout 秒数を含む RuntimeError を送出する。"""
    stdout = _make_reader([], eof=False)  # 進まない stdout (CLI がハング)
    stderr = _make_reader([], eof=False)
    fake_proc = _FakeProcess(stdout, stderr)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = AntigravityRuntimeSession(
        model="Gemini 3.5 Flash (High)",
        cwd="/tmp/work",
        config={"timeout": 0.05},
    )
    with pytest.raises(RuntimeError, match="antigravity"):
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


async def test_stream_reschedules_idle_timeout_on_each_chunk(monkeypatch, patch_which):
    """出力が途切れない限り idle timeout がリセットされ、合計時間が timeout を
    超えてもタイムアウトしないことを検証する (チャンク読みループでの
    asyncio.timeout().reschedule() の証明)。"""
    stdout = asyncio.StreamReader()
    stderr = _make_reader([])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=0)

    async def fake_create_subprocess_exec(*args, **kwargs):
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    # 1 byte ずつ、0.01 秒間隔で計 27 byte (0.27 秒) 流す。timeout(0.05) より
    # 各間隔は短いので reschedule が効いていればタイムアウトしないはず。
    payload = b'{"response": "hello world"}'
    chunks = [payload[i : i + 1] for i in range(len(payload))]
    feeder = asyncio.create_task(_feed_over_time(stdout, chunks, 0.01))

    session = AntigravityRuntimeSession(
        model="Gemini 3.5 Flash (High)",
        cwd="/tmp/work",
        config={"timeout": 0.05},
    )
    result = None
    async for item in session.stream("hi"):
        if not isinstance(item, str):
            result = item

    await feeder
    assert result is not None
    assert result.text == "hello world"
    assert fake_proc.kill_called is False


async def test_resolve_timeout_warns_when_config_is_string():
    """timeout が文字列指定の場合、--print-timeout 用フォールバックと衝突する
    ことに気づけるよう log.warning を出す (値は default にフォールバックする)。"""
    from structlog.testing import capture_logs

    from harness.runtime.antigravity import _resolve_timeout

    with capture_logs() as cap:
        result = _resolve_timeout({"timeout": "600"})

    assert result == 600.0  # default にフォールバック (仕様変更なし)
    warnings = [entry for entry in cap if entry.get("log_level") == "warning"]
    assert len(warnings) == 1
    assert warnings[0].get("value") == "600"


async def test_stream_prepends_preamble_when_new_conversation(monkeypatch, patch_which):
    """system_preamble あり + 新規会話 (session_id / conversation / continue いずれも
    未設定) → prompt の先頭に前置する。"""
    stdout = _make_reader([b'{"response": "ok"}'])
    stderr = _make_reader([])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=0)
    captured: dict[str, tuple] = {}

    async def fake_create_subprocess_exec(*args, **kwargs):
        captured["cmd"] = args
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = AntigravityRuntimeSession(
        model="Gemini 3.5 Flash (High)", cwd="/tmp/work", system_preamble="You are Antigravity.",
    )
    async for _ in session.stream("Hello"):
        pass

    assert captured["cmd"][-1] == "You are Antigravity.\n\nHello"


async def test_stream_omits_preamble_when_session_id_set(monkeypatch, patch_which):
    """session_id あり (resume) → 前置しない。"""
    stdout = _make_reader([b'{"response": "ok"}'])
    stderr = _make_reader([])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=0)
    captured: dict[str, tuple] = {}

    async def fake_create_subprocess_exec(*args, **kwargs):
        captured["cmd"] = args
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = AntigravityRuntimeSession(
        model=None, cwd="/tmp/work", system_preamble="pre", session_id="conv_abc",
    )
    async for _ in session.stream("Hello"):
        pass

    assert captured["cmd"][-1] == "Hello"


async def test_stream_omits_preamble_when_conversation_configured(monkeypatch, patch_which):
    """config.conversation あり (固定 conversation 運用) → 前置しない。"""
    stdout = _make_reader([b'{"response": "ok"}'])
    stderr = _make_reader([])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=0)
    captured: dict[str, tuple] = {}

    async def fake_create_subprocess_exec(*args, **kwargs):
        captured["cmd"] = args
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = AntigravityRuntimeSession(
        model=None, cwd="/tmp/work", system_preamble="pre", config={"conversation": "conv_xyz"},
    )
    async for _ in session.stream("Hello"):
        pass

    assert captured["cmd"][-1] == "Hello"


async def test_stream_omits_preamble_when_continue_configured(monkeypatch, patch_which):
    """config.continue あり → 前置しない。"""
    stdout = _make_reader([b'{"response": "ok"}'])
    stderr = _make_reader([])
    fake_proc = _FakeProcess(stdout, stderr, exit_code=0)
    captured: dict[str, tuple] = {}

    async def fake_create_subprocess_exec(*args, **kwargs):
        captured["cmd"] = args
        return fake_proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_create_subprocess_exec)

    session = AntigravityRuntimeSession(
        model=None, cwd="/tmp/work", system_preamble="pre", config={"continue": True},
    )
    async for _ in session.stream("Hello"):
        pass

    assert captured["cmd"][-1] == "Hello"


def test_build_antigravity_session_resolves_prompt_files_into_preamble(tmp_path, monkeypatch):
    """builder: prompt_file_refs で解決した本文を system_preamble に載せる。"""
    from harness.config import HarnessConfig, ModelPreset, PromptFileDefinition

    prompt = tmp_path / "role.md"
    prompt.write_text("You are Antigravity.", encoding="utf-8")
    cfg = HarnessConfig(prompt_files={"role": PromptFileDefinition(path=str(prompt))})
    preset = ModelPreset(provider="antigravity", cwd=str(tmp_path), prompt_file_refs=["role"])

    monkeypatch.setattr("harness.config._config", cfg)
    session = build_antigravity_session(preset, None, None)

    assert session.system_preamble == "You are Antigravity."


def test_build_antigravity_session_defaults_preamble_to_none_without_prompt_file_refs(tmp_path, monkeypatch):
    """既存挙動維持: prompt_file_refs 未設定の preset は system_preamble=None のまま。"""
    from harness.config import HarnessConfig, ModelPreset

    cfg = HarnessConfig()
    preset = ModelPreset(provider="antigravity", cwd=str(tmp_path))

    monkeypatch.setattr("harness.config._config", cfg)
    session = build_antigravity_session(preset, None, None)

    assert session.system_preamble is None


def test_build_antigravity_session_warns_when_mcp_refs_present(tmp_path, monkeypatch):
    """antigravity は MCP 未対応: mcp_refs が非空なら warning ログのみ出し preset は壊さない。"""
    from structlog.testing import capture_logs

    from harness.config import HarnessConfig, McpDefinition, ModelPreset

    cfg = HarnessConfig(mcps={"tool": McpDefinition(server={"command": "some-mcp"})})
    preset = ModelPreset(provider="antigravity", cwd=str(tmp_path), mcp_refs=["tool"])

    monkeypatch.setattr("harness.config._config", cfg)
    with capture_logs() as cap:
        build_antigravity_session(preset, None, None)

    warnings = [entry for entry in cap if entry.get("log_level") == "warning"]
    assert any(entry.get("event") == "antigravity.runtime_resources_unsupported" for entry in warnings)
