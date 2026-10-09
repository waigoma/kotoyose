"""固定 CLI の tool/transport metadata。job の model を変更せず能力を閉じる。"""

import re


def model_catalog(model: str, *, images: bool = False) -> dict:
    """network discovery に依存せず同じ model slug の制限付き catalog を返す。"""
    if not isinstance(model, str) or not re.fullmatch(r"[a-z0-9][a-z0-9._:-]{0,127}", model):
        raise ValueError("invalid_codex_model")
    return {"models": [{
        "slug": model, "display_name": model, "description": "AHS restricted native execution",
        "base_instructions": "Follow the developer instructions and use only the admitted tools.",
        "supported_reasoning_levels": [{"effort": "low", "description": "Bounded native execution"}],
        "default_reasoning_level": "low", "shell_type": "disabled", "visibility": "hide",
        "supported_in_api": True, "priority": 0, "availability_nux": None, "upgrade": None,
        "support_verbosity": False, "default_verbosity": None, "apply_patch_tool_type": None,
        "truncation_policy": {"mode": "bytes", "limit": 65536}, "experimental_supported_tools": [],
        "input_modalities": ["text", "image"] if images else ["text"], "supports_search_tool": False, "use_responses_lite": False,
        "tool_mode": "direct", "multi_agent_version": "disabled",
        "include_apps_usage_instructions": False, "supports_reasoning_summary_parameter": False,
    }]}
