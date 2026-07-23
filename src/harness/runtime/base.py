"""runtime adapter 共通型。"""

from __future__ import annotations

from collections.abc import AsyncIterator
from dataclasses import dataclass
from typing import Protocol, runtime_checkable


@dataclass(slots=True)
class RuntimeEvent:
    """runtime 内の進捗を route 層へ伝える構造化イベント。"""

    kind: str
    tool_name: str | None = None
    summary: str | None = None
    payload: dict | None = None


@dataclass(slots=True)
class RuntimeResult:
    """provider 実行結果を route 層向けに正規化した値。"""

    text: str
    usage: dict | None = None
    runtime_session_id: str | None = None
    provider: str = "claude"


@runtime_checkable
class RuntimeSession(Protocol):
    """provider 差分を隠して route / session 層が扱う実行セッション。"""

    provider: str

    async def disconnect(self) -> None:
        """セッションの接続・子プロセス等を解放する。"""
        ...

    async def ask(self, prompt: str) -> RuntimeResult:
        """非ストリーミング実行結果を正規化して返す。"""
        ...

    def stream(self, prompt: str) -> AsyncIterator[str | RuntimeEvent | RuntimeResult]:
        """テキスト chunk、進捗イベント、最後の実行結果を順に返す。"""
        ...
