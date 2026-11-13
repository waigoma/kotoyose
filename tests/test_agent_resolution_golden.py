"""本番設定の写しに対する agent 解決を黄金値で固定する。

挙動は変えない。各 models alias について、今の解決器が返す
backend・codex_execution_mode・taskhub 向け /v1/models の agent_execution と、
R8/R9 と設計 1.1 から導く道具・場所を golden.json と比較する。

再生成 (同じ関数が golden.json を上書きする):

    AHS_REGENERATE_AGENT_RESOLUTION_GOLDEN=1 \\
      uv run --extra dev pytest -q -p no:cacheprovider tests/test_agent_resolution_golden.py
"""

from __future__ import annotations

import json
import os
from pathlib import Path
from unittest.mock import patch

import yaml

from harness.codex_coding_policy import HOST_MODE
from harness.config import HarnessConfig
from harness.execution_resources import (
    NativeExecutionConfig,
    permitted_agent_execution,
    resolve_agent_model,
)
from harness.provider_jail import _trusted_binary as _real_trusted_binary

FIXTURE = Path(__file__).parent / "fixtures" / "agent_resolution"
GOLDEN = FIXTURE / "golden.json"
# execution.json は agent_cli_binary を持たない。起動時の which("claude") を
# 実在の binary に寄せず、存在確認だけを外して同じ解決を走らせる。
OFFLINE_CLAUDE = "/var/lib/ahs-a0-offline/claude"
REGEN = "AHS_REGENERATE_AGENT_RESOLUTION_GOLDEN"
CALLER = "taskhub"

# admission が agent 要求に許す道具の形。語彙は R8/R9。
TOOLS_NONE = "none"
TOOLS_SANDBOX = "sandbox-exec subset"
TOOLS_HOST = "exactly host-coding"


def _offline_claude(value: str) -> Path:
    """CLI の absolute 条件は残し、stat と実行ビットだけを外す。"""
    path = Path(value)
    if not path.is_absolute():
        return _real_trusted_binary(value)
    return path


def _which_claude(name: str, *args, **kwargs):
    if name == "claude":
        return OFFLINE_CLAUDE
    return None


def _plugin_dir_present(self: Path) -> bool:
    """skill 定義の plugin ディレクトリは解決の入力ではない。欠落で読込を落とさない。"""
    if self.name == "harness-skills" or ".claude-plugin" in self.parts:
        return True
    return _real_is_dir(self)


def _plugin_manifest_present(self: Path) -> bool:
    if self.name == "plugin.json":
        return True
    return _real_is_file(self)


_real_is_dir = Path.is_dir
_real_is_file = Path.is_file


def load_config() -> HarnessConfig:
    """写しの path は書き換えない。plugin の存在確認だけを読込中に外す。"""
    with FIXTURE.joinpath("config.yml").open(encoding="utf-8") as stream:
        data = yaml.safe_load(stream)
    with patch.object(Path, "is_dir", _plugin_dir_present), patch.object(Path, "is_file", _plugin_manifest_present):
        return HarnessConfig.model_validate(data)


def load_settings() -> NativeExecutionConfig:
    data = json.loads(FIXTURE.joinpath("execution.json").read_text(encoding="utf-8"))
    with patch("harness.execution_resources.shutil.which", _which_claude):
        return NativeExecutionConfig.model_validate(data)


def _runs(resolved, settings) -> list[dict[str, str]]:
    """解決済み profile から、admission が許す道具と走る場所を導く。

    場所は設計 1.1 の host / jail / room。Codex は profile の mode が場所を決め (R8)、
    Claude は要求が場所を決める (R9)。legacy は host の process group で、
    道具 ref の制限だけが sandbox-exec の部分集合になる。
    Claude の非 coding は host-coding を含まない要求なので none / jail。
    R8 の部分集合は Codex native にだけ掛かる。
    """
    if resolved.backend == "legacy":
        return [{"accepted_tools": TOOLS_SANDBOX, "place": "host"}]
    if resolved.backend == "native" and resolved.provider == "codex":
        if resolved.codex_execution_mode == HOST_MODE:
            return [{"accepted_tools": TOOLS_HOST, "place": "room"}]
        return [{"accepted_tools": TOOLS_SANDBOX, "place": "jail"}]
    if resolved.backend == "native" and resolved.provider == "claude":
        # agent_container が無いとちょうど host-coding の要求は断られる。
        runs = [{"accepted_tools": TOOLS_NONE, "place": "jail"}]
        if settings.agent_container is not None:
            runs.append({"accepted_tools": TOOLS_HOST, "place": "room"})
        return runs
    raise AssertionError(f"unclassified resolved backend: {resolved.backend}")


def _fact(runs: list[dict[str, str]], key: str):
    """1 通りなら文字列、要求で分かれるなら同じ添字の配列にする。"""
    values = [item[key] for item in runs]
    if len(values) == 1:
        return values[0]
    return values


def _row(alias: str, config, settings, policy) -> dict:
    """/v1/models と同じく prompt 本文は読まない。失敗は例外クラスだけを残す。"""
    published = permitted_agent_execution(alias, policy, settings, config=config)
    try:
        resolved = resolve_agent_model(alias, settings, config=config, resolve_prompts=False)
    except (OSError, ValueError) as exc:
        return {
            "accepted_tools": None,
            "agent_execution": published,
            "backend": None,
            "codex_execution_mode": None,
            "error": type(exc).__name__,
            "place": None,
        }
    provider = getattr(resolved, "provider", None)
    runs = _runs(resolved, settings)
    return {
        "accepted_tools": _fact(runs, "accepted_tools"),
        "agent_execution": published,
        "backend": resolved.backend,
        "codex_execution_mode": resolved.codex_execution_mode if provider == "codex" else None,
        "error": None,
        "place": _fact(runs, "place"),
    }


def resolution_table(config=None, settings=None) -> dict:
    """models の全 alias を名前順で解く。rootfs と auth はここでは読まない。"""
    config = load_config() if config is None else config
    settings = load_settings() if settings is None else settings
    policy = settings.callers[CALLER]
    with patch("harness.provider_jail._trusted_binary", _offline_claude):
        table = {alias: _row(alias, config, settings, policy) for alias in sorted(config.models)}
    if set(table) != set(config.models):
        raise AssertionError("resolution table dropped a models alias")
    return table


def _dump(table: dict) -> str:
    return json.dumps(table, ensure_ascii=False, indent=2, sort_keys=True) + "\n"


def test_agent_resolution_matches_golden():
    """黄金値と今の解決が 1 行もずれないこと。"""
    text = _dump(resolution_table())
    if os.environ.get(REGEN) == "1":
        GOLDEN.write_text(text, encoding="utf-8")
    assert GOLDEN.is_file(), (
        "golden.json が無い。再生成: "
        "AHS_REGENERATE_AGENT_RESOLUTION_GOLDEN=1 "
        "uv run --extra dev pytest -q -p no:cacheprovider tests/test_agent_resolution_golden.py"
    )
    assert GOLDEN.read_text(encoding="utf-8") == text
