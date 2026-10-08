"""管理者が固定した Codex binary を空の HOME と filesystem で起動する。"""

import os
import shutil
import sys

from .provider_jail import _trusted_binary, build_jail_command, provider_environment


def main() -> None:
    """host 設定や環境を継承せず exec する。bwrap 不在では起動しない。"""
    binary = _trusted_binary(os.environ.get("AHS_NATIVE_CODEX_BINARY", ""))
    command = build_jail_command(binary, sys.argv[1:], provider="codex")
    bwrap = shutil.which("bwrap")
    if not bwrap:
        raise RuntimeError("bubblewrap (bwrap) is required")
    os.execve(bwrap, command, provider_environment(os.environ, provider="codex"))


if __name__ == "__main__":
    main()
