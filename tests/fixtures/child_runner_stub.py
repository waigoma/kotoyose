"""Fixture launched in a separate interpreter by the Rust/Python conformance test."""

import asyncio
import os
from pathlib import Path
import subprocess
import sys

from kotoyose import child_ops, child_runner
from kotoyose.registry import registry
from kotoyose.runtime.base import RuntimeEvent, RuntimeProviderSpec, RuntimeResult


def main():
    assert sys.argv[1:4] == ["-I", "-m", "kotoyose.child_runner"]
    home = Path(sys.argv[sys.argv.index("--home") + 1])
    with (home / "starts").open("a") as log:
        print(os.getpid(), file=log)
    child_ops.resolve_child_binary = lambda *_: home / "fake-cli"

    send = child_runner.Runner.send

    async def send_with_stuck_delta(runner, stream, kind, payload):
        await send(runner, stream, kind, payload)
        if kind == "delta" and payload["text"] == "stuck partial":
            # Let the host receive the delta while the runtime is still suspended at yield.
            await asyncio.Event().wait()

    child_runner.Runner.send = send_with_stuck_delta

    class Runtime:
        async def stream(self, prompt):
            # Both a Python print and an inherited native stdout must stay off the IPC pipe.
            print("ordinary runner stdout", flush=True)
            subprocess.run([
                sys.executable, "-I", "-c",
                "import os; assert os.read(0, 1) == b''; os.write(1, b'child stdout\\n')",
            ], check=True, close_fds=False)
            if prompt in {"cancel", "tree", "crash", "stuck"}:
                # The stub creates a descendant in another session too.
                argv = [
                    sys.executable, "-I", "-c",
                    "import subprocess, sys, time; from pathlib import Path; "
                    "child = subprocess.Popen([sys.executable, '-I', '-c', 'import time; time.sleep(30)'], "
                    "start_new_session=True); Path(sys.argv[1]).write_text(str(child.pid)); time.sleep(30)",
                    str(home / f"{prompt}.grandchild"),
                ]
                process = subprocess.Popen(argv, start_new_session=True)
                (home / f"{prompt}.pid").write_text(str(process.pid))
                try:
                    yield "stuck partial" if prompt == "stuck" else "partial"
                    if prompt == "crash":
                        await asyncio.sleep(0.05)
                        os._exit(23)
                    await asyncio.Event().wait()
                finally:
                    await asyncio.to_thread(process.wait, 2)
                    (home / "cancelled").touch()
                    if prompt == "stuck":
                        await asyncio.Event().wait()
                return
            yield "こん"
            yield "にちは"
            yield RuntimeEvent(kind="tool", tool_name="fixture")
            yield RuntimeResult(text="こんにちは", usage={"output_tokens": 2}, provider="claude")

        async def disconnect(self):
            (home / "released").touch()

    def build(_preset, _cwd, _session_id, _headers):
        with (home / "builds").open("a") as log:
            print(os.getpid(), file=log)
        return Runtime()

    registry.runtime_providers["claude"] = RuntimeProviderSpec(build, "claude")
    raise SystemExit(child_runner.main(sys.argv[4:]))


if __name__ == "__main__":
    main()
