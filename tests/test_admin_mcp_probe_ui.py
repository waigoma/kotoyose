"""Run the real admin UI handlers with a minimal DOM and deferred fetches in Node."""

from pathlib import Path
import shutil
import subprocess

import pytest


ADMIN_JS = Path(__file__).resolve().parents[1] / "src/harness/static/admin/admin.js"

HARNESS = r"""
const fs=require('fs'),vm=require('vm'),assert=require('assert');
const source=fs.readFileSync(process.argv[1],'utf8');
const html=fs.readFileSync(process.argv[1].replace(/admin\.js$/,'index.html'),'utf8');
const htmlWrites=[];
class Element {
  constructor(tag){
    this.tagName=tag.toUpperCase();this.children=[];this.parentNode=null;this.listeners={};
    this.attributes={};this.style={};this.dataset={};this.className='';this.value='';
    this.disabled=false;this.scrollHeight=320;this._text='';
    this.classList={
      contains:value=>this.className.split(/\s+/).includes(value),
      add:(...values)=>{this.className=[...new Set(this.className.split(/\s+/).filter(Boolean).concat(values))].join(' ');},
      remove:(...values)=>{this.className=this.className.split(/\s+/).filter(value=>!values.includes(value)).join(' ');},
      toggle:(value,force)=>{const add=force===undefined?!this.classList.contains(value):force;this.classList[add?'add':'remove'](value);return add;},
    };
  }
  get firstChild(){return this.children[0]||null;}
  appendChild(child){if(child.parentNode)child.parentNode.removeChild(child);this.children.push(child);child.parentNode=this;return child;}
  removeChild(child){this.children.splice(this.children.indexOf(child),1);child.parentNode=null;return child;}
  set textContent(value){this.children.forEach(child=>child.parentNode=null);this.children=[];this._text=String(value);}
  get textContent(){return this._text+this.children.map(child=>child.textContent).join('');}
  get innerHTML(){return this.textContent.replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;');}
  set innerHTML(value){htmlWrites.push(value);this.textContent=value;}
  setAttribute(key,value){this.attributes[key]=String(value);}
  getAttribute(key){return this.attributes[key];}
  addEventListener(name,handler){(this.listeners[name]||(this.listeners[name]=[])).push(handler);}
  emit(name,event={}){return (this.listeners[name]||[]).map(handler=>handler(Object.assign({target:this,preventDefault(){},stopPropagation(){}},event)));}
  querySelectorAll(){return [];}
  querySelector(){return null;}
  focus(){}
}
const body=new Element('body');
for(const match of html.matchAll(/id="([^"]+)"/g)){const element=new Element('div');element.id=match[1];body.appendChild(element);}
function find(id,node=body){if(node.id===id)return node;for(const child of node.children){const found=find(id,child);if(found)return found;}return null;}
const windowEvents={},requests=[],timers=new Map(),historyCalls=[];
let timerId=0,confirmation=true;
const location={pathname:'/admin/ui',search:'?view=mcp&id=saved',hash:''};
const context={
  console,URLSearchParams,AbortController,Number,Object,JSON,Set,Array,Promise,
  document:{getElementById:find,createElement:tag=>new Element(tag),querySelectorAll:()=>[],querySelector:()=>null,addEventListener(){}},
  window:{innerHeight:1000,addEventListener:(name,handler)=>{(windowEvents[name]||(windowEvents[name]=[])).push(handler);}},
  localStorage:{getItem:()=>null,setItem(){}},location,
  history:Object.fromEntries(['pushState','replaceState'].map(method=>[method,(_state,_title,url)=>{historyCalls.push({method,url});location.search=new URL(url,'https://example.test').search;}])),
  confirm:()=>confirmation,
  setTimeout:(callback,delay)=>{const id=++timerId;timers.set(id,{callback,delay});return id;},
  clearTimeout:id=>timers.delete(id),setInterval:()=>0,clearInterval(){},
  requestAnimationFrame:callback=>callback(),
  fetch:(path,options)=>new Promise((resolve,reject)=>requests.push({path,options,resolve,reject})),
};
const boot="loadConfig().then(function(){if(cfg)restoreViewState(parseViewState(location.search),'replace');});";
assert(source.includes(boot),'The test must replace only the config-loading bootstrap');
vm.runInNewContext(source.replace(boot,`window.test={
  setup:function(){cfg={models:{},defaults:{},mcps:{saved:{description:'saved definition',server:{type:'stdio',command:'saved-command'}},other:{description:'other definition',server:{type:'http',url:'https://other.test/mcp'}}},settings:{}};cur={type:'mcp',id:'saved'};renderResourceForm('mcp','saved',cfg.mcps.saved,false);},
  dirty:function(){return hasUnsavedChanges();},
  render:function(){renderResourceForm('mcp','saved',cfg.mcps.saved,false);},
  newMcp:function(){handleNewResource('mcp');},
  select:selectItem,cancel:handleCancel,reload:handleReload,settings:renderSettingsForm,
  current:function(){return cur;},saved:function(){return cfg.mcps.saved.server;}
};`),context);
const app=context.window.test;app.setup();
const get=id=>find(id),result=()=>get('mcp-probe-result'),button=()=>get('mcp-probe-btn');
const begin=()=>button().emit('click')[0];
const edit=value=>{get('resource-server').value=value;get('resource-server').emit('input');};
const reply=(index,data,status=200)=>requests[index].resolve({ok:status<400,status,statusText:'error',json:async()=>data});
const fire=name=>(windowEvents[name]||[]).forEach(handler=>handler({}));
const response=(status='ok',tools=[{name:'lookup'}])=>({status,stage:'tools_list',elapsed_ms:123,tools,tool_count:tools.length,message:'Safe summary'});
const flush=async()=>{await Promise.resolve();await Promise.resolve();await Promise.resolve();};
(async()=>{
"""

