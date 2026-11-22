"""`kotoyose-child enroll` と `kotoyose-child run`。"""

from __future__ import annotations

import argparse
import asyncio
import re
import signal
import socket
import sys
from pathlib import Path

from .child_client import ChildRejected, HostFingerprintMismatch, enroll_child, run_child
from .child_identity import default_child_home


def _default_name() -> str:
    host = socket.gethostname().split(".")[0]
    cleaned = re.sub(r"[^A-Za-z0-9_.-]", "-", host).strip("-._")[:64]
    if not cleaned or not cleaned[0].isalnum():
        return "child"
    return cleaned


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="kotoyose-child")
    sub = parser.add_subparsers(dest="command", required=True)
    enroll = sub.add_parser("enroll", help="register this machine with a one-time code")
    enroll.add_argument("code")
    enroll.add_argument("--name", default=None)
    enroll.add_argument("--home", default=None)
    run = sub.add_parser("run", help="keep a pinned connection to the host")
    run.add_argument("--home", default=None)
    return parser


def _home(value: str | None) -> Path:
    return Path(value).expanduser() if value else default_child_home()


async def _run(home: Path) -> None:
    stop = asyncio.Event()
    loop = asyncio.get_running_loop()
    for sig in (signal.SIGINT, signal.SIGTERM):
        loop.add_signal_handler(sig, stop.set)
    await run_child(home, stop=stop)


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    home = _home(args.home)
    try:
        if args.command == "enroll":
            name = args.name or _default_name()
            asyncio.run(enroll_child(args.code, home, name=name))
            print(f"enrolled {name}")
            return 0
        asyncio.run(_run(home))
        return 0
    except (ChildRejected, HostFingerprintMismatch) as exc:
        print(str(exc), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
