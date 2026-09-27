"""Native Claude adapter の SDK 固定と、依存宣言・lock の食い違いを CI で止める。"""

from pathlib import Path
import tomllib

from harness.execution_service import NATIVE_CLAUDE_SDK_VERSION

ROOT = Path(__file__).resolve().parents[1]


def test_pyproject_and_lock_pin_the_native_claude_sdk():
    """2026-09-27 に SDK だけ上げた lock が配備され、Native の起動検査で AHS が落ちた。"""
    project = tomllib.loads((ROOT / "pyproject.toml").read_text())
    assert f"claude-agent-sdk=={NATIVE_CLAUDE_SDK_VERSION}" in project["project"]["dependencies"]
    lock = tomllib.loads((ROOT / "uv.lock").read_text())
    locked = {p["name"]: p["version"] for p in lock["package"]}
    assert locked["claude-agent-sdk"] == NATIVE_CLAUDE_SDK_VERSION
