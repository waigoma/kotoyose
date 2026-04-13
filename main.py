"""
エントリーポイント。

起動コマンド:
  uvicorn main:app --reload
"""

from harness.app import app  # noqa: F401
