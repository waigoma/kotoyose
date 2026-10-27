"""通常 reconcile で保存済みの停止証拠と同じ所有範囲の終了を照合する。"""

import asyncio
from collections.abc import Awaitable, Callable

from .codex_process_stop import stop_codex_process
from .codex_provider_scope import stop_recovered_provider_scope
from .codex_stop_evidence import (
    make_namespace_stop_evidence, namespace_recovery_source, stop_evidence_context,
    validate_namespace_stop_evidence, validate_stop_evidence,
)
from .process_identity import ProcessIdentity


async def recover_codex_stop(attempt: dict, result: dict, *,
                             record_namespace_stop: Callable[[dict], Awaitable[None]] | None = None) -> str:
    """保存証拠または同じ所有範囲の停止を照合する。欠落・改ざんは unconfirmed。

    scope だけが未確認の終端では、保存済み private init と provider を pidfd で停止し、
    観測を永続化してから確定できる。親 PID や cgroup の不在だけでは確定しない。
    """
    try:
        ownership = dict(result)
        raw = ownership.pop("codex_stop_evidence", None)
        recovered = ownership.pop("codex_namespace_stop_evidence", None)
        context = stop_evidence_context(attempt) if raw is not None or recovered is not None else None
        if raw is not None:
            proof = validate_stop_evidence(raw, context, ownership)
            if proof.confirmed():
                return "confirmed"
        if recovered is not None:
            validate_namespace_stop_evidence(recovered, context, ownership, raw)
            return "confirmed"
        recoverable = False
        if raw is not None and attempt.get("finished_at") is not None and record_namespace_stop is not None:
            try:
                namespace_recovery_source(context, ownership, raw)
                recoverable = True
            except ValueError:
                pass
        scope = ownership.get("codex_provider_scope")
        init = ProcessIdentity(**scope["namespace_init"]) if recoverable else None
        root = {key: value for key, value in ownership.items() if key != "codex_provider_scope"}
        outcomes = await asyncio.gather(
            stop_codex_process(ProcessIdentity(**root), 0, namespace_init=init),
            stop_recovered_provider_scope(attempt["id"], attempt["generation"], scope))
        if outcomes == ["confirmed", "confirmed"]:
            return "confirmed"
        if recoverable and outcomes[0] == "confirmed":
            evidence = make_namespace_stop_evidence(context, ownership, raw)
            await record_namespace_stop(evidence.model_dump())
            return "confirmed"
        return "unconfirmed"
    except (KeyError, TypeError, ValueError, OSError, RuntimeError):
        return "unconfirmed"
