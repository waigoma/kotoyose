"""native coding の実開始時刻を、固定された有限期限と停止猶予へ収める。"""

import math

from .execution_resources import ExecutionError


def coding_deadlines(started: float, remaining: float, timeout: dict, hard_seconds: float) -> tuple[float, float]:
    """queue 待ちも差し引いて soft/hard 比率を保持する。猶予しか残らなければ起動前に拒否する。"""
    hard = min(hard_seconds, remaining - timeout["grace_seconds"])
    soft = hard * timeout["soft_seconds"] / timeout["hard_seconds"]
    if not all(math.isfinite(value) for value in (started, remaining, hard, soft)) or not 0 < soft < hard:
        raise ExecutionError("permission_denied", "Execution deadline has no stop grace remaining", 403)
    return started + hard, started + soft
