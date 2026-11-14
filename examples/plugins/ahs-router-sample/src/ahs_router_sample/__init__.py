"""AHS plugin のサンプル。pool alias の policy として `round_robin` を足す。

router は `(candidates, context) -> 並べた候補` の純関数。時計は context.now から読み、状態は持たない。
"""

from __future__ import annotations

from harness.plugins import PluginManifest, RouterDecl
from harness.pool_strategies import eligible


def round_robin(candidates, context):
    """使える候補を config の並びで取り、最後に選ばれた候補の次を先頭にする。"""
    usable = eligible(candidates, context)
    chosen = [(index, item.last_selected_at) for index, item in enumerate(usable) if item.last_selected_at is not None]
    if not chosen:
        return usable
    last = max(chosen, key=lambda pair: pair[1])[0]
    start = (last + 1) % len(usable)
    return usable[start:] + usable[:start]


def manifest() -> PluginManifest:
    return PluginManifest(
        name="ahs-router-sample", version="0.1.0",
        routers=(RouterDecl("round_robin", round_robin),),
    )