CASES = {
    "draft_payload_and_safe_rendering": r"""
assert.strictEqual(requests.length,0,'rendering must not start a probe');
assert(get('mcp-probe-help').textContent.includes('未保存'));
assert(get('mcp-probe-help').textContent.includes('LLM'));
assert(get('mcp-probe-help').textContent.includes('AHS ホスト'));
assert.strictEqual(button().textContent,'疎通確認');
assert.strictEqual(button().getAttribute('aria-describedby'),'mcp-probe-help');
const draft={type:'sse',url:'https://draft.test/sse',headers:{Authorization:'Bearer private-value'}};
edit(JSON.stringify(draft));const pending=begin();
assert.strictEqual(requests.length,1);
assert.strictEqual(requests[0].path,'/admin/mcp-probe');
assert.strictEqual(requests[0].options.method,'POST');
assert.strictEqual(requests[0].options.headers['Content-Type'],'application/json');
assert.deepStrictEqual(JSON.parse(requests[0].options.body),{server:draft});
assert.strictEqual(app.saved().command,'saved-command');
assert.strictEqual(button().disabled,true);
assert.strictEqual(result().getAttribute('aria-busy'),'true');
const unsafe='<img src=x onerror=alert(1)>';
reply(0,response('ok',[{name:unsafe},{name:'search'}]));await pending;
assert.strictEqual(button().disabled,false);
assert.strictEqual(result().getAttribute('aria-busy'),'false');
assert(result().textContent.includes('ツール数: 2'));
assert(result().textContent.includes('所要時間: 0.12 秒'));
const list=result().children.find(child=>child.tagName==='UL');
assert.strictEqual(list.children[0].textContent,unsafe);
assert.strictEqual(list.children[0].children.length,0);
assert(!htmlWrites.some(value=>value.includes(unsafe)));
assert.strictEqual(get('resource-server').value,JSON.stringify(draft));
assert.strictEqual(app.dirty(),true,'probing must not save or clear dirty state');
assert.strictEqual(timers.size,0);
edit(JSON.stringify({type:'http',url:'https://changed.test/mcp'}));
assert(result().classList.contains('hidden'),'editing invalidates a completed result');
""",
    "invalid_json_and_non_objects": r"""
for(const value of ['{"secret":"do-not-echo",','null','[]','"secret"','1','true','']){
  edit(value);await begin();
  assert.strictEqual(requests.length,0);
  assert(result().textContent.includes('JSON object'));
  assert(!result().textContent.includes('do-not-echo'));
  assert.strictEqual(get('resource-server').value,value);
  assert.strictEqual(app.dirty(),true);
}
""",
    "empty_unsupported_and_failures": r"""
let pending=begin();reply(0,response('no_tools',[]));await pending;
assert(result().textContent.includes('公開ツールは 0 件'));
assert(result().textContent.includes('ツール数: 0'));
pending=begin();reply(1,{...response('tools_unsupported',[]),tool_count:null,stage:'initialize'});await pending;
assert(result().textContent.includes('tools capability は未対応'));
assert(result().textContent.includes('ツール数: 未対応'));
assert(!result().textContent.includes('公開ツールは 0 件'));
pending=begin();reply(2,{...response('error',[]),tool_count:null,stage:'cleanup',message:'Cleanup failed safely'});await pending;
assert(result().textContent.includes('疎通確認に失敗'));
assert(result().textContent.includes('段階: 終了処理'));
assert(result().classList.contains('is-error'));
pending=begin();reply(3,{status:'not-real',message:'unsafe unexpected response'});await pending;
assert(result().textContent.includes('応答を確認できません'));
assert(!result().textContent.includes('unsafe'));
""",
    "http_and_network_errors_are_safe": r"""
for(const status of [400,422,401,403,500]){
  const index=requests.length,pending=begin();
  reply(index,{detail:'private endpoint https://user:secret@example.test/mcp'},status);await pending;
  assert(result().classList.contains('is-error'));
  assert(!result().textContent.includes('secret'));
  assert.strictEqual(button().disabled,false);
}
const pending=begin();requests.at(-1).reject(new Error('private network details'));await pending;
assert(!result().textContent.includes('private'));
assert(result().textContent.includes('管理サーバー'));
assert.strictEqual(timers.size,0);
""",
    "repeated_clicks_and_editor_race": r"""
const first=begin();await begin();await begin();
assert.strictEqual(requests.length,1,'pending probe must reject duplicate clicks');
const changed='{"type":"http","url":"https://new.test/mcp"}';edit(changed);
assert.strictEqual(requests[0].options.signal.aborted,true);
assert.strictEqual(button().disabled,false);
assert(result().classList.contains('hidden'));
assert.strictEqual(app.dirty(),true);
const second=begin();reply(1,response('ok',[{name:'current'}]));await second;
reply(0,response('ok',[{name:'stale'}]));await first;
assert(result().textContent.includes('current'));
assert(!result().textContent.includes('stale'));
assert.strictEqual(get('resource-server').value,changed);
assert.strictEqual(timers.size,0);
""",
    "probe_cancel_preserves_draft": r"""
const changed='{"type":"stdio","command":"unsaved-command"}';edit(changed);
const first=begin();const cancel=get('mcp-probe-cancel');
assert.strictEqual(cancel.classList.contains('hidden'),false);
cancel.emit('click');
assert.strictEqual(requests[0].options.signal.aborted,true);
assert.strictEqual(button().disabled,false);
assert.strictEqual(get('resource-server').value,changed);
assert.strictEqual(app.dirty(),true);
assert(result().textContent.includes('中止しました'));
reply(0,response('ok',[{name:'late'}]));await first;
assert(result().textContent.includes('中止しました'));
assert(!result().textContent.includes('late'));
assert.strictEqual(timers.size,0);
const second=begin();reply(1,response());await second;
assert(result().textContent.includes('接続成功'));
""",
    "bounded_timeout_and_retry": r"""
const first=begin();assert.strictEqual(timers.size,1);
const timer=[...timers.values()][0];assert.strictEqual(timer.delay,20000);timer.callback();
assert.strictEqual(requests[0].options.signal.aborted,true);
assert.strictEqual(button().disabled,false);
assert(result().textContent.includes('20 秒でタイムアウト'));
reply(0,response());await first;
assert(result().textContent.includes('タイムアウト'));
assert.strictEqual(timers.size,0);
const second=begin();reply(1,response());await second;
assert(result().textContent.includes('接続成功'));
""",
    "rerender_and_navigation_abort": r"""
const first=begin(),oldResult=result();app.render();
assert.strictEqual(requests[0].options.signal.aborted,true);
assert.notStrictEqual(result(),oldResult);
reply(0,response('ok',[{name:'old-render'}]));await first;
assert(result().classList.contains('hidden'));
assert.strictEqual(requests.length,1);
const second=begin();app.select('mcp','other');
assert.strictEqual(requests[1].options.signal.aborted,true);
reply(1,response('ok',[{name:'old-resource'}]));await second;
assert(result().classList.contains('hidden'));
assert.strictEqual(app.current().id,'other');
assert.strictEqual(requests.length,2,'navigation does not probe the destination');
const third=begin();app.settings();
assert.strictEqual(requests[2].options.signal.aborted,true);
reply(2,response());await third;
assert.strictEqual(result(),null);
assert.strictEqual(timers.size,0);
""",
    "back_forward_and_declined_discard": r"""
let pending=begin();location.search='?view=mcp&id=other';fire('popstate');
assert.strictEqual(requests[0].options.signal.aborted,true);
reply(0,response());await pending;
assert.strictEqual(app.current().id,'other');
assert(result().classList.contains('hidden'));
pending=begin();location.search='?view=mcp&id=saved';fire('popstate');
assert.strictEqual(requests[1].options.signal.aborted,true);
reply(1,response());await pending;
assert.strictEqual(app.current().id,'saved');
assert(result().classList.contains('hidden'));
edit('{"command":"keep-this-draft"}');confirmation=false;pending=begin();
location.search='?view=mcp&id=other';fire('popstate');
assert.strictEqual(requests[2].options.signal.aborted,true);
assert.strictEqual(app.current().id,'saved');
assert.strictEqual(location.search,'?view=mcp&id=saved');
assert.strictEqual(get('resource-server').value,'{"command":"keep-this-draft"}');
assert.strictEqual(app.dirty(),true);
reply(2,response());await pending;
assert(result().classList.contains('hidden'));
assert.strictEqual(button().disabled,false);
""",
    "form_cancel_and_new_resource": r"""
edit('{"command":"unsaved"}');const pending=begin();app.cancel();
assert.strictEqual(requests[0].options.signal.aborted,true);
reply(0,response());await pending;
assert.strictEqual(JSON.parse(get('resource-server').value).command,'saved-command');
assert.strictEqual(app.dirty(),false);
assert(result().classList.contains('hidden'));
app.newMcp();assert.strictEqual(requests.length,1);
assert.strictEqual(app.current().id,'__new__');
edit('{"type":"stdio","command":"new-command"}');const newRequest=begin();
assert.strictEqual(requests[1].path,'/admin/mcp-probe');
reply(1,response());await newRequest;
assert.strictEqual(app.dirty(),true);
""",
    "reload_failure_and_bfcache_allow_retry": r"""
let pending=begin();const reloading=app.reload();
assert.strictEqual(requests[0].options.signal.aborted,true);
reply(1,{detail:'reload failed'},500);await reloading;
reply(0,response());await pending;
assert(result().classList.contains('hidden'));
pending=begin();assert.strictEqual(requests[2].path,'/admin/mcp-probe');
fire('pagehide');assert.strictEqual(requests[2].options.signal.aborted,true);
reply(2,response());await pending;
assert(result().classList.contains('hidden'));
pending=begin();reply(3,response());await pending;
assert(result().textContent.includes('接続成功'));
""",
}


@pytest.mark.skipif(shutil.which("node") is None, reason="node 未導入")
@pytest.mark.parametrize("case", CASES)
def test_admin_mcp_probe_ui(case):
    script = HARNESS + CASES[case] + "\n})().catch(error=>{console.error(error);process.exitCode=1;});"
    result = subprocess.run(
        ["node", "-e", script, str(ADMIN_JS)], capture_output=True, text=True, timeout=10,
    )
    assert result.returncode == 0, result.stdout + result.stderr
