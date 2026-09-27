"""実 subprocess 内で登録する、外部 provider を呼ばない conformance adapter。"""

import asyncio
from pathlib import Path
import signal
import sys

from harness.legacy_agent_runner import main
from harness.runtime.base import RuntimeEvent, RuntimeResult
from harness.session import RUNTIME_PROVIDER_REGISTRY, RuntimeProviderSpec


class FakeSession:
    def __init__(self, preset, cwd, session_id, headers):
        assert session_id is None and headers is None
        assert not preset.allow_cwd_override
        self.cwd = Path(cwd)
        self.mode = preset.cursor.get("test_mode", "success")
        self.max_turns = None

    async def stream(self, prompt):
        (self.cwd / "candidate.txt").write_text(prompt)
        (self.cwd / "max_turns").write_text(str(self.max_turns))
        yield RuntimeEvent(kind="tool_use", tool_name="write_file", summary="candidate.txt")
        if self.mode in {"cancel", "deadline"}:
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            child = await asyncio.create_subprocess_exec(
                sys.executable, "-c", "import signal,time; signal.signal(signal.SIGTERM,signal.SIG_IGN); time.sleep(300)",
            )
            (self.cwd / "child.pid").write_text(str(child.pid))
            await asyncio.sleep(300)
        if self.mode == "error":
            raise RuntimeError("secret must not be published")
        text = "x" * 4096 if self.mode == "overflow" else "legacy output"
        yield text
        yield RuntimeResult(text, None if self.mode == "unknown_usage" else {
            "input_tokens": 7, "output_tokens": 5, "total_cost_usd": 0.25,
        }, provider="cursor")

    async def disconnect(self):
        (self.cwd / "disconnected").touch()


RUNTIME_PROVIDER_REGISTRY["cursor"] = RuntimeProviderSpec(FakeSession, "cursor")

if __name__ == "__main__":
    main()
