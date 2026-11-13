"""Run the real Codex sandbox UI helpers and preset collector without a browser or network."""

import shutil
import subprocess
from pathlib import Path

import pytest

ADMIN_JS = Path(__file__).resolve().parents[1] / "src/harness/static/admin/admin.js"
pytestmark = pytest.mark.skipif(shutil.which("node") is None, reason="node is not installed")


JS_SETUP = r"""
const fs=require('fs'),assert=require('assert');
const source=fs.readFileSync(process.argv[1],'utf8');
let dirty=0, fields={}, cfg={models:{},routes:{}},cur={type:'new',id:'__new__'};
const deny=[],collectSelectedResources=()=>[],collectCursorModelParams=()=>({});
const markDirty=()=>{dirty++;};
const element=tag=>({tag,children:[],dataset:{},listeners:{},value:'',
  appendChild(child){this.children.push(child);return child;},
  addEventListener(event,handler){this.listeners[event]=handler;}});
const document={createElement:element,getElementById:id=>fields[id]||null};
const mkBlock=()=>element('block'),mkLabel=text=>({textContent:text}),mkHelp=mkLabel;
const requireCapability=(el,capability)=>{el.capability=capability;return el;};
const start=source.indexOf('const CODEX_SANDBOX_MODES=');
const end=source.indexOf('function renderForm(',start);
assert(start>=0&&end>start);
const helpers=eval('(function(){'+source.slice(start,end)+';return {renderCodexSandbox,codexAdvancedConfig,collectCodexSandbox,selectedPresetProvider,renderExecutionEnvironment,updateExecutionEnvironmentFields,collectExecutionEnvironment,executionEnvironmentError};})()');
const {renderCodexSandbox,codexAdvancedConfig,collectCodexSandbox,selectedPresetProvider,
  renderExecutionEnvironment,updateExecutionEnvironmentFields,collectExecutionEnvironment,executionEnvironmentError}=helpers;
const collectorStart=source.indexOf('function collectPreset(){');
const collectorEnd=source.indexOf('async function handleSave()',collectorStart);
const collectPreset=eval('('+source.slice(collectorStart,collectorEnd).trim()+')');
function render(codex,isNew=false){
  const block=renderCodexSandbox({codex},isNew);
  const select=block.children.find(el=>el.id==='f-codex-sandbox');
  return {block,select};
}
function change(select,value){select.value=value;select.listeners.change();}
function collect(existing,options={}){
  cfg={models:existing?{saved:existing}:{},routes:Object.fromEntries(Object.entries(options.runtimes||{}).map(([name,route])=>[name,{driver:route.provider+".fixture"}]))};
  cur=options.clone?{type:'new',id:'__new__',clonePreset:existing}:
    existing?{type:'model',id:'saved'}:{type:'new',id:'__new__'};
  const codex=existing&&existing.codex||{};
  const {select}=render(codex,!existing);
  const environmentBlock=renderExecutionEnvironment(existing||{});
  const environment=environmentBlock.children.find(el=>el.id==='f-execution-environment');
  fields={
    'f-model':{value:'fixture-model'},'f-cwd':{value:'/fixture'},'f-mcp':{value:'{}'},
    'f-provider':{value:options.provider||'codex'},'f-route':{value:options.runtimeRef||''},
    'f-codex-config':{value:JSON.stringify(codexAdvancedConfig(codex))},
    'f-codex-sandbox':select,
    'f-execution-environment':environment,
    'execution-environment-help':environmentBlock.children.find(el=>el.id==='execution-environment-help'),
  };
  if(options.environment!==undefined)change(environment,options.environment);
  if(options.value)change(select,options.value);
  if(options.advanced!==undefined)fields['f-codex-config'].value=JSON.stringify(options.advanced);
  if(options.fields)Object.assign(fields,options.fields);
  return collectPreset();
}
"""


def run_node(script: str):
    result = subprocess.run(
        ["node", "-e", JS_SETUP + script, str(ADMIN_JS)], check=False, capture_output=True, text=True
    )
    assert result.returncode == 0, result.stdout + result.stderr


def test_three_selectable_modes_and_accurate_help():
    run_node(r"""
const {block,select}=render({},true);
assert.strictEqual(block.capability,'codex');
assert.deepStrictEqual(select.children.filter(el=>!el.disabled).map(el=>el.value),
  ['read-only','workspace-write','danger-full-access']);
assert.strictEqual(select.value,'workspace-write');
const help=block.children.map(el=>el.textContent||'').join(' ');
for(const text of ['外側の AHS 境界','sandbox_exec_v1','externalSandbox','.git / .codex / .agents','SDK の既定'])
  assert.ok(help.includes(text),text);
assert.strictEqual(render({}).select.value,'');
assert.strictEqual(render({sandbox:null}).select.value,'');
assert.strictEqual(render({sandbox:'full-access'}).select.value,'danger-full-access');
assert.strictEqual(render({sandbox:'externalSandbox'}).select.value,'');
change(select,'read-only');
assert.strictEqual(select.dataset.touched,'true');
assert.strictEqual(dirty,1);
// Cancel/reopen starts from the persisted value, never the previous touched state.
const reopened=render({}).select;
assert.strictEqual(reopened.dataset.touched,'false');
assert.strictEqual(reopened.value,'');
""")


