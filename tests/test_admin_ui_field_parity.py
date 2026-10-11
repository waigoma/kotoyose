"""pydantic モデルのフィールドが admin UI の収集コードから漏れていないか照合する。

admin の保存はいずれも定義・preset の**全置換**である
(`routes/admin.py::_save_resource` の `collection[name] = value`)。
そのため収集側が 1 フィールド送り忘れるだけで、その値は既定値へ黙って落ちる。
実際 fallback_prompt を SkillDefinition へ足したとき、skills タブが送っておらず
「タブで一度保存すると設定が消える」状態になっていた (2026-08-26)。

型検査もテストも通ってしまう類なので、ここで機械的に突き合わせる。
"""

import re
import shutil
import subprocess
from pathlib import Path

import pytest

from harness.config import (
    AgentPreset,
    McpDefinition,
    ModelPreset,
    PromptFileDefinition,
    RuntimeModelDefinition,
    SkillDefinition,
)

ADMIN_JS = Path(__file__).resolve().parents[1] / "src/harness/static/admin/admin.js"


def _preserved_keys(source: str) -> set[str]:
    """collectPreset が「専用 UI は無いが既存値を残す」と宣言している key。

    一覧を admin.js から実際に読むことで、テスト側の写しが古びるのを防ぐ。
    """
    match = re.search(
        r"if\(existing\)\{\s*\n\s*(?://[^\n]*\n\s*)*\[([^\]]*)\]\.forEach", source
    )
    assert match, "collectPreset の保持一覧が見つかりません"
    return set(re.findall(r"'([^']+)'", match.group(1)))


def _function_body(source: str, name: str) -> str:
    """`function name(` から対応する閉じ括弧までを brace 数えで取り出す。"""
    match = re.search(rf"^\s*(?:async\s+)?function {re.escape(name)}\(", source, re.M)
    assert match, f"function {name} が admin.js に見つかりません"
    start = match.start()
    depth = 0
    for index in range(start, len(source)):
        if source[index] == "{":
            depth += 1
        elif source[index] == "}":
            depth -= 1
            if depth == 0:
                return source[start : index + 1]
    raise AssertionError(f"function {name} の終端が見つかりません")


@pytest.fixture(scope="module")
def admin_js() -> str:
    return ADMIN_JS.read_text(encoding="utf-8")


def _missing(body: str, model, preserved: set[str] = frozenset()) -> list[str]:
    """収集も保持もされないフィールド名を返す。"""
    missing = []
    for field in model.model_fields:
        if field in preserved:
            continue
        # `field:` (object literal) か `definition.field` / `.field=` のいずれか。
        if re.search(rf"(^|[{{,\s]){re.escape(field)}\s*:", body, re.M):
            continue
        if re.search(rf"\.{re.escape(field)}\s*=", body):
            continue
        missing.append(field)
    return missing


def test_model_preset_fields_are_collected_or_preserved(admin_js: str):
    """preset の全 field が「収集する」か「既存値を保持する」のどちらかに収まること。

    どちらでもない field は、UI から保存した瞬間に既定値へ落ちる。
    tools: [] (ツール一切不可) が null (制限なし) へ緩むのが最悪の例。
    """
    body = _function_body(admin_js, "collectPreset")
    assert _missing(body, ModelPreset, _preserved_keys(admin_js)) == []


def test_preserved_keys_are_real_model_fields(admin_js: str):
    """保持一覧に綴り誤りや削除済み field が残っていないこと。"""
    unknown = _preserved_keys(admin_js) - set(ModelPreset.model_fields)
    assert unknown == set()


@pytest.mark.parametrize(
    "model",
    [SkillDefinition, AgentPreset, McpDefinition, PromptFileDefinition, RuntimeModelDefinition],
    ids=lambda m: m.__name__,
)
def test_resource_definition_fields_are_all_collected(admin_js: str, model):
    """個別リソースタブの収集漏れ = タブで保存するとその値が消える。"""
    body = _function_body(admin_js, "handleResourceSave")
    assert _missing(body, model) == []


