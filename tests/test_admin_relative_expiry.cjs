// Offline DOM smoke tests of the actual admin native-settings render/collect functions.
const {test}=require('node:test');
const assert=require('node:assert/strict');
const fs=require('node:fs');
const vm=require('node:vm');
const path=require('node:path');
function setup(native,enabled=true){
  const elements=new Map();
  class Element{
    constructor(tag){this.tagName=tag.toUpperCase();this.children=[];this.value='';this.dataset={};this.listeners={};this.classes=new Set();this.classList={
      add:(...names)=>names.forEach(n=>this.classes.add(n)),
      contains:n=>this.classes.has(n),
      toggle:(n,v)=>{const yes=v===undefined?!this.classes.has(n):v;yes?this.classes.add(n):this.classes.delete(n);return yes;},
    };}
    set value(v){this._value=String(v);}get value(){return this._value;}
    set id(v){this._id=v;elements.set(v,this);}get id(){return this._id;}
    set className(v){this.classes=new Set(v.split(' '));}get className(){return [...this.classes].join(' ');}
    appendChild(child){this.children.push(child);child.parentElement=this;return child;}
    addEventListener(type,fn){this.listeners[type]=fn;}
    setAttribute(key,value){this[key]=value;}
    querySelectorAll(){return this.children;}
  }
  const context={document:{createElement:t=>new Element(t),createTextNode:t=>({textContent:t}),getElementById:id=>elements.get(id)},
    nativeOptions:{enabled,callers:[]},cur:{type:'model',id:'alias'},cfg:{models:{alias:{native}}},
    mkBlock:()=>new Element('div'),mkLabel:()=>new Element('label'),mkHelp:()=>new Element('p'),mkSection:()=>new Element('div'),markDirty:()=>{}};
  vm.createContext(context);
  const source=fs.readFileSync(path.join(__dirname,'../src/harness/static/admin/admin.js'),'utf8');
  vm.runInContext(source.slice(source.indexOf('const NATIVE_MIB='),source.indexOf('function renderForm(')),context);
  context.renderNativeSettings(new Element('div'),{execution:'native',native});
  return {context,e:elements};
}
const common={callers:['caller'],workspace_path:'/tmp/fixed',caller_workspace_ref:'workspace:fixed',policy_ref:'policy:fixed',runtime_profile:'profile:fixed',instructions:'Classify only.'};
test('relative render and unrelated edit preserve only relative expiry',()=>{
  const {context,e}=setup({...common,expires_after_seconds:123});
  assert.equal(e.get('native-expiry-mode').value,'relative');
  assert.equal(Number(e.get('native-expiry-seconds').value),123);
  e.get('native-instructions').value='Classify supplied text.';
  const result=context.collectNativeSettings();
  assert.equal(result.expires_after_seconds,123);assert.equal('expires_at' in result,false);
  assert.equal(result.workspace_path,common.workspace_path);assert.equal(result.runtime_profile,common.runtime_profile);
});
test('absolute render and explicit mode changes serialize exactly one mode',()=>{
  const {context,e}=setup({...common,expires_at:'2030-01-01T12:00:00Z'});
  let result=context.collectNativeSettings();assert.ok(result.expires_at);assert.equal('expires_after_seconds' in result,false);
  e.get('native-expiry-mode').value='relative';e.get('native-expiry-mode').listeners.change();
  result=context.collectNativeSettings();assert.equal(result.expires_after_seconds,300);assert.equal('expires_at' in result,false);
  assert.ok(e.get('native-expiry').parentElement.classList.contains('hidden'));
  e.get('native-expiry-mode').value='absolute';e.get('native-expiry-mode').listeners.change();
  result=context.collectNativeSettings();assert.ok(result.expires_at);assert.equal('expires_after_seconds' in result,false);
});
test('disabled native config retains relative mode without edit controls',()=>{
  const {context,e}=setup({...common,expires_after_seconds:86400},false);
  assert.equal(e.get('native-expiry-mode').disabled,true);assert.equal(e.get('native-expiry-seconds').disabled,true);
  assert.equal(context.collectNativeSettings().expires_after_seconds,86400);
});
test('relative invalid value is warned and never replaced with absolute mode',()=>{
  const {context,e}=setup({...common,expires_after_seconds:123});
  e.get('native-expiry-seconds').value='1.5';context.updateNativeHints();
  assert.ok(e.get('native-expiry-status').classList.contains('native-warning'));
  assert.equal(context.collectNativeSettings().expires_after_seconds,1.5);
  assert.equal('expires_at' in context.collectNativeSettings(),false);
});
