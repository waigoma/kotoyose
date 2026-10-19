"""Native Codex の失敗を、本文を持たない既存分類器の値だけで投影する。"""

from .runtime.base import RuntimeEvent
from .runtime.codex import CodexTurnError


_STAGES = frozenset({"rpc_response", "thread_start", "turn_completed", "error_notification", "broker"})


class NativeCodexProviderError(ValueError):
    """従来の provider_error を維持し、安全な診断だけを既存 journal へ渡す。

    stage は既知の段階以外を unknown にし、error は本文を保持せず分類する。
    この例外は再試行、認可、停止、会計の判断を変更しない。
    """

    def __init__(self, stage: str, error: object = None, *, turn_status: object = None, http_status: object = None):
        super().__init__("provider_error")
        self.stage = stage if isinstance(stage, str) and stage in _STAGES else "unknown"
        self.classification = (CodexTurnError.from_turn_error(error, status=turn_status) if error is not None
                               else CodexTurnError(status=turn_status, http_status_code=http_status))

    def as_event(self) -> RuntimeEvent:
        """既存の Attempt ID と時刻で相関する、固定キーの診断を一件返す。"""
        return RuntimeEvent(kind="error", summary="provider_error", payload={
            "schema_version": 1,
            "failure_stage": self.stage,
            "provider_code": self.classification.code,
            "http_status": self.classification.http_status_code,
            "turn_status": self.classification.status,
        })
