"""runtime adapter 共通型。"""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(slots=True)
class RuntimeResult:
    """provider 実行結果を route 層向けに正規化した値。"""

    text: str
    usage: dict | None = None
    runtime_session_id: str | None = None
    provider: str = "claude"