def test_execution_environment_provider_matrix_and_historical_preservation():
    run_node(r"""
for(const provider of ['codex','claude','cursor','gemini','antigravity']){
  for(const value of [undefined,null]){
    const existing={provider,codex:{}};
    if(value!==undefined)existing.execution_environment=value;
    for(const clone of [false,true]){
      const saved=collect(existing,{provider,clone});
      assert.strictEqual(saved.execution_environment,value);
      const json=JSON.parse(JSON.stringify(saved));
      assert.strictEqual('execution_environment' in json,value!==undefined);
      assert.strictEqual(collect(saved,{provider}).execution_environment,value);
    }
  }
  assert.ok(!('execution_environment' in JSON.parse(JSON.stringify(collect(null,{provider})))));
  for(const environment of ['isolated','host']){
    const supported=provider==='codex'||(provider!=='claude'&&environment==='host');
    if(supported)assert.strictEqual(collect(null,{provider,environment}).execution_environment,environment);
    else assert.throws(()=>collect(null,{provider,environment}),/未対応|host のみ/);
  }
}
assert.throws(()=>collect({provider:'codex',execution_environment:'unknown',codex:{}}),/未対応/);
assert.strictEqual(collect({execution_environment:'host',codex:{}},{environment:''}).execution_environment,null);
assert.strictEqual(collect({execution_environment:'host',codex:{}},{clone:true}).execution_environment,'host');
assert.strictEqual(collectExecutionEnvironment(null,{execution:'native'},'claude','native'),undefined);
assert.throws(()=>collectExecutionEnvironment(null,{execution_environment:'host'},'codex','native'),/execution=native/);
// Referenced runtime provider controls validation, not the hidden direct provider.
assert.throws(()=>collect(null,{provider:'codex',environment:'host',runtimeRef:'claude',
  runtimes:{claude:{provider:'claude'}}}),/Claude/);
assert.strictEqual(collect(null,{provider:'claude',environment:'isolated',runtimeRef:'codex',
  runtimes:{codex:{provider:'codex'}}}).execution_environment,'isolated');
""")


def test_isolated_policy_is_explicit_and_host_sandbox_preference_is_inactive():
    run_node(r"""
for(const sandbox of [undefined,null,'read-only','workspace-write','danger-full-access']){
  const codex={timeout:120};if(sandbox!==undefined)codex.sandbox=sandbox;
  const isolated=collect({provider:'codex',codex},{environment:'isolated'});
  assert.deepStrictEqual(isolated.codex,codex);
  assert.strictEqual(fields['f-codex-sandbox'].disabled,true);
  const host=collect(isolated,{environment:'host'});
  assert.deepStrictEqual(host.codex,codex);
  assert.strictEqual(fields['f-codex-sandbox'].disabled,false);
}
const fresh=collect(null,{environment:'isolated'});
assert.ok(!('sandbox' in fresh.codex));
const oldAlias={provider:'codex',codex:{sandbox:'full-access',timeout:30}};
assert.deepStrictEqual(collect(oldAlias,{environment:'isolated'}).codex,oldAlias.codex);
assert.strictEqual(collect(oldAlias,{environment:'host'}).codex.sandbox,'danger-full-access');
assert.strictEqual(collect(oldAlias).codex.sandbox,'full-access');
collect(null,{environment:'host'});
assert.strictEqual(fields['f-codex-sandbox'].value,'workspace-write');
const environment=fields['f-execution-environment'];
const sandbox=fields['f-codex-sandbox'];
fields['codex-sandbox-environment-note']={textContent:''};
change(environment,'isolated');
assert.strictEqual(sandbox.disabled,true);
assert.match(fields['codex-sandbox-environment-note'].textContent,/externalSandbox \/ restricted/);
assert.match(fields['codex-sandbox-environment-note'].textContent,/host 用の保存設定/);
assert.match(fields['execution-environment-help'].textContent,/Agent API/);
assert.match(fields['execution-environment-help'].textContent,/chat \/ session/);
change(environment,'host');
assert.strictEqual(sandbox.disabled,false);
assert.match(fields['codex-sandbox-environment-note'].textContent,/workspace-write/);
assert.match(fields['execution-environment-help'].textContent,/credential 隔離はなく/);
assert.match(fields['execution-environment-help'].textContent,/CPU \/ RAM \/ PID 上限保証はありません/);
assert.match(fields['execution-environment-help'].textContent,/danger-full-access は AHS の隔離内で動く設定ではありません/);
// Provider changes mark unsupported options disabled without silently replacing a selection.
change(environment,'isolated');
updateExecutionEnvironmentFields('cursor');
assert.strictEqual(environment.value,'isolated');
assert.strictEqual(environment.children.find(el=>el.value==='isolated').disabled,true);
assert.strictEqual(environment.children.find(el=>el.value==='host').disabled,false);
assert.match(fields['execution-environment-help'].textContent,/host のみ/);
updateExecutionEnvironmentFields('claude');
assert.strictEqual(environment.children.find(el=>el.value==='host').disabled,true);
assert.match(fields['execution-environment-help'].textContent,/Claude/);
// Reopening after cancel discards the unsaved environment selection.
const reopened=renderExecutionEnvironment({});
const reset=reopened.children.find(el=>el.id==='f-execution-environment');
assert.strictEqual(reset.value,'');
assert.strictEqual(reset.dataset.touched,'false');
""")


