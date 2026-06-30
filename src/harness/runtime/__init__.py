"""runtime provider 抽象。

OpenAI 互換 API の外面を保ちながら、Claude / Codex / Cursor / Gemini などの実行系を
差し替えではなく並存させるための内部境界を置く。
"""

from .base import RuntimeResult
from .claude import ClaudeRuntimeSession
from .codex import CodexRuntimeSession
from .cursor import CursorRuntimeSession
from .gemini import GeminiRuntimeSession

__all__ = [
    "RuntimeResult",
    "ClaudeRuntimeSession",
    "CodexRuntimeSession",
    "CursorRuntimeSession",
    "GeminiRuntimeSession",
]
