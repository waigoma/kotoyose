"""plugin registry。builtin と外部 plugin は同じ registry を通る。

manifest (pydantic) は遅延 import する。registry は agent_spec から import され、
agent_spec は provider jail 内の stdlib だけの python からも読まれる。
"""

from .registry import BUILTIN_PLUGIN, PluginRejected, registry

_MANIFEST_NAMES = (
    "CONTRACT", "DriverCapabilities", "DriverDecl", "GrantScope", "PluginGrant", "PluginManifest", "RouterDecl",
    "manifest_digest",
)

__all__ = ["BUILTIN_PLUGIN", "PluginRejected", "registry", *_MANIFEST_NAMES]


def __getattr__(name: str):
    if name in _MANIFEST_NAMES:
        from . import manifest
        return getattr(manifest, name)
    raise AttributeError(name)