def test_new_defaults_and_route_provider():
    run_node(r"""
assert.strictEqual(collect(null).codex.sandbox,'workspace-write');
assert.ok(!('sandbox' in collect(null,{provider:'claude'}).codex));
assert.strictEqual(collect(null,{provider:'claude',runtimeRef:'codex-runtime',
  runtimes:{'codex-runtime':{provider:'codex'}}}).codex.sandbox,'workspace-write');
assert.ok(!('sandbox' in collect(null,{provider:'codex',runtimeRef:'claude-runtime',
  runtimes:{'claude-runtime':{provider:'claude'}}}).codex));
""")


def test_existing_omission_null_modes_and_clones_round_trip():
    run_node(r"""
for(const value of [undefined,null,'read-only','workspace-write','danger-full-access','full-access']){
  const codex={timeout:120,config:{fixture:true}};
  if(value!==undefined)codex.sandbox=value;
  const existing={provider:'codex',codex,tools:[],require_isolation:true};
  for(const clone of [false,true]){
    const saved=collect(existing,{clone});
    assert.deepStrictEqual(saved.codex,codex);
    assert.deepStrictEqual(saved.tools,[]);
    assert.strictEqual(saved.require_isolation,true);
    assert.deepStrictEqual(collect(saved).codex,codex);
  }
  for(const chosen of ['read-only','workspace-write','danger-full-access']){
    const saved=collect(existing,{value:chosen});
    assert.strictEqual(saved.codex.sandbox,chosen);
    assert.strictEqual(saved.codex.timeout,120);
    assert.deepStrictEqual(saved.codex.config,{fixture:true});
    assert.deepStrictEqual(collect(saved).codex,saved.codex);
  }
}
""")


def test_advanced_json_has_one_source_and_preserves_endpoint_fields():
    run_node(r"""
const original={sandbox:'read-only',timeout:30,model_provider:{id:'fixture',base_url:'http://fixture.invalid',
  wire_api:'responses',http_headers:{'X-Fixture':'retained'}}};
assert.deepStrictEqual(codexAdvancedConfig(original),{timeout:30});
const saved=collect({codex:original},{value:'workspace-write',fields:{
  'f-codex-mp-id':{value:'fixture'},'f-codex-mp-base-url':{value:'http://fixture.invalid'},
  'f-codex-mp-env-key':{value:''}}});
assert.strictEqual(saved.codex.sandbox,'workspace-write');
assert.deepStrictEqual(saved.codex.model_provider,original.model_provider);
assert.deepStrictEqual(original.sandbox,'read-only');
assert.throws(()=>collect(null,{advanced:{sandbox:'danger-full-access'}}),/専用欄/);
for(const invalid of [null,[],42,'workspace-write'])
  assert.throws(()=>collect(null,{advanced:invalid}),/JSON object/);
assert.throws(()=>collect({codex:{sandbox:'externalSandbox'}}),/未対応/);
assert.strictEqual(collect({codex:{sandbox:'externalSandbox'}},{value:'read-only'}).codex.sandbox,'read-only');
assert.throws(()=>collect(null,{value:'externalSandbox'}),/選択/);
const bypass={codex:{dangerously_bypass_approvals_and_sandbox:true}};
assert.deepStrictEqual(collect(bypass).codex,bypass.codex);
assert.throws(()=>collect(bypass,{value:'read-only'}),/dangerously_bypass/);
assert.throws(()=>collect(null,{advanced:bypass.codex}),/dangerously_bypass/);
assert.strictEqual(collect(bypass,{value:'read-only',advanced:{}}).codex.sandbox,'read-only');
""")