@pytest.mark.skipif(shutil.which("node") is None, reason="node 未導入")
def test_admin_url_state_parser_and_serializer():
    """URL helper を Node で直接動かし、prefix と特殊文字の往復を確認する。"""
    script = r"""
const fs=require('fs'),assert=require('assert');
const source=fs.readFileSync(process.argv[1],'utf8');
const start=source.indexOf('const URL_RESOURCE_VIEWS=');
const end=source.indexOf('function currentViewState()',start);
assert(start>=0&&end>start);
const helpers=Function(source.slice(start,end)+';return {parseViewState,serializeViewState};')();
const url=helpers.serializeViewState({view:'model',id:'secretary/chat 空'},'/prefix/admin/ui','#part');
assert.strictEqual(url,'/prefix/admin/ui?view=model&id=secretary%2Fchat+%E7%A9%BA#part');
assert.deepStrictEqual(helpers.parseViewState(new URL(url,'https://example.test').search),
  {view:'model',id:'secretary/chat 空',isNew:false});
assert.deepStrictEqual(helpers.parseViewState('?view=obs-recent&detail=request-1'),
  {view:'obs-recent',detail:'request-1'});
assert.deepStrictEqual(helpers.parseViewState('?view=runtime_model&new=1'),
  {view:'runtime_model',id:'',isNew:true});
assert.strictEqual(helpers.parseViewState('?view=unknown'),null);
"""
    subprocess.run(["node", "-e", script, str(ADMIN_JS)], check=True, capture_output=True, text=True)


@pytest.mark.skipif(shutil.which("node") is None, reason="node 未導入")
def test_admin_preserves_owner_route_policy_only_for_unchanged_source(admin_js):
    """Execute the real save collector with a synthetic DOM and non-network API seam."""
    body = _function_body(admin_js, "handleResourceSave")
    script = r"""
const assert=require('assert');
const saveSource=process.argv[1];
async function collect(existing, values) {
  const fields=Object.assign({'resource-name':'route','resource-runtime-provider':'claude',
    'resource-runtime-model':'changed-model','resource-runtime-anthropic-base-url':'http://127.0.0.1:19999/v1',
    'resource-runtime-auth-token-env':'FIXTURE_TOKEN'}, values);
  let written;
  const document={getElementById:id=>({value:fields[id]||''})};
  const cfg={runtime_models:{route:existing}}, cur={id:'route',type:'runtime_model'};
  const resourceBase=()=>'/synthetic', promptDefinitionEditRevision=0;
  const RESOURCE_CONFIG={runtime_model:{collection:'runtime_models',refsField:'runtime_ref'}};
  const api=async(_,options)=>{written=JSON.parse(options.body);};
  const isCurrentItem=()=>false, renderSidebar=()=>{}, showErr=message=>{throw new Error(message);};
  const handle=eval('('+saveSource+')');
  await handle('runtime_model');
  return written;
}
(async()=>{
  const owner={provider:'claude',model:'original-model',anthropic_base_url:'http://127.0.0.1:19999/v1',
    anthropic_auth_token_env:'FIXTURE_TOKEN',subscription_only:true};
  assert.strictEqual((await collect(owner,{})).subscription_only,true);
  for(const values of [
    {'resource-runtime-anthropic-base-url':'http://127.0.0.1:20000/v1'},
    {'resource-runtime-auth-token-env':'OTHER_TOKEN'},
    {'resource-runtime-provider':'cursor'},
  ]) assert.ok(!('subscription_only' in await collect(owner,values)));
  assert.ok(!('subscription_only' in await collect({...owner,subscription_only:false},{})));
  assert.ok(!('subscription_only' in await collect({...owner,subscription_only:'true'},{})));
})().catch(error=>{console.error(error);process.exit(1);});
"""
    subprocess.run(["node", "-e", script, body], check=True, capture_output=True, text=True)
