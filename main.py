"""
エントリーポイント。

起動コマンド:
  uvicorn main:app --reload
"""

from secretary.app import app  # noqa: F401
