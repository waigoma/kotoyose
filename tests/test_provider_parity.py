"""provider の対応範囲が、実装・admin UI・設定モデルの間でずれていないか照合する。

このリポジトリは「loud に落ちず、画面や log が正しそうに見えたまま実態だけが
ずれる」形の不具合を繰り返している。2026-08-26 には、runtime に skill fallback を
入れて cursor / gemini / antigravity でも skill_refs が効くようにしながら、
admin UI の PROVIDER_CAPABILITIES を更新し忘れ、欄が隠れたままになっていた。

UI 側の可否は写しを持たず、実装 (`_unsupported_fields`) に問い合わせて比べる。
写しを置くと、その写しが古びて嘘をつく。
"""

import re
from pathlib import Path

import pytest

from harness.config import ModelPreset
from harness.runtime.translation import _unsupported_fields

ROOT = Path(__file__).resolve().parents[1]
ADMIN_JS = (ROOT / "src/harness/static/admin/admin.js").read_text(encoding="utf-8")

PROVIDERS = ("claude", "codex", "cursor", "gemini", "antigravity")

# admin UI の表示条件 (requireCapability の第 2 引数) と、それが司る共通 field。
# 空白区切りは OR。provider 名そのものも token として使われる。
UI_BLOCKS = {
    "effort": ("effort", {"effort": "high"}),
    "claude tool-policy": ("deny", {"deny": ["Bash(rm -rf*)"]}),
    "claude setting-sources": ("setting_sources", {"setting_sources": []}),
}


def _capabilities() -> dict[str, set[str]]:
    """PROVIDER_CAPABILITIES を admin.js から読む。"""
    block = re.search(r"const PROVIDER_CAPABILITIES=\{(.*?)\n\};", ADMIN_JS, re.S)
    assert block, "PROVIDER_CAPABILITIES が見つかりません"
    found = {}
    for name, tokens in re.findall(r"(\w+):new Set\(\[([^\]]*)\]\)", block.group(1)):
        found[name] = set(re.findall(r"'([^']+)'", tokens))
    return found


def _declared_tokens() -> set[str]:
    """capability として宣言されている token の全体。"""
    return set().union(*_capabilities().values())


def _used_tokens() -> set[str]:
    """requireCapability / mkResourceChoices が要求している token。"""
    used: set[str] = set()
    for requirement in re.findall(r"requireCapability\([^,]+,'([^']+)'\)", ADMIN_JS):
        used.update(requirement.split())
    for requirement in re.findall(r"mkResourceChoices\([^)]*?,'([^']+)'\)", ADMIN_JS):
        used.update(requirement.split())
    return used


def _runtime_supports(provider: str, field_kwargs: dict, field: str) -> bool:
    """実装に問い合わせる。unsupported に載らなければ対応している。"""
    preset = ModelPreset(provider=provider, **field_kwargs)
    return field not in _unsupported_fields(preset)


def test_capability_tokens_are_all_declared():
    """要求している token が誰の capability にも無ければ、その欄は永久に出ない。

    綴りを 1 文字誤るだけで欄が全 Provider から消え、しかも何のエラーも出ない。
    """
    undeclared = _used_tokens() - _declared_tokens() - set(PROVIDERS)
    assert undeclared == set(), f"どの Provider にも無い capability: {undeclared}"


def test_declared_capability_tokens_are_all_used():
    """使われない capability は、消し忘れか、欄の追加漏れのどちらか。"""
    unused = _declared_tokens() - _used_tokens() - set(PROVIDERS)
    assert unused == set(), f"要求されていない capability: {unused}"


@pytest.mark.parametrize("requirement", sorted(UI_BLOCKS))
@pytest.mark.parametrize("provider", PROVIDERS)
def test_ui_visibility_matches_runtime_support(provider: str, requirement: str):
    """UI に出る = 実装が受け付ける、が一致すること。

    出ないのに受け付ける → 設定できない機能が生まれる。
    出るのに受け付けない → 設定したのに黙って無視される。
    """
    field, kwargs = UI_BLOCKS[requirement]
    declared = _capabilities()
    assert provider in declared, f"PROVIDER_CAPABILITIES に {provider} がありません"
    capabilities = declared[provider]
    visible = any(token in capabilities for token in requirement.split())
    supported = _runtime_supports(provider, kwargs, field)
    assert visible == supported, (
        f"{provider}: UI 表示={visible} / 実装の対応={supported} ({field})"
    )


def test_provider_list_agrees_everywhere():
    """provider を増やしたとき、どこか 1 箇所を書き忘れていないこと。

    config.py の Literal が正本。runtime adapter・admin UI の capability /
    note / dropdown が揃っているかを見る。片方だけ足しても型検査は通るため、
    実行して初めて KeyError や「選べない Provider」に気づく形になっていた。
    """
    literal = re.search(
        r'provider: Literal\[([^\]]*)\] = "claude"',
        (ROOT / "src/harness/config.py").read_text(encoding="utf-8"),
    )
    assert literal, "ModelPreset.provider の Literal が見つかりません"
    declared = set(re.findall(r'"([^"]+)"', literal.group(1)))
    assert declared == set(PROVIDERS), "テスト側の PROVIDERS が古びています"

    # runtime adapter modules
    adapters = {
        path.stem
        for path in (ROOT / "src/harness/runtime").glob("*.py")
        if path.stem not in {"__init__", "base", "translation"}
    }
    assert declared <= adapters, f"adapter が無い Provider: {declared - adapters}"

    # admin UI
    assert set(_capabilities()) == declared, "PROVIDER_CAPABILITIES の顔ぶれが違う"
    notes = set(re.findall(r"^\s*(\w+):'", ADMIN_JS, re.M))
    assert declared <= notes, f"PROVIDER_NOTES が無い Provider: {declared - notes}"

    dropdown = set(
        re.findall(r"\['(\w+)','(?:Claude|Codex|Cursor|Gemini|Antigravity)[^']*'\]", ADMIN_JS)
    )
    assert dropdown == declared, f"runtime model の Provider 選択肢が違う: {dropdown}"


def test_every_provider_can_receive_individual_skills():
    """skill fallback により、skill_refs は全 Provider で届くようになった。

    native 注入できない Provider も本文を system prompt へ前置するため、
    capability から漏れると設定できるのに UI から見えない状態になる。
    """
    declared = _capabilities()
    assert set(declared) == set(PROVIDERS), "PROVIDER_CAPABILITIES の顔ぶれが違う"
    for provider, capabilities in declared.items():
        assert "skills" in capabilities, f"{provider} に skills capability が無い"
