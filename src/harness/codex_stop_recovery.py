"""通常 reconcile が、保存済み肯定観測または同じ live scope だけを照合する。"""

import asyncio

from .codex_process_stop import stop_codex_process
from .codex_provider_scope import stop_recovered_provider_scope
from .codex_stop_evidence import stop_evidence_context, validate_stop_evidence
from .process_identity import ProcessIdentity


async def recover_codex_stop(attempt: dict, result: dict) -> str:
    """古い証拠の補完は行わず、欠落・改ざん・所有不一致を unconfirmed にする。"""
    try:
        ownership = dict(result)
        raw = ownership.pop("codex_stop_evidence", None)
        if raw is not None:
            proof = validate_stop_evidence(raw, stop_evidence_context(attempt), ownership)
            if proof.confirmed():
                return "confirmed"
        scope = ownership.pop("codex_provider_scope", None)
        init = (ProcessIdentity(**scope["namespace_init"])
                if isinstance(scope, dict) and "namespace_init" in scope else None)
        outcomes = await asyncio.gather(
            stop_codex_process(ProcessIdentity(**ownership), 0, namespace_init=init),
            stop_recovered_provider_scope(attempt["id"], attempt["generation"], scope))
        return "confirmed" if outcomes == ["confirmed", "confirmed"] else "unconfirmed"
    except (KeyError, TypeError, ValueError, OSError, RuntimeError):
        return "unconfirmed"
