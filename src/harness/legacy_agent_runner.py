"""stdin job から legacy session を作り、stdout を内部 JSONL 専用にする子 process。"""

from __future__ import annotations

import asyncio
from dataclasses import asdict
import json
import math
import os
import sys


def _usage(raw: dict | None) -> dict:
    """provider が実際に報告した値だけを使い、欠損を 0 にしない。"""
    raw = raw or {}
    values = {}
    for key, aliases in {
        "cost": ("cost", "total_cost_usd", "cost_usd"),
        "input_tokens": ("input_tokens", "prompt_tokens"),
        "output_tokens": ("output_tokens", "completion_tokens"),
    }.items():
        value = next((raw[name] for name in aliases if raw.get(name) is not None), None)
        valid = isinstance(value, (float, int)) and not isinstance(value, bool) and math.isfinite(value) and value >= 0
        values[key] = value if valid else None
    return {"source": "reported" if any(value is not None for value in values.values()) else "unknown", **values}


async def run(job: dict, emit) -> None:
    """chat session cache / resume を使わず、毎回 fresh provider session を構築する。"""
    from . import config
    from .runtime.base import RuntimeEvent, RuntimeResult
    from .session import RUNTIME_PROVIDER_REGISTRY
    from .legacy_runtime import resolve_legacy_model

    config._config = config.HarnessConfig.model_validate(job["config"])
    _, preset = resolve_legacy_model(job["legacy_model"])
    session = RUNTIME_PROVIDER_REGISTRY[preset.provider].builder(preset, job["workspace"], None, None)
    # adapters が max_turns を公開した場合だけ渡す。非対応は snapshot に明記する。
    if hasattr(session, "max_turns"):
        session.max_turns = job["max_turns"]
    result = None
    output_bytes = 0
    try:
        prompt = job["instructions"] + "\n\n" + job["prompt"]
        async for item in session.stream(prompt):
            if isinstance(item, RuntimeResult):
                result = item
                if len(item.text.encode("utf-8")) > job["output_limit_bytes"]:
                    emit({"type": "error", "reason": "output_limit_exceeded"})
                    return
            elif isinstance(item, str):
                output_bytes += len(item.encode("utf-8"))
                if output_bytes > job["output_limit_bytes"]:
                    emit({"type": "error", "reason": "output_limit_exceeded"})
                    return
                emit({"type": "event", "payload": {"kind": "text", "text": item}})
            elif isinstance(item, RuntimeEvent):
                if item.kind == "error":
                    raise RuntimeError("provider_error")
                emit({"type": "event", "payload": asdict(item)})
        if result is None:
            raise RuntimeError("provider_result_missing")
    finally:
        await session.disconnect()
    emit({"type": "result", "text": result.text, "usage": _usage(result.usage)})


def main() -> None:
    """provider の通常 stdout を分離し、group leader を親の停止処理まで保持する。"""
    protocol = os.fdopen(os.dup(sys.stdout.fileno()), "w", buffering=1)
    os.dup2(sys.stderr.fileno(), sys.stdout.fileno())

    def emit(message):
        protocol.write(json.dumps(message, ensure_ascii=True) + "\n")

    try:
        job = json.loads(sys.stdin.readline())
        asyncio.run(run(job, emit))
    except Exception:
        emit({"type": "error", "reason": "provider_error"})
    # 親が process group を停止して wait するまで PID を再利用させない。
    import signal
    while True:
        signal.pause()


if __name__ == "__main__":
    main()
