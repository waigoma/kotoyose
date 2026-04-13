"""
管理 Web UI エンドポイント。

GET /admin/ui — 管理用 HTML ページを返す。
認証は JS 側で行うため、このエンドポイント自体は認証不要。
"""

from fastapi import APIRouter
from fastapi.responses import HTMLResponse

router = APIRouter(tags=["admin"])

_HTML = r"""<!DOCTYPE html>
<html lang="ja">
<head>
<meta charset="UTF-8">
<title>Harness Admin</title>
<style>
*{box-sizing:border-box;margin:0;padding:0}
body{font-family:monospace;background:#0f172a;color:#94a3b8;height:100vh;display:flex;flex-direction:column}
.header{background:#020617;padding:10px 16px;border-bottom:1px solid #1e293b;color:#e2e8f0;font-weight:bold;font-size:14px;flex-shrink:0}
.layout{display:flex;flex:1;overflow:hidden}
.sidebar{width:210px;background:#0f172a;border-right:1px solid #1e293b;display:flex;flex-direction:column;flex-shrink:0;overflow-y:auto}
.reload-btn{margin:10px;background:#3b82f6;color:#fff;border:none;padding:7px 10px;border-radius:4px;font-size:12px;cursor:pointer;font-family:monospace}
.reload-btn:hover{background:#2563eb}
.section-label{padding:8px 12px 4px;color:#475569;font-size:10px;letter-spacing:.5px}
.sidebar-item{padding:6px 14px;color:#64748b;font-size:11px;cursor:pointer;border-left:2px solid transparent}
.sidebar-item:hover{color:#94a3b8;background:#1e293b}
.sidebar-item.active{color:#93c5fd;background:#1e3a5f;border-left-color:#3b82f6}
.add-model-btn{margin:10px;border:1px dashed #334155;color:#64748b;background:transparent;padding:6px 10px;border-radius:4px;font-size:11px;cursor:pointer;font-family:monospace}
.add-model-btn:hover{border-color:#475569;color:#94a3b8}
.panel{flex:1;padding:16px;overflow-y:auto}
.panel-header{display:flex;justify-content:space-between;align-items:center;margin-bottom:16px}
.panel-title{color:#e2e8f0;font-size:14px;font-weight:bold}
.btn-group{display:flex;gap:6px}
.btn{padding:5px 12px;border:none;border-radius:4px;font-size:11px;cursor:pointer;font-family:monospace}
.btn-cancel{background:#1e293b;color:#94a3b8}
.btn-save{background:#22c55e;color:#fff}
.btn-delete{background:#ef4444;color:#fff}
.fields-grid{display:grid;grid-template-columns:1fr 1fr;gap:10px;margin-bottom:10px}
.field-block{background:#1e293b;padding:10px;border-radius:6px}
.field-block.full{grid-column:1/-1}
.field-label{color:#475569;font-size:10px;letter-spacing:.5px;margin-bottom:6px}
.field-input{background:#0f172a;border:1px solid #334155;border-radius:4px;padding:5px 8px;color:#94a3b8;font-size:11px;width:100%;font-family:monospace}
.field-input:focus{outline:none;border-color:#3b82f6}
.field-input.error{border-color:#ef4444}
.toggle-group{display:flex;gap:6px}
.tbtn{padding:4px 12px;border:1px solid #334155;border-radius:4px;font-size:11px;cursor:pointer;font-family:monospace;background:#1e293b;color:#64748b}
.tbtn.active{background:#22c55e;color:#fff;border-color:#22c55e}
.tags{display:flex;flex-wrap:wrap;gap:4px;margin-bottom:5px;min-height:20px}
.tag{background:#2d1b1b;border:1px solid #7f1d1d;color:#fca5a5;padding:2px 8px;border-radius:12px;font-size:10px;display:flex;align-items:center;gap:3px}
.tag-x{color:#ef4444;cursor:pointer;font-size:12px}
.list-items{display:flex;flex-direction:column;gap:4px;margin-bottom:6px}
.list-item-row{display:flex;align-items:center;gap:4px}
.list-item-row .field-input{flex:1}
.list-x{color:#ef4444;cursor:pointer;font-size:16px;background:none;border:none;font-family:monospace;padding:0 4px}
.add-row{display:flex;gap:4px}
.add-row .field-input{flex:1}
.add-btn{background:#334155;color:#94a3b8;border:none;padding:4px 8px;border-radius:4px;font-size:13px;cursor:pointer;font-family:monospace}
.add-btn:hover{background:#475569}
textarea.field-input{resize:vertical;min-height:80px;line-height:1.5}
.statusbar{background:#020617;padding:5px 14px;border-top:1px solid #1e293b;display:flex;align-items:center;gap:10px;font-size:10px;flex-shrink:0}
.s-ok{color:#22c55e}.s-cfg{color:#64748b}
.err-banner{background:#7f1d1d;color:#fca5a5;padding:8px 14px;font-size:11px;display:none;border-bottom:1px solid #991b1b;flex-shrink:0}
.placeholder{color:#475569;font-size:12px;margin-top:60px;text-align:center}
</style>
</head>
<body>
<div class="err-banner" id="err"></div>
<div class="header">&#x2699; Harness Admin</div>
<div class="layout">
  <div class="sidebar">
    <button class="reload-btn" id="reload-btn">&#x27F3; Reload Config</button>
    <div class="section-label">DEFAULTS</div>
    <div class="sidebar-item" id="item-defaults">defaults</div>
    <div class="section-label">MODELS</div>
    <div id="models-list"></div>
    <button class="add-model-btn" id="add-model-btn">&#xFF0B; &#x30E2;&#x30C7;&#x30EB;&#x8FFD;&#x52A0;</button>
  </div>
  <div class="panel" id="panel"><div class="placeholder">&#x2190; &#x5DE6;&#x304B;&#x3089;&#x9805;&#x76EE;&#x3092;&#x9078;&#x3093;&#x3067;&#x304F;&#x3060;&#x3055;&#x3044;</div></div>
</div>
<div class="statusbar">
  <span class="s-ok" id="last-reload">&#x672A; reload</span>
  <span class="s-cfg" id="cfg-file"></span>
</div>
<script>
(function(){
'use strict';

// HTML エスケープ — API レスポンス由来の値を DOM に挿入する前に必ず通す
function esc(s){const d=document.createElement('div');d.textContent=s??'';return d.innerHTML;}

let tok=sessionStorage.getItem('harness_token');
let cfg=null,cur=null,deny=[],pfiles=[];

function getTok(){
  if(!tok){tok=prompt('HARNESS_TOKEN を入力してください');if(tok)sessionStorage.setItem('harness_token',tok);}
  return tok;
}

async function api(path,opts){
  opts=opts||{};
  const t=getTok();
  const headers={'Content-Type':'application/json'};
  if(t)headers['Authorization']='Bearer '+t;
  const r=await fetch(path,Object.assign({},opts,{headers:headers}));
  if(!r.ok){
    let msg=r.statusText;
    try{const e=await r.json();if(e&&e.error&&e.error.message)msg=e.error.message;}catch(e2){}
    throw new Error(msg);
  }
  return r.json();
}

function showErr(msg){
  const b=document.getElementById('err');
  b.textContent=msg;b.style.display='block';
  clearTimeout(b._t);b._t=setTimeout(function(){b.style.display='none';},5000);
}

async function loadConfig(){
  try{
    cfg=await api('/admin/config');
    renderSidebar();
    document.getElementById('cfg-file').textContent='config: '+cfg.config_file;
  }catch(e){showErr(e.message);}
}

function renderSidebar(){
  const list=document.getElementById('models-list');
  // 既存の子要素を削除してから再構築 (DOM 操作で XSS を回避)
  while(list.firstChild)list.removeChild(list.firstChild);
  Object.keys(cfg.models).forEach(function(id){
    const el=document.createElement('div');
    el.className='sidebar-item'+(cur&&cur.id===id&&cur.type==='model'?' active':'');
    el.textContent=id;  // textContent で安全に設定
    el.addEventListener('click',function(){selectItem('model',id);});
    list.appendChild(el);
  });
  const defEl=document.getElementById('item-defaults');
  defEl.className='sidebar-item'+(cur&&cur.type==='defaults'?' active':'');
}

function selectItem(type,id){
  cur={type:type,id:id};
  const p=type==='defaults'?cfg.defaults:cfg.models[id];
  renderForm(type,id,p,false);
  renderSidebar();
}

function handleNewModel(){
  cur={type:'new',id:'__new__'};
  renderForm('model','',{model:null,bare:true,cwd:'~/harness-workspace',deny:[],system_prompt_files:[],mcp_servers:{}},true);
  renderSidebar();
}

// フォームを構築する。ユーザーデータは textContent か value 属性で設定し
// 文字列補間では esc() を必ず通す。
function renderForm(type,id,p,isNew){
  deny=(p.deny||[]).slice();
  pfiles=(p.system_prompt_files||[]).slice();
  const isDef=type==='defaults';
  const panel=document.getElementById('panel');

  // パネルヘッダー
  const header=document.createElement('div');
  header.className='panel-header';

  const title=document.createElement('div');
  title.className='panel-title';
  title.textContent=isNew?'新規モデル':id;
  header.appendChild(title);

  const btnGroup=document.createElement('div');
  btnGroup.className='btn-group';

  const cancelBtn=document.createElement('button');
  cancelBtn.className='btn btn-cancel';
  cancelBtn.textContent='キャンセル';
  cancelBtn.addEventListener('click',handleCancel);
  btnGroup.appendChild(cancelBtn);

  const saveBtn=document.createElement('button');
  saveBtn.className='btn btn-save';
  saveBtn.textContent='保存';
  saveBtn.addEventListener('click',handleSave);
  btnGroup.appendChild(saveBtn);

  if(!isDef&&!isNew){
    const delBtn=document.createElement('button');
    delBtn.className='btn btn-delete';
    delBtn.textContent='削除';
    delBtn.addEventListener('click',handleDelete);
    btnGroup.appendChild(delBtn);
  }
  header.appendChild(btnGroup);

  const grid=document.createElement('div');
  grid.className='fields-grid';

  // モデルキー入力 (新規のみ)
  if(isNew){
    const kb=mkBlock(true);
    kb.appendChild(mkLabel('MODEL KEY (設定ファイルのキー名)'));
    const ki=document.createElement('input');
    ki.className='field-input';ki.type='text';ki.id='f-key';ki.placeholder='例: my-model';
    kb.appendChild(ki);grid.appendChild(kb);
  }

  // MODEL ID
  const mb=mkBlock(false);
  mb.appendChild(mkLabel('MODEL ID (Claude モデル ID)'));
  const mi=document.createElement('input');
  mi.className='field-input';mi.type='text';mi.id='f-model';
  mi.placeholder='例: claude-sonnet-4-5-20241022';
  mi.value=p.model||'';
  mb.appendChild(mi);grid.appendChild(mb);

  // BARE トグル
  const bb=mkBlock(false);
  bb.appendChild(mkLabel('BARE (--bare フラグ)'));
  const tg=document.createElement('div');tg.className='toggle-group';
  const onBtn=document.createElement('button');
  onBtn.className='tbtn'+(p.bare?' active':'');onBtn.id='bare-on';onBtn.textContent='ON';
  onBtn.addEventListener('click',function(){setBare(true);});
  const offBtn=document.createElement('button');
  offBtn.className='tbtn'+(!p.bare?' active':'');offBtn.id='bare-off';offBtn.textContent='OFF';
  offBtn.addEventListener('click',function(){setBare(false);});
  tg.appendChild(onBtn);tg.appendChild(offBtn);bb.appendChild(tg);grid.appendChild(bb);

  // CWD
  const cb=mkBlock(true);
  cb.appendChild(mkLabel('CWD'));
  const ci=document.createElement('input');
  ci.className='field-input';ci.type='text';ci.id='f-cwd';ci.value=p.cwd||'~/harness-workspace';
  cb.appendChild(ci);grid.appendChild(cb);

  // DENY
  const db=mkBlock(true);
  db.appendChild(mkLabel('DENY'));
  const dtags=document.createElement('div');dtags.className='tags';dtags.id='deny-tags';
  db.appendChild(dtags);
  const dar=document.createElement('div');dar.className='add-row';
  const di=document.createElement('input');
  di.className='field-input';di.type='text';di.id='deny-in';di.placeholder='ツール名を入力…';
  di.addEventListener('keydown',function(e){if(e.key==='Enter'){e.preventDefault();addDeny();}});
  const dab=document.createElement('button');dab.className='add-btn';dab.textContent='+';
  dab.addEventListener('click',addDeny);
  dar.appendChild(di);dar.appendChild(dab);db.appendChild(dar);grid.appendChild(db);

  // SYSTEM PROMPT FILES
  const pb=mkBlock(true);
  pb.appendChild(mkLabel('SYSTEM PROMPT FILES'));
  const plist=document.createElement('div');plist.className='list-items';plist.id='pf-list';
  pb.appendChild(plist);
  const par=document.createElement('div');par.className='add-row';
  const pi=document.createElement('input');
  pi.className='field-input';pi.type='text';pi.id='pf-in';pi.placeholder='パスを入力…';
  pi.addEventListener('keydown',function(e){if(e.key==='Enter'){e.preventDefault();addPf();}});
  const pab=document.createElement('button');pab.className='add-btn';pab.textContent='+';
  pab.addEventListener('click',addPf);
  par.appendChild(pi);par.appendChild(pab);pb.appendChild(par);grid.appendChild(pb);

  // MCP SERVERS
  const mcb=mkBlock(true);
  mcb.appendChild(mkLabel('MCP SERVERS (JSON)'));
  const mct=document.createElement('textarea');
  mct.className='field-input';mct.id='f-mcp';
  mct.value=JSON.stringify(p.mcp_servers||{},null,2);
  mct.addEventListener('input',validateMcp);
  mcb.appendChild(mct);grid.appendChild(mcb);

  // パネルを再構築
  while(panel.firstChild)panel.removeChild(panel.firstChild);
  panel.appendChild(header);
  panel.appendChild(grid);

  renderDeny();renderPf();
}

function mkBlock(full){
  const d=document.createElement('div');
  d.className='field-block'+(full?' full':'');
  return d;
}
function mkLabel(text){
  const d=document.createElement('div');d.className='field-label';d.textContent=text;return d;
}

function setBare(v){
  const on=document.getElementById('bare-on');
  const off=document.getElementById('bare-off');
  if(on)on.className='tbtn'+(v?' active':'');
  if(off)off.className='tbtn'+(!v?' active':'');
}

function addDeny(){
  const i=document.getElementById('deny-in');
  const v=(i.value||'').trim();
  if(v&&!deny.includes(v)){deny.push(v);renderDeny();}
  i.value='';
}
function removeDeny(idx){deny.splice(idx,1);renderDeny();}
function renderDeny(){
  const el=document.getElementById('deny-tags');
  if(!el)return;
  while(el.firstChild)el.removeChild(el.firstChild);
  deny.forEach(function(t,i){
    const span=document.createElement('span');span.className='tag';
    const txt=document.createTextNode(t+' ');
    const x=document.createElement('span');x.className='tag-x';x.textContent='x';
    x.addEventListener('click',function(){removeDeny(i);});
    span.appendChild(txt);span.appendChild(x);el.appendChild(span);
  });
}

function addPf(){
  const i=document.getElementById('pf-in');
  const v=(i.value||'').trim();
  if(v){pfiles.push(v);renderPf();}
  i.value='';
}
function removePf(idx){pfiles.splice(idx,1);renderPf();}
function renderPf(){
  const el=document.getElementById('pf-list');
  if(!el)return;
  while(el.firstChild)el.removeChild(el.firstChild);
  pfiles.forEach(function(p,i){
    const row=document.createElement('div');row.className='list-item-row';
    const inp=document.createElement('input');
    inp.className='field-input';inp.type='text';inp.value=p;
    inp.addEventListener('input',function(){pfiles[i]=inp.value;});
    const x=document.createElement('button');x.className='list-x';x.textContent='x';
    x.addEventListener('click',function(){removePf(i);});
    row.appendChild(inp);row.appendChild(x);el.appendChild(row);
  });
}

function validateMcp(){
  const el=document.getElementById('f-mcp');
  if(!el)return true;
  try{JSON.parse(el.value);el.classList.remove('error');return true;}
  catch(e){el.classList.add('error');return false;}
}

function collectPreset(){
  return{
    model:document.getElementById('f-model').value.trim()||null,
    bare:!!(document.getElementById('bare-on')&&document.getElementById('bare-on').classList.contains('active')),
    cwd:document.getElementById('f-cwd').value.trim()||'~/harness-workspace',
    deny:deny.slice(),
    system_prompt_files:pfiles.slice(),
    mcp_servers:JSON.parse(document.getElementById('f-mcp').value||'{}'),
  };
}

async function handleSave(){
  if(!validateMcp()){showErr('mcp_servers の JSON が不正ですわ');return;}
  const p=collectPreset();
  try{
    if(cur.type==='defaults'){
      await api('/admin/defaults',{method:'PUT',body:JSON.stringify(p)});
      cfg.defaults=p;
    }else if(cur.type==='new'){
      const keyEl=document.getElementById('f-key');
      const key=keyEl?keyEl.value.trim():'';
      if(!key){showErr('モデルキーを入力してください');return;}
      await api('/admin/models',{method:'POST',body:JSON.stringify({model_id:key,preset:p})});
      cfg.models[key]=p;cur={type:'model',id:key};
    }else{
      await api('/admin/models/'+encodeURIComponent(cur.id),{method:'PUT',body:JSON.stringify(p)});
      cfg.models[cur.id]=p;
    }
    renderSidebar();
  }catch(e){showErr(e.message);}
}

async function handleDelete(){
  if(!confirm('"'+cur.id+'" を削除しますか？'))return;
  try{
    await api('/admin/models/'+encodeURIComponent(cur.id),{method:'DELETE'});
    delete cfg.models[cur.id];cur=null;
    const panel=document.getElementById('panel');
    while(panel.firstChild)panel.removeChild(panel.firstChild);
    const ph=document.createElement('div');ph.className='placeholder';ph.textContent='← 左から項目を選んでください';
    panel.appendChild(ph);
    renderSidebar();
  }catch(e){showErr(e.message);}
}

function handleCancel(){
  if(cur&&cur.type!=='new'){
    selectItem(cur.type,cur.id);
  }else{
    cur=null;
    const panel=document.getElementById('panel');
    while(panel.firstChild)panel.removeChild(panel.firstChild);
    const ph=document.createElement('div');ph.className='placeholder';ph.textContent='← 左から項目を選んでください';
    panel.appendChild(ph);
    renderSidebar();
  }
}

async function handleReload(){
  try{
    await api('/admin/reload',{method:'POST'});
    document.getElementById('last-reload').textContent='● 最終 reload: '+new Date().toLocaleString('ja-JP');
    await loadConfig();
    if(cur&&cur.type!=='new')selectItem(cur.type,cur.id);
  }catch(e){showErr(e.message);}
}

// イベントリスナーをここで登録 (HTML 属性 onclick を使わない)
document.getElementById('reload-btn').addEventListener('click',handleReload);
document.getElementById('item-defaults').addEventListener('click',function(){selectItem('defaults','defaults');});
document.getElementById('add-model-btn').addEventListener('click',handleNewModel);

loadConfig();
})();
</script>
</body>
</html>"""


@router.get("/admin/ui", response_class=HTMLResponse, include_in_schema=False)
async def admin_ui():
    """管理 Web UI を返す。認証は JS 側で行うため、このエンドポイント自体は認証不要。"""
    return _HTML
