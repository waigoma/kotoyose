"""公式の口から外れる route の理由。認めるかどうかは決めない。"""

from __future__ import annotations

from urllib.parse import urlsplit

from .agent_spec import driver_manifest

_OFFICIAL_CLAUDE_HOSTS = frozenset({"api.anthropic.com"})


def model_family(model: str) -> str | None:
    """model id から家族を読む。分からない id は None で、codex の新しい名前を誤って外さない。"""
    text = model.lower()
    if "claude" in text:
        return "claude"
    if text.startswith("gpt-") or text.startswith(("o1", "o3", "o4")) or "codex" in text:
        return "codex"
    if "gemini" in text:
        return "gemini"
    if "grok" in text:
        return "grok"
    return None


def sanction_reasons(driver: str, model: str, endpoint: str | None) -> list[str]:
    """後で承諾が要る理由。空なら公式の組み合わせ。"""
    reasons = []
    if driver == "claude.agent-sdk" and endpoint:
        host = (urlsplit(endpoint).hostname or "").lower()
        if host not in _OFFICIAL_CLAUDE_HOSTS:
            reasons.append("unofficial_endpoint")
    provider = driver_manifest(driver).provider
    family = model_family(model)
    if provider == "claude" and family != "claude":
        reasons.append("cross_provider_model")
    elif provider == "codex" and family not in {None, "codex"}:
        reasons.append("cross_provider_model")
    elif provider == "gemini" and family not in {None, "gemini"}:
        reasons.append("cross_provider_model")
    return reasons
