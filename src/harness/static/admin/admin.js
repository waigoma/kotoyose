
(function(){
'use strict';

// HTML エスケープ — API レスポンス由来の値を DOM に挿入する前に必ず通す
function esc(s){const d=document.createElement('div');d.textContent=s??'';return d.innerHTML;}

let cfg=null,cur=null,deny=[];
let nativeOptions={enabled:false,clients:[]};
let agentModelModes={};
let agentModeCaller=null;
let sessionViewState=null;
let navigationGeneration=0;
let mcpProbeState=null;
let browserMode='file',browserCurrent=null;
let modelDiscoveryGeneration=0;
let antigravityDiagnosticsGeneration=0;
let cursorModelCatalog={};
let cursorModelParamsState={};
// Cursor catalog を取得できないときに共通 effort へ許す値の fallback。正本は
// model ごとの catalog で、これはその推定値。cursor.py の
// _CURSOR_FALLBACK_EFFORTS と対で維持すること。
const CURSOR_EFFORT_FALLBACK=['low','medium','high','xhigh'];
const COMMON_EFFORT_VALUES=['low','medium','high','xhigh','max'];

// 表示可否と説明文を UI 全体で共有し、Provider 追加時の条件分岐の散在を防ぐ。
const PROVIDER_CAPABILITIES={
  claude:new Set(['claude','prompt-files','mcp','skills','agents','effort']),
  codex:new Set(['codex','prompt-files','mcp','skills','agents','effort','setting-sources']),
  cursor:new Set(['cursor','prompt-files','mcp','agents','tool-policy','setting-sources','effort','cursor-model-params','skills']),
  gemini:new Set(['gemini','prompt-files','skills']),
  antigravity:new Set(['antigravity','prompt-files','mcp','skills','agents','effort']),
};
// Provider ごとの Prompt Files / MCP 注入の実現方法。注入経路が CLI ごとに異なる
// (フラグ / 初回ターン前置 / 設定ファイル自動検出) ため、挙動を選択時に明示する。
const PROVIDER_NOTES={
  claude:'Prompt Files は system prompt へ追加、MCP は SDK へ直接注入。Skills / Agents / Thinking など全機能が使えます。',
  codex:'Prompt Files / MCP / Skills / Agents / Effort を Codex native 設定へ翻訳します。MCP は stdio / http 対応、sse は非対応です。{{header:...}} は request ごとに解決します。バイナリは codex_bin 明示時を除き SDK 同梱版を使います。',
  cursor:'Cursor SDK 1.x へ MCP / Agents / Tools / Deny / Setting Sources / Model Parameters を直接注入します。Effort は共通欄から model param へ変換し、Fast 等は model catalog から動的表示します。Prompt Files は新規会話の初回プロンプト先頭に前置します (resume 時は前置なし)。Skill bundle の path 注入は非対応のため、個別 Skill は本文を system prompt へ前置して届けます。',
  gemini:'Prompt Files は新規会話の初回プロンプト先頭に前置します。MCP は workspace または ~/.gemini の settings.json (mcpServers) を gemini CLI が自動検出します (project 設定は workspace trust が必要)。個別 Skill は runtime へ注入できないため、本文を system prompt へ前置して届けます。',
  antigravity:'Prompt Files は新規会話の初回プロンプト先頭に前置します。MCP / Skills / Agents は session 専用の workspace plugin へ変換し、Effort は low / medium / high を CLI へ渡します。永続 stream-json には互換性検査済みの agy が必要です。',
};
const FIELD_HELP={
  'NAME':'用途: リソースの参照名。既定: なし。適用: 全リソース。',
  'RUNTIME MODEL':'用途: named runtime model 定義を参照。既定: 直接指定。適用: 全 Provider。注意: 選択中は Provider / Model ID が定義値で固定されます。',
  'PROVIDER':'用途: 実行する SDK / CLI を選択。既定: claude。適用: 全 Provider。注意: 選択により表示項目と Model 候補が切り替わります。',
  'MODEL ID':'用途: Provider へ渡すモデル識別子。既定: Provider 既定値。適用: 全 Provider。注意: 候補外の ID も手入力できます。',
  'CWD':'用途: agent の作業ディレクトリ。既定: ~/harness-workspace。適用: 全 Provider。注意: サーバー側のパスです。',
  'BARE':'用途: Claude の設定自動読込を抑制。既定: ON。適用: Claude。注意: 他 Provider では使用されません。',
  'CWD OVERRIDE':'用途: request ごとの cwd 上書きを許可。既定: OFF。適用: 全 Provider。注意: allowed roots と併用してください。',
  'CWD ALLOWED ROOTS':'用途: cwd override の許可範囲。既定: 未指定。適用: 全 Provider。注意: 1 行に 1 path を指定します。',
  'SETTING SOURCES':'用途: 設定の読込元。既定: project。適用: Claude / Codex / Cursor。注意: 空配列は隔離モードです (Codex では bare / require_isolation と同じ扱い)。',
  'THINKING':'用途: Claude の思考モード。既定: SDK 任せ。適用: Claude。注意: enabled は budget が必要です。',
  'EFFORT':'用途: Claude / Codex の推論量。Cursor でも同じ共通欄を model parameter `effort` へ変換します。既定: model 既定値。適用: Claude / Codex / Cursor。注意: Cursor は選択モデルの catalog が effort を公開する場合、その候補へ動的に絞り込みます。',
  'CURSOR MODEL PARAMETERS':'用途: Cursor SDK の ModelSelection.params。既定: model 既定値。適用: Cursor。注意: Fast / optimize_for 等の有効な key/value は SDK catalog を正本として動的表示します。未知値は RAW JSON で保持できます。',
  'THINKING BUDGET TOKENS':'用途: enabled thinking の token 上限。既定: 未指定。適用: Claude。注意: enabled 時のみ有効です。',
  'DENY':'用途: Claude tool の拒否規則。既定: 空。適用: Claude。注意: pattern は SDK の tool 名に一致させます。',
  'SYSTEM PROMPT FILES':'用途: system prompt に加える file。既定: 空。適用: Claude。注意: サーバー側 path です。',
  'MCPS':'用途: 個別定義した MCP を選んで注入。既定: 未選択。適用: Claude・Codex (Codex は --config mcp_servers.* に変換)。注意: Cursor / Antigravity は MCP 起動フラグが無いため未対応です (設定しても起動時 warning ログのみ)。',
  'PROMPT FILES':'用途: 個別定義した prompt file を選んで注入。既定: 未選択。適用: Claude (system prompt に追加) / Codex (developer_instructions として注入) / Cursor・Antigravity (新規会話の初回プロンプト先頭に前置)。注意: Cursor / Antigravity は resume した会話には前置されません。',
  'MCP SERVERS':'用途: preset 内の inline MCP 定義。既定: 空 object。適用: Claude・Codex (Codex は --config mcp_servers.* に変換)。注意: 個別 MCP resource (MCPS) を推奨します。',
  'ADVANCED PROVIDER CONFIG':'用途: Provider 固有の詳細設定。既定: 空。適用: 選択 Provider。注意: JSON schema を維持してください。',
  'MEMORY HOOK':'用途: 廃止済み memory hook の互換値。既定: OFF。適用: Claude legacy。注意: 読み取り専用です。',
  'MEMORY FORCE':'用途: 廃止済み強制記録の互換値。既定: OFF。適用: Claude legacy。注意: 読み取り専用です。',
  'MEMORY SOURCE':'用途: 廃止済み記録元の互換値。既定: manual。適用: Claude legacy。注意: 読み取り専用です。',
  'MEMORY CHANNEL':'用途: 廃止済み channel の互換値。既定: preset 名。適用: Claude legacy。注意: 読み取り専用です。',
  'MEMORY SENDER':'用途: 廃止済み sender の互換値。既定: default。適用: Claude legacy。注意: 読み取り専用です。',
  'FIXED CONVERSATION KEY':'用途: header 未指定時の会話 key。既定: 未指定。適用: 全 Provider。注意: 同じ key は同じ session に集約されます。',
  'PLUGINS':'用途: Claude plugin path の inline 定義。既定: 空。適用: Claude。注意: 個別 Skill resource を推奨します。',
  'FALLBACK PROMPT':'用途: skills 非対応 Provider へ前置する本文の path。既定: 未設定 = {plugin}/skills/{skill}/SKILL.md。適用: Cursor / Gemini / Antigravity。注意: 常時前置するため、短い凝縮版を置く欄です。',
  'SKILLS (individual)':'用途: skill_refs で参照する個別 Skill。既定: 空。適用: 全 Provider。注意: Claude / Codex は runtime へ直接注入し、Cursor / Gemini / Antigravity は本文を system prompt へ前置します。',
  'SKILLS':'用途: Claude skill filter の inline 定義。既定: null。適用: Claude。注意: 個別 Skill resource を推奨します。',
  'AGENTS':'用途: Claude subagent 定義。既定: 空。適用: Claude。注意: 個別 agent resource を推奨します (inline は JSON object)。',
  'CODEX':'用途: Codex SDK 固有設定 (timeout / codex_bin / approval_mode / profile / config)。既定: 空。適用: Codex。注意: sandbox と model_provider は専用欄で編集します。',
  'ENDPOINT PROVIDER ID':'用途: Responses API endpoint の provider id。既定: 空 (未設定)。適用: Codex。注意: BASE URL 未指定時は config.toml 定義済み provider の選択になります。',
  'ENDPOINT BASE URL':'用途: custom endpoint の base URL。既定: 空 (OpenAI 既定 / サブスク)。適用: Codex。注意: 指定すると model_provider が object 定義になり、wire_api は responses 固定です。',
  'ENDPOINT ENV KEY':'用途: custom endpoint の API キーを読む環境変数名。既定: 空 (未設定)。適用: Codex。注意: BASE URL 指定時のみ有効です。',
  'ANTHROPIC BASE URL':'用途: Claude endpoint の base URL。既定: Settings。適用: Claude。注意: runtime model 定義または preset 単位で上書きできます。',
  'AUTH TOKEN ENV':'用途: Claude token を読む環境変数名。既定: Settings / 標準環境変数。適用: Claude。注意: 未定義の環境変数名は実行時エラーになります。',
  'CURSOR':'用途: Cursor CLI 固有設定。既定: 空。適用: Cursor。注意: CLI の対応 key のみ指定します。',
  'GEMINI':'用途: Gemini CLI 固有設定。既定: 空。適用: Gemini。注意: CLI の対応 key のみ指定します。',
  'ANTIGRAVITY':'用途: Antigravity CLI 固有設定。既定: 空。適用: Antigravity。注意: CLI の対応 key のみ指定します。',
};

// ── Dirty state (未保存変更の追跡) ──────────────────────
let isDirty=false;
let promptDefinitionDirty=false;
let promptContentDirty=false;
let promptDefinitionEditRevision=0;
let promptContentEditRevision=0;
let promptContentRequestToken=0;
let promptContentSaveRequestToken=0;
let promptContentSaveInFlight=false;
let promptContentStale=false;
let promptContentWritable=true;
function markDirty(){isDirty=true;}
function markPromptDefinitionDirty(){promptDefinitionDirty=true;promptDefinitionEditRevision+=1;}
function markPromptContentDirty(){promptContentDirty=true;promptContentEditRevision+=1;}
function clearPromptDefinitionDirty(){promptDefinitionDirty=false;}
function clearPromptContentDirty(){promptContentDirty=false;}
function clearDirty(){isDirty=false;clearPromptDefinitionDirty();clearPromptContentDirty();}
function hasUnsavedChanges(){return isDirty||promptDefinitionDirty||promptContentDirty;}
function isCurrentItem(type,id){return !!cur&&cur.type===type&&cur.id===id;}
function confirmDiscardChanges(){
  if(!hasUnsavedChanges())return true;
  if(confirm('未保存の変更があります。破棄してよろしいですか？')){
    clearDirty();
    return true;
  }
  return false;
}

// /admin/* は HTTP Basic 認証で保護。ブラウザがページアクセス時に
// 資格情報をキャッシュし、以降の同一 origin 配下のリクエストへ自動付与するため、
// JS 側で Authorization ヘッダを設定する必要はない。
async function api(path,opts){
  opts=opts||{};
  const headers={'Content-Type':'application/json','X-AHS-Admin':'1'};
  const r=await fetch(path,Object.assign({credentials:'same-origin'},opts,{headers:headers}));
  if(!r.ok){
    let msg=r.statusText;
    try{
      const e=await r.json();
      if(e&&e.error&&e.error.message)msg=e.error.message;
      else if(e&&e.detail)msg=typeof e.detail==='string'?e.detail:JSON.stringify(e.detail);
    }catch(e2){}
    const error=new Error(msg);error.status=r.status;throw error;
  }
  return r.json();
}

function agentLabel(agent){
  if(!agent)return '—';
  return agent.place+'/'+agent.surface;
}

function showErr(msg){
  const b=document.getElementById('err');
  b.textContent='\u26A0 '+msg;b.style.display='flex';
  clearTimeout(b._t);b._t=setTimeout(function(){b.style.display='none';},5000);
}

async function loadConfig(){
  try{
    const data=await Promise.all([api('/admin/config'),api('/admin/settings'),api('/admin/native/options')]);
    cfg=data[0];cfg.settings=data[1];nativeOptions=data[2];
    if(!(nativeOptions.clients||[]).some(function(c){return c.name===agentModeCaller;}))agentModeCaller=((nativeOptions.clients||[])[0]||{}).name||null;
    const modes=await api('/admin/models'+(agentModeCaller?'?client='+encodeURIComponent(agentModeCaller):''));
    agentModelModes=Object.fromEntries(modes.data.map(function(item){return [item.id,agentLabel(item.agent)];}));
    renderSidebar();
    document.getElementById('cfg-file').textContent='config: '+cfg.config_file;
  }catch(e){showErr(e.message);}
}

// ── サイドバーのアコーディオン開閉状態 (localStorage 永続化) ──────
// Discord のチャンネルサイドバー風にセクションを開閉できるようにする。
// プライベートモード等で localStorage が使えない環境でも壊れないよう try/catch で保護する。
const SIDEBAR_COLLAPSE_KEY='harness-admin-sidebar-collapsed';
const SIDEBAR_COLLAPSE_DEFAULTS={
  models:false,routes:false,pools:false,skills:false,agents:false,mcps:false,prompt_files:false,
};
const SIDEBAR_SECTIONS=[
  {key:'models',type:'model',cfgKey:'models',wrapperId:'section-models',headerId:'section-models-header',countId:'count-models',addBtnId:'add-model-btn',
    onAdd:function(){handleNewModel();}},
  {key:'routes',type:'route',cfgKey:'routes',wrapperId:'section-runtime-models',headerId:'section-runtime-models-header',countId:'count-runtime-models',addBtnId:'add-route-btn',
    onAdd:function(){handleNewRoute();}},
  {key:'pools',type:'pool',cfgKey:'pools',wrapperId:'section-pools',headerId:'section-pools-header',countId:'count-pools',addBtnId:'add-pool-btn',
    onAdd:function(){handleNewPool();}},
  {key:'skills',type:'skill',cfgKey:'skill_definitions',wrapperId:'section-skills',headerId:'section-skills-header',countId:'count-skills',addBtnId:'add-skill-btn',
    onAdd:function(){handleNewResource('skill');}},
  {key:'agents',type:'agent',cfgKey:'agent_definitions',wrapperId:'section-agents',headerId:'section-agents-header',countId:'count-agents',addBtnId:'add-agent-btn',
    onAdd:function(){handleNewResource('agent');}},
  {key:'mcps',type:'mcp',cfgKey:'mcps',wrapperId:'section-mcps',headerId:'section-mcps-header',countId:'count-mcps',addBtnId:'add-mcp-btn',
    onAdd:function(){handleNewResource('mcp');}},
  {key:'prompt_files',type:'prompt_file',cfgKey:'prompt_files',wrapperId:'section-prompt-files',headerId:'section-prompt-files-header',countId:'count-prompt-files',addBtnId:'add-prompt-file-btn',
    onAdd:function(){handleNewResource('prompt_file');}},
];
// selectItem 等が使う type → セクション key の対応。SIDEBAR_SECTIONS を単一の情報源とし、
// 対応表を手書きで二重管理しない。
const TYPE_TO_SIDEBAR_SECTION=SIDEBAR_SECTIONS.reduce(function(acc,section){acc[section.type]=section.key;return acc;},{});

function loadSidebarCollapseState(){
  try{
    const raw=localStorage.getItem(SIDEBAR_COLLAPSE_KEY);
    const parsed=raw?JSON.parse(raw):{};
    return Object.assign({},SIDEBAR_COLLAPSE_DEFAULTS,parsed);
  }catch(e){
    return Object.assign({},SIDEBAR_COLLAPSE_DEFAULTS);
  }
}
let sidebarCollapse=loadSidebarCollapseState();

function saveSidebarCollapseState(){
  try{localStorage.setItem(SIDEBAR_COLLAPSE_KEY,JSON.stringify(sidebarCollapse));}catch(e){/* private mode 等では既定状態のみで動作させる */}
}
function applySidebarCollapseState(){
  SIDEBAR_SECTIONS.forEach(function(section){
    const collapsed=!!sidebarCollapse[section.key];
    const wrapper=document.getElementById(section.wrapperId);
    if(wrapper)wrapper.classList.toggle('collapsed',collapsed);
    const header=document.getElementById(section.headerId);
    if(header)header.setAttribute('aria-expanded',String(!collapsed));
  });
}
function toggleSidebarSection(key){
  sidebarCollapse[key]=!sidebarCollapse[key];
  saveSidebarCollapseState();
  applySidebarCollapseState();
}
function expandSidebarSection(key){
  if(!sidebarCollapse[key])return;
  sidebarCollapse[key]=false;
  saveSidebarCollapseState();
  applySidebarCollapseState();
}
function updateSidebarCounts(){
  SIDEBAR_SECTIONS.forEach(function(section){
    const el=document.getElementById(section.countId);
    if(el)el.textContent='('+Object.keys((cfg&&cfg[section.cfgKey])||{}).length+')';
  });
}

function renderAgentExecution(){
  const list=document.getElementById('agent-execution-list');
  if(!list)return;
  while(list.firstChild)list.removeChild(list.firstChild);
  const routes=(nativeOptions&&nativeOptions.routes)||[];
  const drivers=(nativeOptions&&nativeOptions.drivers)||[];
  const agents=(nativeOptions&&nativeOptions.agents)||[];
  function add(text){
    const el=document.createElement('div');
    el.className='sidebar-item';
    el.textContent=text;
    list.appendChild(el);
  }
  if(!routes.length&&!drivers.length&&!agents.length){add('—');return;}
  routes.forEach(function(route){add('route '+route.name+' → '+route.driver+' / '+route.model+(route.sanction&&route.sanction!=='official'?' ['+route.sanction+']':''));});
  drivers.forEach(function(driver){add('driver '+driver.name);});
  agents.forEach(function(agent){add(agent.alias+' '+agent.place+'/'+agent.surface+' @ '+agent.route);});
}

function renderSidebar(){
  const list=document.getElementById('models-list');
  while(list.firstChild)list.removeChild(list.firstChild);
  if((nativeOptions.clients||[]).length){
    const caller=document.createElement('select');caller.className='agent-caller-select';caller.setAttribute('aria-label','Agent 実行 mode の Client');
    (nativeOptions.clients||[]).forEach(function(c){const option=document.createElement('option');option.value=c.name;option.textContent=c.name;caller.appendChild(option);});
    caller.value=agentModeCaller||'';
    caller.addEventListener('change',async function(){
      try{
        const modes=await api('/admin/models?client='+encodeURIComponent(caller.value));
        agentModeCaller=caller.value;
        agentModelModes=Object.fromEntries(modes.data.map(function(item){return [item.id,agentLabel(item.agent)];}));
        renderSidebar();
        const badge=document.querySelector('.panel-header .agent-mode-badge');
        if(badge&&cur&&cur.type==='model')badge.textContent='Agent: '+(agentModelModes[cur.id]||'—');
      }catch(e){showErr(e.message);}
    });
    list.appendChild(caller);
  }
  Object.keys(cfg.models).forEach(function(id){
    const el=document.createElement('div');
    el.className='sidebar-item'+(cur&&cur.id===id&&cur.type==='model'?' active':'');
    const label=document.createElement('span');label.textContent=id;el.appendChild(label);
    const badge=document.createElement('span');badge.className='agent-mode-badge';
    badge.textContent=agentModelModes[id]||'—';el.appendChild(badge);
    el.addEventListener('click',function(){if(!confirmDiscardChanges())return;selectItem('model',id);});
    list.appendChild(el);
  });
  renderResourceSidebar('skill','skills-list',cfg.skill_definitions||{});
  renderResourceSidebar('agent','agents-list',cfg.agent_definitions||{});
  renderResourceSidebar('route','runtime-models-list',cfg.routes||{});
  decorateRouteSidebar();
  renderResourceSidebar('pool','pools-list',cfg.pools||{});
  renderResourceSidebar('mcp','mcps-list',cfg.mcps||{});
  renderResourceSidebar('prompt_file','prompt-files-list',cfg.prompt_files||{});
  renderAgentExecution();
  const defEl=document.getElementById('item-defaults');
  defEl.className='sidebar-item'+(cur&&cur.type==='defaults'?' active':'');
  document.getElementById('item-api-keys').classList.toggle('active',!!cur&&cur.type==='api-keys');
  const settingsEl=document.getElementById('item-settings');
  settingsEl.className='sidebar-item'+(cur&&cur.type==='settings'?' active':'');
  // obs 系 (Recent / Sessions / Stats) も cur に同期させる。
  // これを忘れると、Sessions タブを開いた後に model を選んでも obs-sessions が active のまま残る。
  ['recent','sessions','stats'].forEach(function(obsId){
    const el=document.getElementById('obs-'+obsId);
    if(!el)return;
    const isActive=cur&&cur.type==='obs'&&cur.id===obsId;
    el.classList.toggle('active',isActive);
  });
  updateSidebarCounts();
  // 開閉状態の反映のみ行い、ここではセクションを自動展開しない
  // (保存/削除/reload 等の再描画のたびに、ユーザーが手動で閉じた状態が
  //  上書きされてしまうため。自動展開は selectItem() と「＋」クリック限定)
  applySidebarCollapseState();
}

function renderResourceSidebar(type,listId,resources){
  const list=document.getElementById(listId);
  while(list.firstChild)list.removeChild(list.firstChild);
  Object.keys(resources).forEach(function(id){
    const el=document.createElement('div');
    el.className='sidebar-item'+(cur&&cur.id===id&&cur.type===type?' active':'');
    el.textContent=id;
    el.addEventListener('click',function(){if(!confirmDiscardChanges())return;selectItem(type,id);});
    list.appendChild(el);
  });
}

// URL state: ?view=<resource>&id=<name>, ?view=<resource>&new=1,
// ?view=defaults|settings|obs-recent|obs-sessions|obs-stats,
// ?view=obs-recent&detail=<interaction>, ?view=obs-session&id=<conversation>&session=<runtime id>&provider=<provider>.
// User actions push; refreshes and popstate restores render without adding history.
const URL_RESOURCE_VIEWS=['model','route','pool','skill','agent','mcp','prompt_file'];
function parseViewState(search){
  const params=new URLSearchParams(search),view=params.get('view')||'defaults';
  if(URL_RESOURCE_VIEWS.includes(view))return {view:view,id:params.get('id')||'',isNew:params.get('new')==='1'};
  if(['defaults','settings','api-keys','obs-recent','obs-sessions','obs-stats'].includes(view))return {view:view,detail:view==='obs-recent'?params.get('detail')||'':''};
  if(view==='obs-session')return {view:view,id:params.get('id')||'',session:params.get('session')||'',provider:params.get('provider')||''};
  return null;
}
function serializeViewState(state,pathname,hash){
  const params=new URLSearchParams();params.set('view',state.view);
  if(state.isNew)params.set('new','1');else if(state.id)params.set('id',state.id);
  if(state.detail)params.set('detail',state.detail);
  if(state.session)params.set('session',state.session);
  if(state.provider)params.set('provider',state.provider);
  return pathname+'?'+params.toString()+hash;
}
function currentViewState(){
  if(!cur)return {view:'defaults'};
  if(cur.type==='new')return {view:'model',isNew:true};
  if(URL_RESOURCE_VIEWS.includes(cur.type))return cur.id==='__new__'?{view:cur.type,isNew:true}:{view:cur.type,id:cur.id};
  if(cur.type==='obs'){
    if(sessionViewState)return Object.assign({view:'obs-session'},sessionViewState);
    return {view:'obs-'+cur.id,detail:cur.id==='recent'?activeInteractionId:null};
  }
  return {view:cur.type};
}
function writeViewUrl(mode){
  if(mode==='none')return;
  const url=serializeViewState(currentViewState(),location.pathname,location.hash);
  if(url===location.pathname+location.search+location.hash&&mode!=='replace')return;
  history[mode==='replace'?'replaceState':'pushState'](null,'',url);
}
function restoreViewState(state,mode){
  if(!state){selectItem('defaults','defaults','replace');return;}
  if(URL_RESOURCE_VIEWS.includes(state.view)){
    if(state.isNew){if(state.view==='route')handleNewRoute(mode);else if(state.view==='pool')handleNewPool(mode);else if(state.view==='model')handleNewModel(mode);else handleNewResource(state.view,mode);return;}
    const collection=state.view==='model'?cfg.models:cfg[RESOURCE_CONFIG[state.view].collection];
    if(!state.id||!collection||!Object.prototype.hasOwnProperty.call(collection,state.id)){selectItem('defaults','defaults','replace');return;}
    selectItem(state.view,state.id,mode);return;
  }
  if(state.view==='defaults'||state.view==='settings'||state.view==='api-keys'){selectItem(state.view,state.view,mode);return;}
  if(state.view==='obs-session'){
    if(!state.id){selectItem('defaults','defaults','replace');return;}
    openSessionView(state.id,state.session||null,state.provider||null,mode);return;
  }
  if(['obs-recent','obs-sessions','obs-stats'].includes(state.view)){
    showObs(state.view.slice(4),mode);
    if(state.view==='obs-recent'&&state.detail)selectInteractionDetail(state.detail,mode==='replace'?'replace':'none');
    return;
  }
  selectItem('defaults','defaults','replace');
}

function selectItem(type,id,historyMode){
  invalidateMcpProbe(true);
  navigationGeneration++;
  stopObsPoll();
  closeDrawer(false);sessionViewState=null;
  cur={type:type,id:id};
  // 選択項目が閉じたセクション内にある場合は自動で開く (明示的なユーザー操作のときのみ)
  const sectionKey=TYPE_TO_SIDEBAR_SECTION[type];
  if(sectionKey)expandSidebarSection(sectionKey);
  if(type==='settings'){
    renderSettingsForm();
  }else if(type==='api-keys'){
    renderApiKeys();
  }else if(type==='route'){
    renderRouteForm(id,cfg.routes[id],false);
  }else if(type==='pool'){
    renderPoolForm(id,cfg.pools[id],false);
  }else if(type==='skill'||type==='agent'||type==='mcp'||type==='prompt_file'){
    const resources=cfg[RESOURCE_CONFIG[type].collection]||{};
    renderResourceForm(type,id,resources[id],false);
  }else{
    const p=type==='defaults'?cfg.defaults:cfg.models[id];
    renderForm(type,id,p,false);
  }
  renderSidebar();
  writeViewUrl(historyMode||'push');
}

function renderSettingsForm(){
  invalidateMcpProbe(true);
  const panel=document.getElementById('panel');
  const header=document.createElement('div');header.className='panel-header';
  const title=document.createElement('div');title.className='panel-title';title.textContent='Settings';header.appendChild(title);
  const buttons=document.createElement('div');buttons.className='btn-group';
  const cancel=document.createElement('button');cancel.className='btn btn-cancel';cancel.textContent='キャンセル';cancel.addEventListener('click',handleCancel);buttons.appendChild(cancel);
  const save=document.createElement('button');save.className='btn btn-save';save.textContent='保存';save.addEventListener('click',handleSettingsSave);buttons.appendChild(save);header.appendChild(buttons);
  const grid=document.createElement('div');grid.className='fields-grid settings-fields';
  const baseBlock=mkBlock(false);const baseHead=document.createElement('div');baseHead.className='settings-field-head';baseHead.appendChild(mkLabel('ANTHROPIC BASE URL'));baseBlock.appendChild(baseHead);const base=document.createElement('input');base.className='field-input';base.id='setting-anthropic_base_url';base.type='text';base.value=(cfg.settings||{}).anthropic_base_url||'';base.addEventListener('input',markDirty);baseBlock.appendChild(base);grid.appendChild(baseBlock);
  [['ANTHROPIC AUTH TOKEN','anthropic_auth_token'],['CURSOR API KEY','cursor_api_key']].forEach(function(item){
    const block=mkBlock(false);const head=document.createElement('div');head.className='settings-field-head';head.appendChild(mkLabel(item[0]));
    const state=(cfg.settings||{})[item[1]]||{set:false};
    const status=document.createElement('span');status.className='settings-status-pill';head.appendChild(status);block.appendChild(head);
    const inputRow=document.createElement('div');inputRow.className='field-inline';
    const input=document.createElement('input');input.className='field-input';input.id='setting-'+item[1];input.type='password';input.autocomplete='new-password';input.placeholder='変更しない場合は空のまま';inputRow.appendChild(input);
    function updateStatus(){
      const clearing=input.dataset.clear==='true';
      const replacing=input.value.length>0;
      status.className='settings-status-pill'+(clearing?' is-pending-delete':state.set?' is-set':'');
      status.textContent=clearing?'● 削除予定':replacing?'● 更新予定':state.set?'● 設定済み '+state.hint:'● 未設定';
    }
    input.addEventListener('input',function(){delete input.dataset.clear;updateStatus();markDirty();});
    if(state.set){const clear=document.createElement('button');clear.className='btn settings-clear-btn';clear.type='button';clear.textContent='クリア';clear.addEventListener('click',function(){input.value='';input.dataset.clear='true';updateStatus();markDirty();});inputRow.appendChild(clear);}
    block.appendChild(inputRow);block.appendChild(mkHelp('空のままなら変更しません。'));updateStatus();grid.appendChild(block);
  });
  while(panel.firstChild)panel.removeChild(panel.firstChild);panel.appendChild(header);panel.appendChild(grid);clearDirty();
}

async function handleSettingsSave(){
  const payload={};
  ['cursor_api_key','anthropic_auth_token'].forEach(function(field){const input=document.getElementById('setting-'+field);if(input.dataset.clear==='true')payload[field]='';else if(input.value)payload[field]=input.value;});
  const base=document.getElementById('setting-anthropic_base_url');if(base.value!==(cfg.settings.anthropic_base_url||''))payload.anthropic_base_url=base.value;
  try{await api('/admin/settings',{method:'PUT',body:JSON.stringify(payload)});await loadConfig();clearDirty();selectItem('settings','settings','none');}catch(e){showErr(e.message);}
}

function handleNewResource(type,historyMode){
  if(!confirmDiscardChanges())return;
  navigationGeneration++;
  cur={type:type,id:'__new__'};
  const blank=type==='skill'?{description:'',plugin:'',skill:'',fallback_prompt:null}:type==='agent'?{description:'',prompt:'',tools:null,model:'inherit'}:type==='mcp'?{description:'',server:{}}:{description:'',path:'',content:''};
  renderResourceForm(type,'',blank,true);
  renderSidebar();
  writeViewUrl(historyMode||'push');
}

function promptDefaultPath(name){
  if(cfg&&cfg.prompt_root)return cfg.prompt_root.replace(/\/$/,'')+'/'+name+'.md';
  const configPath=(cfg&&cfg.config_file)||'config.yml';
  const slash=Math.max(configPath.lastIndexOf('/'),configPath.lastIndexOf('\\'));
  const dir=slash>=0?configPath.slice(0,slash):'.';
  return (dir==='.'?'':dir+'/')+'prompts/'+name+'.md';
}

const RESOURCE_CONFIG={skill:{collection:'skill_definitions',base:'/admin/skills',label:'Skill'},agent:{collection:'agent_definitions',refsField:'agent_refs',base:'/admin/agents',label:'agent'},mcp:{collection:'mcps',refsField:'mcp_refs',base:'/admin/mcps',label:'MCP'},route:{collection:'routes',base:'/admin/routes',label:'Route'},pool:{collection:'pools',base:'/admin/pools',label:'Pool alias'},prompt_file:{collection:'prompt_files',refsField:'prompt_file_refs',base:'/admin/prompt-files',label:'prompt file'}};
function resourceBase(type){return RESOURCE_CONFIG[type].base;}
function resourceLabel(type){return RESOURCE_CONFIG[type].label;}

function replaceResourceRefs(type,oldName,newName){
  const refsField=RESOURCE_CONFIG[type].refsField;
  if(!refsField)return;
  const replace=function(preset){
    if(Array.isArray(preset[refsField]))preset[refsField]=(preset[refsField]||[]).map(function(reference){return reference===oldName?newName:reference;});
    else if(preset[refsField]===oldName)preset[refsField]=newName;
  };
  replace(cfg.defaults);Object.keys(cfg.models).forEach(function(modelId){replace(cfg.models[modelId]);});
}

function renderResourceForm(type,id,resource,isNew){
  invalidateMcpProbe(true);
  promptContentRequestToken+=1;
  promptContentSaveRequestToken+=1;
  promptContentStale=type==='prompt_file'&&!isNew;
  promptContentWritable=type!=='prompt_file'||isNew;
  promptDefinitionEditRevision=0;
  promptContentEditRevision=0;
  const panel=document.getElementById('panel');
  const data=JSON.parse(JSON.stringify(resource||{}));
  const header=document.createElement('div');header.className='panel-header';
  const title=document.createElement('input');title.className='panel-title-input';title.id='resource-name';title.type='text';
  title.value=isNew?'':id;title.placeholder=resourceLabel(type)+' name';title.readOnly=!isNew&&type!=='prompt_file'&&type!=='mcp'&&type!=='agent';title.addEventListener('input',function(){type==='prompt_file'?markPromptDefinitionDirty():markDirty();if(type==='prompt_file'&&document.getElementById('resource-path')&&!document.getElementById('resource-path').dataset.edited)document.getElementById('resource-path').value=promptDefaultPath(title.value.trim());});
  header.appendChild(title);
  const buttons=document.createElement('div');buttons.className='btn-group';
  const cancel=document.createElement('button');cancel.className='btn btn-cancel';cancel.textContent='キャンセル';cancel.addEventListener('click',handleCancel);buttons.appendChild(cancel);
  const save=document.createElement('button');save.className='btn btn-save';save.textContent=type==='prompt_file'?'定義を保存':'保存';save.addEventListener('click',function(){handleResourceSave(type);});buttons.appendChild(save);
  if(type==='prompt_file'){
    const contentSave=document.createElement('button');contentSave.className='btn btn-save';contentSave.id='prompt-content-save';contentSave.textContent='本文を保存';contentSave.addEventListener('click',handlePromptContentSave);buttons.appendChild(contentSave);
  }
  if(!isNew){
    const del=document.createElement('button');del.className='btn btn-delete';del.textContent='削除';del.addEventListener('click',function(){handleResourceDelete(type);});buttons.appendChild(del);
  }
  header.appendChild(buttons);
  const grid=document.createElement('div');grid.className='fields-grid';grid.appendChild(mkSection(resourceLabel(type)));
  {
    const descBlock=mkBlock(true);descBlock.appendChild(mkLabel('DESCRIPTION'));const desc=document.createElement('input');desc.className='field-input';desc.id='resource-description';desc.value=data.description||'';desc.addEventListener('input',type==='prompt_file'?markPromptDefinitionDirty:markDirty);descBlock.appendChild(desc);grid.appendChild(descBlock);
  }
  if(type==='skill'){
    [['PLUGIN PATH','resource-plugin',data.plugin||''],['SKILL NAME','resource-skill',data.skill||'']].forEach(function(item){const b=mkBlock(false);b.appendChild(mkLabel(item[0]));const input=document.createElement('input');input.className='field-input';input.id=item[1];input.value=item[2];input.addEventListener('input',markDirty);b.appendChild(input);grid.appendChild(b);});
    const fb=mkBlock(true);fb.appendChild(mkLabel('FALLBACK PROMPT (任意)'));
    const fbInput=document.createElement('input');fbInput.className='field-input';fbInput.id='resource-fallback-prompt';fbInput.value=data.fallback_prompt||'';fbInput.placeholder='未指定なら {PLUGIN PATH}/skills/{SKILL NAME}/SKILL.md';
    fbInput.addEventListener('input',markDirty);fb.appendChild(fbInput);
    fb.appendChild(mkHelp('Cursor / Gemini / Antigravity は Skill を runtime へ注入できません。これらの Provider では、この file の本文が system prompt へ内部的に前置されます (先頭の YAML frontmatter は除去)。未指定でも SKILL.md が同じ扱いで使われるため、前置は必ず行われます。SKILL.md は「条件が合ったら読む」体裁で分量も大きいため、常時前置する短い凝縮版を別に置きたいときだけこの欄を使ってください。Claude / Codex は runtime へ直接注入するため、この欄は使いません。'));
    grid.appendChild(fb);
  }else if(type==='agent'){
    const pb=mkBlock(true);pb.appendChild(mkLabel('PROMPT'));const prompt=document.createElement('textarea');prompt.className='field-input';prompt.id='resource-agent-prompt';prompt.value=data.prompt||'';prompt.addEventListener('input',function(){autoResizeTextarea(prompt);markDirty();});pb.appendChild(prompt);pb.appendChild(mkHelp('subagent へ渡す system prompt です。'));grid.appendChild(pb);
    const tb=mkBlock(false);tb.appendChild(mkLabel('TOOLS (JSON)'));const tools=document.createElement('textarea');tools.className='field-input';tools.id='resource-agent-tools';tools.value=JSON.stringify(data.tools===undefined?null:data.tools,null,2);tools.addEventListener('input',function(){autoResizeTextarea(tools);markDirty();});tb.appendChild(tools);tb.appendChild(mkHelp('null なら親の tool 構成を継承します。["Read","Grep"] のように列挙すると絞り込めます。'));grid.appendChild(tb);
    const mb=mkBlock(false);mb.appendChild(mkLabel('MODEL'));const model=document.createElement('select');model.className='field-input';model.id='resource-agent-model';[['inherit','inherit (親と同じ)'],['haiku','haiku'],['sonnet','sonnet'],['opus','opus']].forEach(function(option){const el=document.createElement('option');el.value=option[0];el.textContent=option[1];model.appendChild(el);});model.value=data.model||'inherit';model.addEventListener('change',markDirty);mb.appendChild(model);grid.appendChild(mb);
  }else if(type==='mcp'){
    const b=mkBlock(true);b.appendChild(mkLabel('MCP SERVER (JSON)'));const editor=document.createElement('textarea');editor.className='field-input mcp-server-editor';editor.id='resource-server';editor.value=JSON.stringify(data.server||{},null,2);editor.addEventListener('input',function(){invalidateMcpProbe(false);resizeMcpServerEditor(editor);markDirty();});b.appendChild(editor);b.appendChild(mkMcpProbeControls(editor));grid.appendChild(b);
  }else{
    const pathBlock=mkBlock(true);pathBlock.appendChild(mkLabel('MANAGED PATH'));const path=document.createElement('input');path.className='field-input';path.id='resource-path';path.value=data.path||promptDefaultPath(isNew?'':id);path.dataset.edited=isNew?'':'true';path.addEventListener('input',function(){path.dataset.edited='true';markPromptDefinitionDirty();});pathBlock.appendChild(path);pathBlock.appendChild(mkHelp('本文保存先。外部 path は backend が拒否します。'));grid.appendChild(pathBlock);
    const contentBlock=mkBlock(true);contentBlock.appendChild(mkLabel('CONTENT'));const content=document.createElement('textarea');content.className='field-input';content.id='resource-content';content.placeholder='prompt の本文';content.value=data.content||'';content.addEventListener('input',function(){autoResizeTextarea(content);markPromptContentDirty();promptContentStale=false;});contentBlock.appendChild(content);const status=document.createElement('div');status.className='field-help';status.id='prompt-content-status';status.textContent='本文を保存すると backend の managed path へ送信します。外部 path は backend に拒否されます。';contentBlock.appendChild(status);grid.appendChild(contentBlock);autoResizeTextarea(content);
  }
  while(panel.firstChild)panel.removeChild(panel.firstChild);panel.appendChild(header);panel.appendChild(grid);
  // 接続後でなければ scrollHeight を正しく読めないため、MCP JSON はここで表示量を確定する。
  if(type==='mcp')resizeMcpServerEditor(document.getElementById('resource-server'));
  clearDirty();
  if(type==='prompt_file'&&!isNew)loadPromptContent(id);
}

async function loadPromptContent(name){
  const requestToken=++promptContentRequestToken;
  const editRevision=promptContentEditRevision;
  const status=document.getElementById('prompt-content-status');
  if(status)status.textContent='本文を読み込んでいます…';
  try{
    const result=await api('/admin/prompt-files/'+encodeURIComponent(name)+'/content');
    // 選択変更後に遅延レスポンスで別フォームを上書きしない。
    if(!cur||cur.type!=='prompt_file'||cur.id!==name||requestToken!==promptContentRequestToken)return;
    // writable の確定は本文と独立に必ず反映する — editRevision guard の内側に置くと、
    // 読み込み中の入力でレスポンスが破棄され、暫定値 false のまま保存が誤拒否される。
    promptContentWritable=result.writable;
    const content=document.getElementById('resource-content');
    if(content)content.readOnly=!result.writable;
    const contentSave=document.getElementById('prompt-content-save');
    if(contentSave)contentSave.disabled=!result.writable;
    const currentStatus=document.getElementById('prompt-content-status');
    if(currentStatus)currentStatus.textContent=result.writable?'本文を読み込みました。':'外部 path のため閲覧のみです (書き込みは管理 root 配下限定)。';
    // 入力済みの本文は上書きしない (writable の反映だけで抜ける)。
    if(editRevision!==promptContentEditRevision)return;
    if(content){content.value=result.content||'';autoResizeTextarea(content);}
    promptContentStale=false;
  }catch(e){
    if(!cur||cur.type!=='prompt_file'||cur.id!==name||requestToken!==promptContentRequestToken||editRevision!==promptContentEditRevision)return;
    const currentStatus=document.getElementById('prompt-content-status');
    if(currentStatus)currentStatus.textContent='本文を読み込めませんでした: '+e.message;
    showErr(e.message);
  }
}

function handleNewModel(historyMode){
  if(!confirmDiscardChanges())return;
  navigationGeneration++;
  cur={type:'new',id:'__new__'};
  renderForm('model','',{provider:'claude',model:null,bare:true,codex_home:null,cwd:'~/harness-workspace',cwd_allowed_roots:null,deny:[],mcp_servers:{},memory_enabled:false,memory_force:false,memory_source:null,memory_channel:null,memory_sender:null,fixed_conversation_key:null,thinking:null,thinking_budget_tokens:null,effort:null,allow_cwd_override:false,setting_sources:null,plugins:[],skills:null,agents:{},codex:{},cursor:{},gemini:{},antigravity:{}},true);
  renderSidebar();
  writeViewUrl(historyMode||'push');
}

function handleClone(){
  if(!cur||cur.type!=='model')return;
  if(!confirmDiscardChanges())return;
  const src=cfg&&cfg.models?cfg.models[cur.id]:null;
  if(!src){showErr('複製元のモデルが見つかりません');return;}
  const cloned=JSON.parse(JSON.stringify(src));
  const baseName=cur.id+'-copy';
  let newKey=baseName;
  let n=2;
  while(cfg.models[newKey]){newKey=baseName+n;n++;}
  cur={type:'new',id:'__new__',clonePreset:cloned};
  renderForm('model','',cloned,true);
  const keyEl=document.getElementById('f-key');
  if(keyEl)keyEl.value=newKey;
  renderSidebar();
  markDirty();
  writeViewUrl('push');
}

const NATIVE_MIB=1024*1024;
const NATIVE_KIB=1024;
function nativeLocalDateTime(value){
  if(!value)return '';
  const date=new Date(value);
  if(Number.isNaN(date.getTime()))return '';
  const pad=function(n){return String(n).padStart(2,'0');};
  return date.getFullYear()+'-'+pad(date.getMonth()+1)+'-'+pad(date.getDate())+'T'+pad(date.getHours())+':'+pad(date.getMinutes())+':'+pad(date.getSeconds());
}
function nativeDateWithOffset(value){
  if(!value)return '';
  const date=new Date(value);
  if(Number.isNaN(date.getTime()))return value;
  const minutes=-date.getTimezoneOffset(),abs=Math.abs(minutes),pad=function(n){return String(n).padStart(2,'0');};
  return value+(minutes>=0?'+':'-')+pad(Math.floor(abs/60))+':'+pad(abs%60);
}
function nativeCallers(){
  return ((document.getElementById('native-callers')||{}).value||'').split(',').map(function(s){return s.trim();}).filter(Boolean);
}
function updateNativeHints(){
  const expiry=document.getElementById('native-expiry'),status=document.getElementById('native-expiry-status');
  if(!expiry||!status)return;
  const relative=document.getElementById('native-expiry-mode').value==='relative';
  const ttl=document.getElementById('native-expiry-seconds'),seconds=Number(ttl.value);
  expiry.parentElement.classList.toggle('hidden',relative);ttl.parentElement.classList.toggle('hidden',!relative);
  const expiryDate=new Date(expiry.value),days=Math.ceil((expiryDate.getTime()-Date.now())/86400000);
  const expired=Number.isFinite(days)&&expiryDate.getTime()<=Date.now();
  status.classList.toggle('native-warning',!!expiry.value&&Number.isFinite(days)&&(days<14||expired));
  status.textContent=!expiry.value?'有効期限を指定してください':!Number.isFinite(days)?'日時を確認してください':expired?'期限切れ ('+Math.ceil((Date.now()-expiryDate.getTime())/86400000)+' 日経過)':days<14?'⚠ 残り '+days+' 日':'残り '+days+' 日';
  if(relative){
    const valid=ttl.value.trim()!==''&&Number.isInteger(seconds)&&seconds>=1&&seconds<=86400;
    status.classList.toggle('native-warning',!valid);
    status.textContent=valid?'初回受付ごとに '+seconds+' 秒の有限期限 (hard timeout 以下)':'1〜86400 の整数秒を指定してください';
  }
  const hint=document.getElementById('native-policy-hints');
  if(!nativeOptions.enabled){if(hint)hint.textContent='';return;}
  const warnings=[];
  const names=nativeCallers();
  const selected=names.map(function(name){return (nativeOptions.clients||[]).find(function(c){return c.name===name;});}).filter(Boolean);
  if(names.length!==selected.length)warnings.push('未登録の Client が含まれています');
  const value=function(id){return Number((document.getElementById(id)||{}).value);};
  if(selected.length){
    [['native-hard-seconds','max_run_seconds',1,'hard_seconds'],['native-memory-mib','max_memory_bytes',NATIVE_MIB,'memory_bytes'],['native-pids','max_processes',1,'pids_limit'],['native-cpus','max_cpus',1,'cpus']].forEach(function(spec){
      const limit=value(spec[0])*spec[2];
      if(Number.isFinite(limit)&&selected.every(function(c){return limit>c[spec[1]];}))warnings.push(spec[3]+' が選択 Client の上限を超えています');
    });
    const path=((document.getElementById('native-workspace-path')||{}).value||'').trim().replace(/\/$/,'');
    if(path&&selected.some(function(c){return !c.workspace_roots.some(function(root){root=root.replace(/\/$/,'');return path===root||path.startsWith(root+'/');});}))warnings.push('workspace_path が一部の Client の workspace_roots 外です');
    if(cur&&cur.type==='model'&&selected.every(function(c){return !c.allowed_agent_models.includes(cur.id);}))warnings.push('model が選択 Client に許可されていません');
  }
  if(hint)hint.textContent=warnings.length?'⚠ '+warnings.join(' / '):'';
}
function renderNativeSettings(grid,p){
  const native=p.native||{},timeout=native.timeout||{};
  grid.appendChild(mkSection('実行方式'));
  const mode=mkBlock(true);mode.appendChild(mkLabel('実行方式'));
  const buttons=document.createElement('div');buttons.className='toggle-group';buttons.id='execution-mode-toggle';
  [['legacy','従来'],['native','Native']].forEach(function(item){
    const button=document.createElement('button');button.type='button';button.id='execution-'+item[0];button.className='tbtn'+((p.execution||'legacy')===item[0]?' active':'');button.textContent=item[1];
    if(item[0]==='native'&&!nativeOptions.enabled&&(p.execution||'legacy')!=='native')button.disabled=true;
    button.addEventListener('click',function(){
      buttons.querySelectorAll('.tbtn').forEach(function(el){el.classList.toggle('active',el===button);});
      section.classList.toggle('hidden',item[0]!=='native'&&nativeOptions.enabled);markDirty();
    });buttons.appendChild(button);
  });
  mode.appendChild(buttons);
  const legacyNote=mkHelp('従来 — この provider の Native chat は未対応です。Native API では legacy runtime profile を指定できます。');
  legacyNote.id='execution-legacy-note';legacyNote.classList.add('hidden');mode.appendChild(legacyNote);grid.appendChild(mode);
  const section=document.createElement('div');section.id='native-settings';section.className='native-settings'+((p.execution||'legacy')==='native'||!nativeOptions.enabled?'':' hidden');
  section.appendChild(mkSection('Native 設定'));
  if(!nativeOptions.enabled){const note=mkHelp('Native 実行はサーバーで無効です。設定値は保持されます。');note.className+=' full';section.appendChild(note);}
  function field(label,id,value,opts){
    const block=mkBlock(!!(opts&&opts.full));block.appendChild(mkLabel(label));
    const input=document.createElement(opts&&opts.textarea?'textarea':'input');input.className='field-input';input.id=id;
    if(input.tagName==='INPUT'){input.type=opts&&opts.type||'text';if(opts&&opts.step)input.step=opts.step;if(opts&&opts.min)input.min=opts.min;}
    input.value=value==null?'':value;
    if(!nativeOptions.enabled)input.disabled=true;
    input.addEventListener('input',function(){section.dataset.touched='true';updateNativeHints();});input.addEventListener('change',updateNativeHints);
    block.appendChild(input);section.appendChild(block);return {block:block,input:input};
  }
  const caller=field('CLIENTS (カンマ区切り)','native-callers',(native.callers||[]).join(', '));
  const callerChoices=document.createElement('datalist');callerChoices.id='native-caller-choices';
  (nativeOptions.clients||[]).forEach(function(c){const option=document.createElement('option');option.value=c.name;callerChoices.appendChild(option);});
  caller.input.setAttribute('list',callerChoices.id);caller.block.appendChild(callerChoices);
  const callerChips=document.createElement('div');callerChips.className='tp-chips';
  (nativeOptions.clients||[]).forEach(function(c){const chip=document.createElement('button');chip.type='button';chip.className='tp-chip';chip.textContent=c.name;chip.disabled=!nativeOptions.enabled;chip.addEventListener('click',function(){const selected=nativeCallers(),index=selected.indexOf(c.name);if(index>=0)selected.splice(index,1);else selected.push(c.name);caller.input.value=selected.join(', ');section.dataset.touched='true';markDirty();updateNativeHints();});callerChips.appendChild(chip);});
  caller.block.appendChild(callerChips);
  const workspace=field('WORKSPACE PATH (絶対パス)','native-workspace-path',native.workspace_path||'',{full:true});
  const browse=document.createElement('button');browse.type='button';browse.className='add-btn';browse.textContent='📂';browse.title='サーバー上の作業ディレクトリを選択';browse.disabled=!nativeOptions.enabled;
  browse.addEventListener('click',function(){openDirectoryBrowser(function(path){workspace.input.value=path;markDirty();updateNativeHints();});});workspace.block.appendChild(browse);
  field('CALLER WORKSPACE REF','native-caller-workspace-ref',native.caller_workspace_ref||'');
  field('POLICY REF','native-policy-ref',native.policy_ref||'');
  field('POLICY VERSION','native-policy-version',native.policy_version??1,{type:'number',min:'1'});
  const expiryMode=mkBlock(false);expiryMode.appendChild(mkLabel('EXPIRY MODE'));
  const expirySelect=document.createElement('select');expirySelect.id='native-expiry-mode';expirySelect.className='field-input';expirySelect.disabled=!nativeOptions.enabled;
  [['absolute','固定日時'],['relative','初回受付からの秒数']].forEach(function(item){const option=document.createElement('option');option.value=item[0];option.textContent=item[1];expirySelect.appendChild(option);});
  expirySelect.value=native.expires_after_seconds==null?'absolute':'relative';
  expirySelect.addEventListener('change',function(){section.dataset.touched='true';markDirty();updateNativeHints();});
  expiryMode.appendChild(expirySelect);section.appendChild(expiryMode);
  const expiry=field('EXPIRES AT (ローカル時刻)','native-expiry',nativeLocalDateTime(native.expires_at),{type:'datetime-local'});
  const ttl=field('EXPIRES AFTER (秒)','native-expiry-seconds',native.expires_after_seconds??300,{type:'number',min:'1',step:'1'});ttl.input.max='86400';
  expiry.block.classList.toggle('hidden',expirySelect.value==='relative');ttl.block.classList.toggle('hidden',expirySelect.value!=='relative');
  const expiryStatus=mkHelp('');expiryStatus.id='native-expiry-status';expiryStatus.className+=' native-expiry-chip';expiryMode.appendChild(expiryStatus);
  field('INSTRUCTIONS','native-instructions',native.instructions||'',{textarea:true,full:true});
  const accept=mkBlock(false);accept.appendChild(mkLabel('SYSTEM INSTRUCTIONS'));
  const acceptButtons=document.createElement('div');acceptButtons.className='toggle-group';
  [['on','ON',true],['off','OFF',false]].forEach(function(item){const button=document.createElement('button');button.type='button';button.id='native-accept-'+item[0];button.className='tbtn'+(!!native.accept_system_instructions===item[2]?' active':'');button.textContent=item[1];button.disabled=!nativeOptions.enabled;button.addEventListener('click',function(){acceptButtons.querySelectorAll('.tbtn').forEach(function(el){el.classList.toggle('active',el===button);});section.dataset.touched='true';markDirty();});acceptButtons.appendChild(button);});
  accept.appendChild(acceptButtons);section.appendChild(accept);
  const tool=mkBlock(false);tool.appendChild(mkLabel('TOOL REFS'));
  const toolLabel=document.createElement('label');const toolCheckbox=document.createElement('input');toolCheckbox.type='checkbox';toolCheckbox.id='native-sandbox-tool';toolCheckbox.checked=(native.tool_refs||[]).includes('builtin:sandbox-exec@1');toolCheckbox.disabled=!nativeOptions.enabled;toolCheckbox.addEventListener('change',function(){section.dataset.touched='true';});toolLabel.appendChild(toolCheckbox);toolLabel.appendChild(document.createTextNode(' builtin:sandbox-exec@1'));tool.appendChild(toolLabel);section.appendChild(tool);
  field('MAX TURNS','native-max-turns',native.max_turns??10,{type:'number',min:'1'});
  field('TIMEOUT SOFT (秒)','native-soft-seconds',timeout.soft_seconds??120,{type:'number',min:'0',step:'any'});
  field('TIMEOUT HARD (秒)','native-hard-seconds',timeout.hard_seconds??300,{type:'number',min:'0',step:'any'});
  field('TIMEOUT GRACE (秒)','native-grace-seconds',timeout.grace_seconds??10,{type:'number',min:'0',step:'any'});
  field('MEMORY (MiB)','native-memory-mib',native.memory_bytes==null?512:native.memory_bytes/NATIVE_MIB,{type:'number',min:'16',step:'any'});
  field('PIDS LIMIT','native-pids',native.pids_limit??128,{type:'number',min:'1'});
  field('CPUS','native-cpus',native.cpus??1,{type:'number',min:'0',step:'any'});
  field('OUTPUT LIMIT (KiB)','native-output-kib',native.output_limit_bytes==null?1024:native.output_limit_bytes/NATIVE_KIB,{type:'number',min:'1',step:'any'});
  const hints=mkHelp('');hints.id='native-policy-hints';hints.className+=' full native-warning';section.appendChild(hints);
  grid.appendChild(section);
}
function collectNativeSettings(){
  const get=function(id){return document.getElementById(id).value.trim();};
  const existing=cur&&cur.type==='model'&&cfg.models[cur.id]&&cfg.models[cur.id].native;
  return {
    callers:nativeCallers(),runtime_profile:existing&&existing.runtime_profile||null,workspace_path:get('native-workspace-path'),
    caller_workspace_ref:get('native-caller-workspace-ref'),policy_ref:get('native-policy-ref'),policy_version:Number(get('native-policy-version')),
    ...(get('native-expiry-mode')==='relative'?{expires_after_seconds:Number(get('native-expiry-seconds'))}:{expires_at:nativeDateWithOffset(get('native-expiry'))}),instructions:document.getElementById('native-instructions').value,
    accept_system_instructions:document.getElementById('native-accept-on').classList.contains('active'),
    tool_refs:document.getElementById('native-sandbox-tool').checked?['builtin:sandbox-exec@1']:[],
    max_turns:Number(get('native-max-turns')),
    timeout:{schema_version:'1',kind:'timeout_policy',soft_seconds:Number(get('native-soft-seconds')),hard_seconds:Number(get('native-hard-seconds')),grace_seconds:Number(get('native-grace-seconds'))},
    memory_bytes:Math.round(Number(get('native-memory-mib'))*NATIVE_MIB),pids_limit:Number(get('native-pids')),
    cpus:Number(get('native-cpus')),output_limit_bytes:Math.round(Number(get('native-output-kib'))*NATIVE_KIB),
  };
}

const CODEX_SANDBOX_MODES=['read-only','workspace-write','danger-full-access'];
function selectedPresetProvider(){
  const ref=((document.getElementById('f-route')||{}).value||'').trim();
  const runtime=ref&&cfg&&cfg.routes&&cfg.routes[ref];
  return runtime?runtime.driver.split('.')[0]:((document.getElementById('f-provider')||{}).value||'claude');
}
function executionEnvironmentError(value,provider,execution){
  if(value==null||value==='')return '';
  if(value!=='isolated'&&value!=='host')return '未対応の execution_environment です。実行環境を選び直してください。';
  if(execution==='native')return '既存の execution=native と新しい実行環境指定は併用できません。既存経路（未指定）を選んでください。';
  if(provider==='claude')return 'Claude はこの新しい実行環境切替に未対応です。既存経路（未指定）では従来の Native / session 経路を維持します。';
  if(!['codex','cursor','gemini','antigravity'].includes(provider))return 'この provider は明示的な実行環境指定に未対応です。';
  if(value==='isolated'&&provider!=='codex')return 'この provider は host のみ対応しています。isolated は Codex の対応済み Agent API 経路に限定されます。';
  return '';
}
function renderExecutionEnvironment(p){
  const block=mkBlock(true);block.appendChild(mkLabel('実行環境'));
  const select=document.createElement('select');select.className='field-input';select.id='f-execution-environment';
  [['','既存経路（未指定）'],['isolated','isolated — AHS 隔離実行'],['host','host — ホスト実行']].forEach(function(item){
    const option=document.createElement('option');option.value=item[0];option.textContent=item[1];select.appendChild(option);
  });
  if(p.execution_environment!=null&&!['isolated','host'].includes(p.execution_environment)){
    const option=document.createElement('option');option.value=String(p.execution_environment);option.textContent='未対応の既存値: '+String(p.execution_environment);option.disabled=true;select.appendChild(option);
  }
  select.value=p.execution_environment==null?'':String(p.execution_environment);select.dataset.touched='false';
  select.addEventListener('change',function(){select.dataset.touched='true';updateExecutionEnvironmentFields(selectedPresetProvider());markDirty();});
  block.appendChild(select);
  const help=mkHelp('');help.id='execution-environment-help';block.appendChild(help);
  block.appendChild(mkHelp('未指定は既存の routing と実行方式 legacy/native を維持します。明示指定は実行開始時に固定され、途中の権限昇格や別環境への自動 fallback は行いません。Provider ごとの対応範囲は異なります。'));
  return block;
}
function updateExecutionEnvironmentFields(provider){
  const select=document.getElementById('f-execution-environment');
  if(!select)return;
  Array.from(select.options||select.children).forEach(function(option){option.disabled=!!executionEnvironmentError(option.value,provider,'legacy');});
  const help=document.getElementById('execution-environment-help');
  const error=executionEnvironmentError(select.value,provider,'legacy');
  if(help)help.textContent=error||(provider==='codex'?'Codex: isolated は Agent API と承認済み host-coding profile の対応付けが必要です。AHS が境界を担い、Codex は externalSandbox / restricted を使用します。従来 chat / session 経路では isolated を拒否します。host は既存の直接実行経路と下の Codex sandbox 設定を使います。':provider==='claude'?'Claude の新しい切替は未対応です。Claude 全体の host 実行を禁止する設定ではなく、未指定なら従来の Native / session 経路を維持します。':'この provider は host のみ対応しています。Codex の AHS 隔離と同じ保証ではありません。未対応の組合せは保存または実行受付時に拒否されます。');
  if(help&&select.value==='host'&&!error)help.textContent+=' host では AHS の外側 filesystem / credential 隔離はなく、実行サービスのユーザー権限と provider 設定で動きます。ホストのネットワークを利用でき、isolated の CPU / RAM / PID 上限保証はありません。danger-full-access は AHS の隔離内で動く設定ではありません。';
  const sandbox=document.getElementById('f-codex-sandbox');
  const isolated=provider==='codex'&&select.value==='isolated';
  if(sandbox){
    sandbox.disabled=isolated;
    Array.from(sandbox.options||sandbox.children).forEach(function(option){if(option.value==='')option.textContent=select.value==='host'?'未指定（host 既定: workspace-write）':'未指定を保持（既存の動作を変更しない）';});
  }
  const sandboxStatus=document.getElementById('codex-sandbox-environment-note');
  if(sandboxStatus)sandboxStatus.textContent=isolated?'現在は isolated: 有効な policy は externalSandbox / restricted です。下の値は host 用の保存設定で、この実行には適用されません。AHS の境界が唯一の隔離境界です。':select.value==='host'?'現在は host: 下の Codex sandbox 設定を適用します。未指定 / null の既定は workspace-write です。':'実行環境は未指定です。下の設定は従来の対応経路で使い、既存の省略時動作は変更しません。';
}
function collectExecutionEnvironment(select,existing,provider,execution){
  let value=existing&&Object.prototype.hasOwnProperty.call(existing,'execution_environment')?existing.execution_environment:undefined;
  if(select&&select.dataset.touched==='true')value=select.value||null;
  const error=executionEnvironmentError(value,provider,execution);
  if(error)throw new Error(error);
  return value;
}

function renderCodexSandbox(p,isNew){
  const block=requireCapability(mkBlock(true),'codex');
  block.appendChild(mkLabel('CODEX SANDBOX（host 用）'));
  const status=mkHelp('');status.id='codex-sandbox-environment-note';block.appendChild(status);
  const select=document.createElement('select');select.className='field-input';select.id='f-codex-sandbox';
  const original=(p.codex||{}).sandbox;
  const known=CODEX_SANDBOX_MODES.includes(original)||original==='full-access';
  if(!known){
    const option=document.createElement('option');option.value='';option.disabled=true;
    option.textContent=original==null?'未指定を保持（既存の動作を変更しない）':'未対応の既存値: '+String(original)+'（選び直してください）';
    select.appendChild(option);
  }
  CODEX_SANDBOX_MODES.forEach(function(value){const option=document.createElement('option');option.value=value;option.textContent=value+(value==='workspace-write'?'（新規の既定）':'');select.appendChild(option);});
  select.value=known?(original==='full-access'?'danger-full-access':original):(isNew&&original==null?'workspace-write':'');
  select.dataset.touched='false';
  select.addEventListener('change',function(){select.dataset.touched='true';markDirty();});
  block.appendChild(select);
  block.appendChild(mkHelp('read-only は Codex の書き込み禁止、workspace-write は workspace 内の書き込み、danger-full-access は Codex 内部 sandbox を無効化します。明示的な host の省略時は workspace-write、既存 Legacy の省略時は SDK の既定を維持します。旧 AHS 隔離経路では外側の AHS 境界は残り、sandbox_exec_v1 は明示値 read-only のみ対応します。'));
  block.appendChild(mkHelp('workspace-write でも SDK が .git / .codex / .agents を保護するため、git add / commit 等は拒否される場合があります。externalSandbox は app-server の別の sandboxPolicy で、isolated では AHS が設定するためこの欄では選びません。実行環境が選択した mode を実装できない場合は失敗し、自動で制限を緩めません。'));
  block.appendChild(mkHelp('旧 Legacy の dangerously_bypass_approvals_and_sandbox はこの欄より優先されます。併用せず Advanced Provider Config から取り除いてください。明示的な host は bypass と approval_mode=auto_review を拒否し、途中の昇格を許可しません。'));
  return block;
}

function codexAdvancedConfig(value){
  const rest=Object.assign({},value||{});
  delete rest.model_provider;
  delete rest.sandbox;
  return rest;
}

function collectCodexSandbox(value,select,existing,isCodex){
  if(!value||typeof value!=='object'||Array.isArray(value))throw new Error('CODEX は JSON object を指定してください');
  const result=Object.assign({},value);
  if(Object.prototype.hasOwnProperty.call(result,'sandbox'))throw new Error('sandbox は CODEX SANDBOX 専用欄で選択してください');
  const previous=existing&&existing.codex||{};
  const hasPrevious=Object.prototype.hasOwnProperty.call(previous,'sandbox');
  const touched=select&&select.dataset.touched==='true';
  if((touched||(!existing&&isCodex))&&result.dangerously_bypass_approvals_and_sandbox)throw new Error('sandbox を指定する前に Advanced Provider Config の dangerously_bypass_approvals_and_sandbox を取り除いてください');
  if(!touched&&hasPrevious){
    if(previous.sandbox!=null&&!CODEX_SANDBOX_MODES.includes(previous.sandbox)&&previous.sandbox!=='full-access')throw new Error('未対応の codex.sandbox です。CODEX SANDBOX を選び直してください');
    result.sandbox=previous.sandbox;
  }else if(select&&(touched||(!existing&&isCodex))){
    if(!CODEX_SANDBOX_MODES.includes(select.value))throw new Error('CODEX SANDBOX を選択してください');
    result.sandbox=select.value;
  }
  return result;
}

function renderForm(type,id,p,isNew){
  invalidateMcpProbe(true);
  deny=(p.deny||[]).slice();
  cursorModelParamsState={};
  Object.entries(((p.cursor||{}).model_params)||{}).forEach(function(entry){cursorModelParamsState[entry[0]]=String(entry[1]);});
  resourceRefs={
    'skill-ref-choices':(p.skill_refs||[]).slice(),
    'agent-ref-choices':(p.agent_refs||[]).slice(),
    'mcp-ref-choices':(p.mcp_refs||[]).slice(),
    'prompt-file-ref-choices':(p.prompt_file_refs||[]).slice(),
  };
  const isDef=type==='defaults';
  const panel=document.getElementById('panel');

  const header=document.createElement('div');
  header.className='panel-header';

  let title;
  if(isDef){
    title=document.createElement('div');
    title.className='panel-title';
    title.textContent='defaults';
  }else{
    title=document.createElement('input');
    title.className='panel-title-input';
    title.id='f-key';
    title.type='text';
    title.value=isNew?'':id;
    title.placeholder='モデルキー名';
    title.setAttribute('spellcheck','false');
    title.setAttribute('autocomplete','off');
  }
  header.appendChild(title);
  if(!isDef&&!isNew){
    const badge=document.createElement('span');badge.className='agent-mode-badge';
    badge.textContent='Agent: '+(agentModelModes[id]||'—');header.appendChild(badge);
  }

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

    const cloneBtn=document.createElement('button');
    cloneBtn.className='btn btn-cancel';
    cloneBtn.id='clone-btn';
    cloneBtn.textContent='複製';
    cloneBtn.addEventListener('click',handleClone);
    btnGroup.appendChild(cloneBtn);
  }
  header.appendChild(btnGroup);

  const grid=document.createElement('div');
  grid.className='fields-grid model-fields-grid';

  if(!isDef)renderNativeSettings(grid,p);

  // Provider を先に確定すると、後続の候補と設定項目を runtime に合わせて絞り込める。
  grid.appendChild(mkSection('Provider & Model'));
  const runtimeBlock=mkBlock(true);runtimeBlock.classList.add('provider-card');runtimeBlock.appendChild(mkLabel('ROUTE'));
  const runtimeSelect=document.createElement('select');runtimeSelect.className='field-input';runtimeSelect.id='f-route';
  // 新しい alias は route を持つ。route の無い既存 alias と defaults だけ、従来の直接指定欄を残す。
  const allowDirect=isDef||(!isNew&&!p.route);
  if(allowDirect){const directRuntime=document.createElement('option');directRuntime.value='';directRuntime.textContent='— 直接指定 (旧形式) —';runtimeSelect.appendChild(directRuntime);}
  Object.keys((cfg&&cfg.routes)||{}).forEach(function(name){const option=document.createElement('option');option.value=name;option.textContent=name;runtimeSelect.appendChild(option);});
  runtimeSelect.value=p.route||(allowDirect?'':Object.keys((cfg&&cfg.routes)||{})[0]||'');runtimeBlock.appendChild(runtimeSelect);runtimeBlock.appendChild(mkHelp(Object.keys((cfg&&cfg.routes)||{}).length?'接続先 (driver / model / endpoint / credential) は route が決めます。この alias では指定しません。route は ROUTES で編集します。':'先に ROUTES で route を追加してください。'));grid.appendChild(runtimeBlock);
  if(!isDef)grid.appendChild(renderAgentBinding(p,runtimeSelect));
  const providerBlock=mkBlock(false);
  providerBlock.classList.add('provider-card');
  providerBlock.appendChild(mkLabel('PROVIDER'));
  const providerSelect=document.createElement('select');
  providerSelect.className='field-input';providerSelect.id='f-provider';
  [['claude','Claude Agent SDK'],['codex','Codex SDK'],['cursor','Cursor SDK'],['gemini','Gemini CLI'],['antigravity','Antigravity CLI']]
    .forEach(function(opt){const o=document.createElement('option');o.value=opt[0];o.textContent=opt[1];providerSelect.appendChild(o);});
  providerSelect.value=p.provider||'claude';
  providerSelect.addEventListener('change',function(){markDirty();loadProviderModels(effectivePresetProvider());applyProviderVisibility(effectivePresetProvider());});
  providerBlock.appendChild(providerSelect);grid.appendChild(providerBlock);
  providerBlock.appendChild(mkHelp('最初に実行基盤を選びます。以降は、この Provider で有効な設定だけを表示します。'));
  const providerNote=mkHelp('');providerNote.id='provider-behavior-note';providerBlock.appendChild(providerNote);

  // 候補取得に失敗しても任意 ID を入力できる editable combobox とする。
  const mb=mkBlock(false);
  mb.classList.add('provider-card');
  mb.appendChild(mkLabel('MODEL ID'));
  const modelRow=document.createElement('div');modelRow.className='field-inline';
  const mi=document.createElement('input');
  mi.className='field-input';mi.type='text';mi.id='f-model';mi.setAttribute('autocomplete','off');mi.setAttribute('spellcheck','false');
  mi.placeholder='候補から選択、または Model ID を手入力';
  mi.value=p.model||'';
  const modelCombo=document.createElement('div');modelCombo.className='model-combobox';
  const modelOptions=document.createElement('div');modelOptions.className='model-options-panel hidden';modelOptions.id='provider-model-options';modelOptions.setAttribute('role','listbox');modelOptions.setAttribute('aria-label','利用可能モデル');
  modelCombo.appendChild(mi);modelCombo.appendChild(modelOptions);initializeModelCombobox(mi,modelOptions,{});
  const refreshModels=document.createElement('button');refreshModels.className='add-btn';refreshModels.type='button';refreshModels.textContent='↻';refreshModels.title='利用可能モデルを再取得';
  refreshModels.addEventListener('click',function(){loadProviderModels(effectivePresetProvider(),true);});
  modelRow.appendChild(modelCombo);modelRow.appendChild(refreshModels);mb.appendChild(modelRow);
  const modelMode=document.createElement('div');modelMode.className='toggle-group';modelMode.style.marginTop='8px';
  const modelPick=document.createElement('button');modelPick.className='tbtn model-mode-btn active';modelPick.id='model-mode-pick';modelPick.textContent='候補から選択';
  const modelManual=document.createElement('button');modelManual.className='tbtn model-mode-btn';modelManual.id='model-mode-manual';modelManual.textContent='手入力';
  modelPick.addEventListener('click',function(){setModelInputMode('pick');});
  modelManual.addEventListener('click',function(){setModelInputMode('manual');});
  modelMode.appendChild(modelPick);modelMode.appendChild(modelManual);mb.appendChild(modelMode);
  const modelSource=document.createElement('div');modelSource.className='model-source';modelSource.id='model-source';modelSource.textContent='候補を取得しています…';mb.appendChild(modelSource);
  mb.appendChild(mkHelp('候補にない ID も入力できます。候補取得の失敗は保存を妨げません。'));
  grid.appendChild(mb);

  function effectivePresetProvider(){
    const definition=((cfg&&cfg.routes)||{})[runtimeSelect.value];
    return definition?definition.driver.split('.')[0]:providerSelect.value;
  }
  function effectivePresetModel(){
    const definition=((cfg&&cfg.routes)||{})[runtimeSelect.value];
    return definition?definition.model:mi.value;
  }
  mi.addEventListener('change',function(){if(effectivePresetProvider()==='cursor')renderCursorModelParameters(effectivePresetModel());});
  function applyRuntimeRefSelection(markChanged){
    const definition=((cfg&&cfg.routes)||{})[runtimeSelect.value];
    const usesRuntimeModel=!!definition;
    providerSelect.disabled=!!definition;mi.disabled=!!definition;
    if(definition){providerSelect.value=definition.driver.split('.')[0];mi.value=definition.model;}
    const provider=effectivePresetProvider();
    applyProviderVisibility(provider);
    providerBlock.classList.toggle('hidden',usesRuntimeModel);
    mb.classList.toggle('hidden',usesRuntimeModel);
    codexEndpointSection.classList.toggle('hidden',provider!=='codex'||usesRuntimeModel);
    cmpb.classList.toggle('hidden',provider!=='codex'||usesRuntimeModel);
    if(!usesRuntimeModel)loadProviderModels(provider);
    if(provider==='cursor')renderCursorModelParameters(effectivePresetModel());
    if(markChanged)markDirty();
  }
  runtimeSelect.addEventListener('change',function(){applyRuntimeRefSelection(true);});

  // Codex の Responses API endpoint 差し替え。model_provider は文字列 (config.toml 定義済み provider の id)
  // または object (custom endpoint 定義) を取るため、専用欄に分けて single source of truth とする。
  const codexEndpointSection=requireCapability(mkSection('Codex Endpoint'),'codex');
  grid.appendChild(codexEndpointSection);
  const cmpb=mkBlock(false);
  requireCapability(cmpb,'codex');
  const codexMp=(p.codex||{}).model_provider;
  let codexMpId='',codexMpBaseUrl='',codexMpEnvKey='';
  if(typeof codexMp==='string'){codexMpId=codexMp;}
  else if(codexMp&&typeof codexMp==='object'){
    codexMpId=codexMp.id||'';codexMpBaseUrl=codexMp.base_url||'';codexMpEnvKey=codexMp.env_key||'';
  }
  cmpb.appendChild(mkLabel('ENDPOINT PROVIDER ID'));
  const cmpIdInput=document.createElement('input');
  cmpIdInput.className='field-input';cmpIdInput.type='text';cmpIdInput.id='f-codex-mp-id';
  cmpIdInput.placeholder='custom（または config.toml 定義済み provider の id）';
  cmpIdInput.value=codexMpId;
  cmpIdInput.addEventListener('input',markDirty);
  cmpb.appendChild(cmpIdInput);
  const cmpBaseUrlLabel=mkLabel('ENDPOINT BASE URL');cmpBaseUrlLabel.style.marginTop='12px';
  cmpb.appendChild(cmpBaseUrlLabel);
  const cmpBaseUrlInput=document.createElement('input');
  cmpBaseUrlInput.className='field-input';cmpBaseUrlInput.type='text';cmpBaseUrlInput.id='f-codex-mp-base-url';
  cmpBaseUrlInput.placeholder='http://localhost:4000/v1（空 = OpenAI 既定 / サブスク）';
  cmpBaseUrlInput.value=codexMpBaseUrl;
  cmpBaseUrlInput.addEventListener('input',markDirty);
  cmpb.appendChild(cmpBaseUrlInput);
  const cmpEnvKeyLabel=mkLabel('ENDPOINT ENV KEY');cmpEnvKeyLabel.style.marginTop='12px';
  cmpb.appendChild(cmpEnvKeyLabel);
  const cmpEnvKeyInput=document.createElement('input');
  cmpEnvKeyInput.className='field-input';cmpEnvKeyInput.type='text';cmpEnvKeyInput.id='f-codex-mp-env-key';
  cmpEnvKeyInput.placeholder='API キーを読む環境変数名（省略可）';
  cmpEnvKeyInput.value=codexMpEnvKey;
  cmpEnvKeyInput.addEventListener('input',markDirty);
  cmpb.appendChild(cmpEnvKeyInput);
  cmpb.appendChild(mkHelp('BASE URL を指定すると model_provider 定義として注入されます（wire_api は responses 固定 — chat は codex 0.144 で廃止）。ID だけ指定した場合は config.toml 定義済み provider の選択になります。route に model_provider がある場合、ここに入力した preset 側の値が優先されます。'));
  grid.appendChild(cmpb);

  grid.appendChild(mkSection('Runtime Defaults'));
  grid.appendChild(renderExecutionEnvironment(p));
  grid.appendChild(renderCodexSandbox(p,isNew&&!(cur&&cur.clonePreset)));
  // BARE と request ごとの CWD 上書きは実行時の既定動作を決めるため、同じセクションに置く。
  const bb=mkBlock(false);
  requireCapability(bb,'claude');
  bb.appendChild(mkLabel('BARE モード（--bare フラグ）'));
  const tg=document.createElement('div');tg.className='toggle-group';
  const onBtn=document.createElement('button');
  onBtn.className='tbtn'+(p.bare?' active':'');onBtn.id='bare-on';onBtn.textContent='ON';
  onBtn.addEventListener('click',function(){setBare(true);});
  const offBtn=document.createElement('button');
  offBtn.className='tbtn'+(!p.bare?' active':'');offBtn.id='bare-off';offBtn.textContent='OFF';
  offBtn.addEventListener('click',function(){setBare(false);});
  tg.appendChild(onBtn);tg.appendChild(offBtn);bb.appendChild(tg);grid.appendChild(bb);

  // CODEX HOME: bare (project_doc_max_bytes=0) が塞ぐのは project の AGENTS.md だけで、
  // $CODEX_HOME/AGENTS.md と plugins は塞げない。個人の作法を継がせたくない preset 用。
  const chb=mkBlock(false);
  requireCapability(chb,'codex');
  chb.appendChild(mkLabel('CODEX HOME（$CODEX_HOME の差し替え）'));
  const chi=document.createElement('input');
  chi.className='field-input';chi.type='text';chi.id='f-codex-home';chi.value=p.codex_home||'';
  chi.placeholder='例: ~/.codex-reviewer（空欄なら ~/.codex）';
  chi.title=chi.value;
  chi.addEventListener('input',function(){chi.title=chi.value;markDirty();});
  chb.appendChild(chi);
  chb.appendChild(mkHelp('空欄なら既定の ~/.codex を使います。差し替えると $CODEX_HOME/AGENTS.md と plugins を継承しません（auth.json も配下なので、認証は symlink で引き継いでください）。'));
  grid.appendChild(chb);

  // CWD OVERRIDE トグル (allow_cwd_override: memory_enabled / memory_force と同パターン)
  const cwdOvb=mkBlock(false);
  cwdOvb.appendChild(mkLabel('CWD OVERRIDE（per-request cwd 上書き許可）'));
  const cwdOvTg=document.createElement('div');cwdOvTg.className='toggle-group';
  const cwdOvOn=document.createElement('button');
  cwdOvOn.className='tbtn'+((p.allow_cwd_override)?' active':'');cwdOvOn.id='cwd-ov-on';cwdOvOn.textContent='ON';
  cwdOvOn.addEventListener('click',function(){setCwdOverride(true);});
  const cwdOvOff=document.createElement('button');
  cwdOvOff.className='tbtn'+(!(p.allow_cwd_override)?' active':'');cwdOvOff.id='cwd-ov-off';cwdOvOff.textContent='OFF';
  cwdOvOff.addEventListener('click',function(){setCwdOverride(false);});
  cwdOvTg.appendChild(cwdOvOn);cwdOvTg.appendChild(cwdOvOff);cwdOvb.appendChild(cwdOvTg);grid.appendChild(cwdOvb);

  // 作業ディレクトリは長い path を無理なく読めるよう、トグルの下で全幅にする。
  const cb=mkBlock(true);
  cb.appendChild(mkLabel('CWD（作業ディレクトリ）'));
  const cwdRow=document.createElement('div');cwdRow.className='field-inline';
  const ci=document.createElement('input');
  ci.className='field-input';ci.type='text';ci.id='f-cwd';ci.value=p.cwd||'~/harness-workspace';
  ci.title=ci.value;
  ci.addEventListener('input',function(){ci.title=ci.value;markDirty();});
  const cwdBrowse=document.createElement('button');cwdBrowse.className='add-btn';cwdBrowse.textContent='📂';cwdBrowse.title='サーバー上の作業ディレクトリを選択';
  cwdBrowse.addEventListener('click',function(){openDirectoryBrowser(function(path){ci.value=path;ci.title=path;markDirty();});});
  cwdRow.appendChild(ci);cwdRow.appendChild(cwdBrowse);cb.appendChild(cwdRow);
  cb.appendChild(mkHelp('ハーネスサーバー側の作業ディレクトリです。ブラウザを開いている端末のフォルダではありません。'));grid.appendChild(cb);

  // CWD ALLOWED ROOTS textarea (allow_cwd_override=true の場合のみ有効)
  // 改行区切りで複数ルートを指定。null の場合は空欄で表示。
  const cwdArb=mkBlock(true);
  cwdArb.appendChild(mkLabel('CWD ALLOWED ROOTS（permit ディレクトリ; 改行区切り）'));
  const cwdAri=document.createElement('textarea');
  cwdAri.className='field-input';cwdAri.id='f-cwd-allowed-roots';
  cwdAri.placeholder='例:\n~/harness-workspace\n/tmp/worktrees';
  cwdAri.value=(p.cwd_allowed_roots?(p.cwd_allowed_roots.join('\n')):'');
  cwdAri.addEventListener('input',function(){autoResizeTextarea(cwdAri);markDirty();});
  cwdArb.appendChild(cwdAri);grid.appendChild(cwdArb);

  // 設定ファイルの読込元と思考設定は、相互に比較しやすい 3 カラムの専用行に限定する。
  const claudeRuntimeFields=document.createElement('div');
  claudeRuntimeFields.className='claude-runtime-fields';

  // SETTING SOURCES セレクト (null と明示リストの round-trip 保持が必要なため select + value 変換)
  // 選択肢: null=(既定: project) / ["project"] / ["user","project"] / ["user","project","local"] / []=(隔離)
  const ssb=mkBlock(false);
  requireCapability(ssb,'claude setting-sources');
  ssb.appendChild(mkLabel('SETTING SOURCES（設定ファイル読み込み元）'));
  const sss=document.createElement('select');
  sss.className='field-input';sss.id='f-setting-sources';
  [
    ['__null__','(既定: project)'],
    ['project','project のみ'],
    ['user,project','user + project（coding preset 推奨）'],
    ['user,project,local','user + project + local'],
    ['__empty__','(なし = 隔離)'],
  ].forEach(function(opt){
    const o=document.createElement('option');o.value=opt[0];o.textContent=opt[1];sss.appendChild(o);
  });
  // 現在値を select に反映: null → "__null__"、[] → "__empty__"、配列 → join(',')
  var ssVal;
  if(p.setting_sources===null||p.setting_sources===undefined){ssVal='__null__';}
  else if(Array.isArray(p.setting_sources)&&p.setting_sources.length===0){ssVal='__empty__';}
  else if(Array.isArray(p.setting_sources)){ssVal=p.setting_sources.join(',');}
  else{ssVal='__null__';}
  sss.value=ssVal;
  sss.addEventListener('change',markDirty);
  ssb.appendChild(sss);claudeRuntimeFields.appendChild(ssb);

  // THINKING セレクト
  const thb=mkBlock(false);
  requireCapability(thb,'claude');
  thb.appendChild(mkLabel('THINKING（思考モード）'));
  const ths=document.createElement('select');
  ths.className='field-input';ths.id='f-thinking';
  [['','(default / SDK 任せ)'],['adaptive','adaptive (Opus 4.6+ 推奨)'],['enabled','enabled (旧形式; budget 必須)'],['disabled','disabled (haiku など非対応モデル)']]
    .forEach(function(opt){const o=document.createElement('option');o.value=opt[0];o.textContent=opt[1];ths.appendChild(o);});
  ths.value=p.thinking||'';
  ths.addEventListener('change',function(){markDirty();applyThinkingBudgetVisibility();});
  thb.appendChild(ths);claudeRuntimeFields.appendChild(thb);

  // EFFORT セレクト
  const efb=mkBlock(false);
  requireCapability(efb,'effort');
  efb.appendChild(mkLabel('EFFORT (推論の深さ / token 消費量)'));
  const efs=document.createElement('select');
  efs.className='field-input';efs.id='f-effort';
  [['','(default)']].concat(COMMON_EFFORT_VALUES.map(function(v){return [v,v];}))
    .forEach(function(opt){const o=document.createElement('option');o.value=opt[0];o.textContent=opt[1];efs.appendChild(o);});
  // backend (build_cursor_session) は model_params.effort を優先するため、
  // 表示もそちらを優先しないと実効値と食い違う。保存時は
  // collectCursorModelParams が model_params 側を落とし、共通 effort 欄へ一本化する。
  const legacyCursorEffort=((p.cursor||{}).model_params||{}).effort;
  efs.value=legacyCursorEffort||p.effort||'';
  if(legacyCursorEffort)delete cursorModelParamsState.effort;
  efs.addEventListener('change',markDirty);
  efb.appendChild(efs);claudeRuntimeFields.appendChild(efb);
  grid.appendChild(claudeRuntimeFields);

  // THINKING BUDGET TOKENS（thinking=enabled のときのみ表示。THINKING/EFFORT の行とは独立したセルに配置）
  const tbb=mkBlock(false);
  requireCapability(tbb,'claude');
  tbb.id='thinking-budget-block';
  tbb.appendChild(mkLabel('THINKING BUDGET TOKENS'));
  const tbi=document.createElement('input');
  tbi.className='field-input';tbi.type='number';tbi.id='f-thinking-budget';
  tbi.placeholder='例: 8192 (enabled モード時のみ)';tbi.min='1024';
  tbi.value=(typeof p.thinking_budget_tokens==='number')?p.thinking_budget_tokens:'';
  tbi.addEventListener('input',markDirty);
  tbb.appendChild(tbi);grid.appendChild(tbb);

  const cursorParamsBlock=mkBlock(true);
  requireCapability(cursorParamsBlock,'cursor-model-params');
  cursorParamsBlock.appendChild(mkLabel('CURSOR MODEL PARAMETERS'));
  const cursorParamsFields=document.createElement('div');cursorParamsFields.id='cursor-model-params-fields';
  cursorParamsBlock.appendChild(cursorParamsFields);
  const cursorParamsStatus=mkHelp('Model を選択すると Cursor SDK catalog から有効な parameter を表示します。');cursorParamsStatus.id='cursor-model-params-status';cursorParamsBlock.appendChild(cursorParamsStatus);
  const cursorRawLabel=mkLabel('RAW MODEL PARAMS (JSON)');cursorRawLabel.style.marginTop='12px';cursorParamsBlock.appendChild(cursorRawLabel);
  const cursorRaw=document.createElement('textarea');cursorRaw.className='field-input';cursorRaw.id='f-cursor-model-params-json';cursorRaw.value=JSON.stringify(cursorModelParamsState,null,2);
  cursorRaw.addEventListener('input',function(){cursorRaw.classList.remove('error');markDirty();autoResizeTextarea(cursorRaw);});
  cursorRaw.addEventListener('blur',function(){try{cursorModelParamsState=normalizeCursorModelParams(JSON.parse(cursorRaw.value||'{}'));renderCursorModelParameters(effectivePresetModel());}catch(e){cursorRaw.classList.add('error');}});
  cursorParamsBlock.appendChild(cursorRaw);
  cursorParamsBlock.appendChild(mkHelp('Catalog に未掲載の将来 parameter も key/value として保持できます。値は Cursor SDK 契約に合わせて string へ正規化されます。'));
  grid.appendChild(cursorParamsBlock);

  // DENY (full)
  const db=mkBlock(true);
  requireCapability(db,'claude tool-policy');
  db.appendChild(mkLabel('DENY（拒否ツール）'));
  const dtags=document.createElement('div');dtags.className='tags';dtags.id='deny-tags';
  db.appendChild(dtags);
  const dar=document.createElement('div');dar.className='add-row';
  const di=document.createElement('input');
  di.className='field-input';di.type='text';di.id='deny-in';di.placeholder='ツール名を入力して Enter… (例: Bash(rm -rf*))';
  di.addEventListener('keydown',function(e){if(e.key==='Enter'){e.preventDefault();addDeny();}});
  const dab=document.createElement('button');dab.className='add-btn';dab.textContent='+';
  dab.addEventListener('click',addDeny);
  dar.appendChild(di);dar.appendChild(dab);db.appendChild(dar);

  // Tool picker
  const tp=document.createElement('div');tp.className='tool-picker';
  const tpToggle=document.createElement('button');tpToggle.className='tool-picker-toggle';
  const tpArrow=document.createElement('span');tpArrow.className='tp-arrow';tpArrow.textContent='►';
  tpToggle.appendChild(tpArrow);tpToggle.appendChild(document.createTextNode(' ツール一覧から選ぶ'));
  const tpBody=document.createElement('div');tpBody.className='tool-picker-body';
  tpToggle.addEventListener('click',function(){
    const open=tpBody.classList.toggle('open');
    tpToggle.classList.toggle('open',open);
  });

  // Individual tools section
  const tpLbl1=document.createElement('div');tpLbl1.className='tp-section-label';tpLbl1.textContent='ツール名';
  tpBody.appendChild(tpLbl1);
  const toolChips=[
    ['Bash','シェルコマンド実行'],['Read','ファイル読み取り'],['Write','ファイル書き込み'],
    ['Edit','ファイル編集'],['Glob','ファイルパターン検索'],['Grep','テキスト検索'],
    ['LS','ディレクトリ一覧'],['Agent','サブエージェント起動'],
    ['WebFetch','Web ページ取得'],['WebSearch','Web 検索'],
    ['TodoWrite','タスク管理'],['NotebookEdit','Notebook 編集'],['LSP','LSP 操作'],
  ];
  const chips1=document.createElement('div');chips1.className='tp-chips';
  toolChips.forEach(function(tc){
    const chip=document.createElement('button');chip.className='tp-chip';chip.type='button';
    chip.textContent=tc[0];chip.title=tc[1];
    chip.addEventListener('click',function(){
      const inp=document.getElementById('deny-in');
      inp.value=tc[0];inp.focus();
    });
    chips1.appendChild(chip);
  });
  tpBody.appendChild(chips1);

  // Pattern examples
  const tpLbl2=document.createElement('div');tpLbl2.className='tp-section-label';tpLbl2.textContent='パターン例';
  tpBody.appendChild(tpLbl2);
  const patChips=[
    'Bash(rm -rf*)','Bash(curl*)','Bash(wget*)','Bash(npm*)','Bash(*)',
    'Write(/etc/*)','Write(*)','Read(/etc/*)','WebFetch(*)','WebSearch(*)',
  ];
  const chips2=document.createElement('div');chips2.className='tp-chips';
  patChips.forEach(function(pat){
    const chip=document.createElement('button');chip.className='tp-chip';chip.type='button';
    chip.textContent=pat;
    chip.addEventListener('click',function(){
      if(!deny.includes(pat)){deny.push(pat);renderDeny();markDirty();}
    });
    chips2.appendChild(chip);
  });
  tpBody.appendChild(chips2);

  // Template bundles
  const tpLbl3=document.createElement('div');tpLbl3.className='tp-section-label';tpLbl3.textContent='テンプレートバンドル';
  tpBody.appendChild(tpLbl3);
  const bundles=[
    {label:'外部通信禁止',items:['Bash(curl*)','Bash(wget*)','WebFetch(*)','WebSearch(*)']},
    {label:'書き込み禁止',items:['Write(*)','Edit(*)','NotebookEdit(*)']},
    {label:'システム保護',items:['Write(/etc/*)','Bash(rm -rf*)','Bash(sudo*)']},
    {label:'完全ロック (Bash)',items:['Bash(*)']},
  ];
  const chips3=document.createElement('div');chips3.className='tp-chips';
  bundles.forEach(function(b){
    const chip=document.createElement('button');chip.className='tp-chip tp-bundle';chip.type='button';
    chip.textContent='+ '+b.label;chip.title=b.items.join(', ');
    chip.addEventListener('click',function(){
      b.items.forEach(function(it){if(!deny.includes(it))deny.push(it);});
      renderDeny();markDirty();
    });
    chips3.appendChild(chip);
  });
  tpBody.appendChild(chips3);

  tp.appendChild(tpToggle);tp.appendChild(tpBody);db.appendChild(tp);
  grid.appendChild(db);

  // 個別リソースは参照名だけを保存し、定義変更を各 Model へ一括反映できるようにする。
  // セクション見出しは子要素 (SKILLS/AGENTS/MCPS/PROMPT FILES) のいずれかが表示される Provider で出す。
  grid.appendChild(requireCapability(mkSection('Individual resources'),'skills agents mcp prompt-files'));
  grid.appendChild(mkResourceChoices('SKILLS (individual)','skill-ref-choices',cfg.skill_definitions||{},'individual Skill','skills'));
  grid.appendChild(mkResourceChoices('AGENTS (individual)','agent-ref-choices',cfg.agent_definitions||{},'individual agent','agents'));
  grid.appendChild(mkResourceChoices('MCPS (individual)','mcp-ref-choices',cfg.mcps||{},'individual MCP','mcp'));
  grid.appendChild(mkResourceChoices('PROMPT FILES (individual)','prompt-file-ref-choices',cfg.prompt_files||{},'individual prompt file','prompt-files'));

  // 既存 preset との互換性を保つため、inline 定義は Advanced として残す。
  const mcb=mkBlock(true);
  requireCapability(mcb,'mcp');
  mcb.classList.add('advanced-card','advanced-collapsed');
  const mcHead=document.createElement('div');
  mcHead.style.cssText='display:flex;justify-content:space-between;align-items:center;margin-bottom:8px';
  const mcLbl=mkLabel('MCP SERVERS（JSON）');
  const mcHint=document.createElement('span');
  mcHint.style.cssText='color:var(--text-dim);font-size:11px';
  mcHint.textContent='不正な JSON は赤枠で警告';
  mcHead.appendChild(mcLbl);mcHead.appendChild(mcHint);
  mcb.appendChild(mcHead);
  const mct=document.createElement('textarea');
  mct.className='field-input';mct.id='f-mcp';
  mct.value=JSON.stringify(p.mcp_servers||{},null,2);
  mct.addEventListener('input',function(){validateMcp();autoResizeTextarea(mct);});
  mcb.appendChild(mct);grid.appendChild(mcb);

  // Advanced は通常の設定から分離し、必要な場合だけ展開する。
  const advancedToggle=document.createElement('button');advancedToggle.className='btn btn-cancel';advancedToggle.id='advanced-toggle';advancedToggle.textContent='Advanced 設定を表示';
  advancedToggle.style.cssText='grid-column:1/-1;justify-content:center';
  advancedToggle.addEventListener('click',function(){
    const collapsed=document.querySelector('.advanced-card.advanced-collapsed')!==null;
    document.querySelectorAll('.advanced-card').forEach(function(card){card.classList.toggle('advanced-collapsed',!collapsed);});
    advancedToggle.textContent=collapsed?'Advanced 設定を隠す':'Advanced 設定を表示';
  });
  grid.appendChild(advancedToggle);

  // Provider 固有設定は選択中の runtime だけを表示し、他 Provider の値は保存時まで保持する。
  const pcb=mkBlock(true);
  pcb.classList.add('advanced-card','advanced-collapsed');pcb.id='provider-config-card';
  pcb.appendChild(mkLabel('ADVANCED PROVIDER CONFIG'));
  const pcGrid=document.createElement('div');
  pcGrid.style.cssText='display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:12px';
  // codex.sandbox / model_provider は専用欄が single source of truth なので、
  // JSON textarea 側の表示・編集対象からは除外する。
  const codexJsonValue=codexAdvancedConfig(p.codex);
  const cursorJsonValue=(function(){
    const rest=Object.assign({},p.cursor||{});
    delete rest.model_params;
    return rest;
  })();
  [['plugins','f-plugins-config','claude'],['skills','f-skills-config','claude'],['agents','f-agents-config','claude'],['codex','f-codex-config','codex'],['cursor','f-cursor-config','cursor'],['gemini','f-gemini-config','gemini'],['antigravity','f-antigravity-config','antigravity']].forEach(function(pair){
    const name=pair[0], id=pair[1];
    const wrap=document.createElement('div');
    wrap.setAttribute('data-provider-config',pair[2]);
    requireCapability(wrap,pair[2]);
    const lbl=mkLabel(name.toUpperCase());
    const ta=document.createElement('textarea');
    ta.className='field-input';ta.id=id;
    ta.value=JSON.stringify(name==='codex'?codexJsonValue:(name==='cursor'?cursorJsonValue:(p[name]===undefined?(name==='skills'?null:(name==='plugins'?[]:{})):p[name])),null,2);
    ta.addEventListener('input',function(){autoResizeTextarea(ta);markDirty();});
    wrap.appendChild(lbl);wrap.appendChild(ta);pcGrid.appendChild(wrap);
  });
  pcb.appendChild(pcGrid);grid.appendChild(pcb);

  // ── MEMORY section ────────────────────────────────────
  const legacyMemorySection=requireCapability(mkSection('Legacy Memory Hook (廃止済み)'),'claude');
  grid.appendChild(legacyMemorySection);

  // MEMORY HOOK トグル
  const memb=mkBlock(false);
  requireCapability(memb,'claude');
  memb.classList.add('advanced-card','advanced-collapsed');
  memb.appendChild(mkLabel('MEMORY HOOK（廃止済み / 読み取り専用）'));
  const memTg=document.createElement('div');memTg.className='toggle-group';
  const memOnBtn=document.createElement('button');
  memOnBtn.className='tbtn'+(p.memory_enabled?' active':'');memOnBtn.id='mem-on';memOnBtn.textContent='ON';
  memOnBtn.disabled=true;
  memOnBtn.addEventListener('click',function(){setMemEnabled(true);});
  const memOffBtn=document.createElement('button');
  memOffBtn.className='tbtn'+(!p.memory_enabled?' active':'');memOffBtn.id='mem-off';memOffBtn.textContent='OFF';
  memOffBtn.disabled=true;
  memOffBtn.addEventListener('click',function(){setMemEnabled(false);});
  memTg.appendChild(memOnBtn);memTg.appendChild(memOffBtn);memb.appendChild(memTg);
  memb.appendChild(mkHelp('旧 /memory/log hook は撤去済みです。会話は harness.interactions を Memory Gateway の session sync が索引します。長期記憶は個別 MCP リソース (MCPS / mcp_refs) から注入してください。'));
  grid.appendChild(memb);

  // MEMORY FORCE トグル
  const fcb=mkBlock(false);
  requireCapability(fcb,'claude');
  fcb.classList.add('advanced-card','advanced-collapsed');
  fcb.appendChild(mkLabel('MEMORY FORCE（廃止済み / 読み取り専用）'));
  const fcTg=document.createElement('div');fcTg.className='toggle-group';
  const fcOnBtn=document.createElement('button');
  fcOnBtn.className='tbtn'+(p.memory_force?' active':'');fcOnBtn.id='force-on';fcOnBtn.textContent='ON';
  fcOnBtn.disabled=true;
  fcOnBtn.addEventListener('click',function(){if(!fcOnBtn.hasAttribute('disabled'))setMemForce(true);});
  const fcOffBtn=document.createElement('button');
  fcOffBtn.className='tbtn'+(!p.memory_force?' active':'');fcOffBtn.id='force-off';fcOffBtn.textContent='OFF';
  fcOffBtn.disabled=true;
  fcOffBtn.addEventListener('click',function(){if(!fcOffBtn.hasAttribute('disabled'))setMemForce(false);});
  fcTg.appendChild(fcOnBtn);fcTg.appendChild(fcOffBtn);fcb.appendChild(fcTg);grid.appendChild(fcb);

  // MEMORY SOURCE 入力（fallback context の source 値。任意文字列。memory-service が受理する値を入れる）
  // datalist で代表値を候補表示するが、その他の文字列も入力可能。
  const msb=mkBlock(false);
  msb.classList.add('advanced-card','advanced-collapsed');
  requireCapability(msb,'claude');
  msb.appendChild(mkLabel('MEMORY SOURCE（fallback 時の source 値; 空欄で manual）'));
  const mss=document.createElement('input');
  mss.className='field-input';mss.id='f-memory-source';mss.type='text';
  mss.setAttribute('list','memory-source-suggestions');
  mss.placeholder='例: openwebui (airi) / discord / n8n / manual / 任意の文字列';
  mss.value=p.memory_source||'';
  mss.disabled=true;
  mss.addEventListener('input',markDirty);
  const dl=document.createElement('datalist');dl.id='memory-source-suggestions';
  ['discord','openwebui','n8n','manual'].forEach(function(v){
    const o=document.createElement('option');o.value=v;dl.appendChild(o);
  });
  msb.appendChild(mss);msb.appendChild(dl);grid.appendChild(msb);

  // MEMORY CHANNEL / MEMORY SENDER は 3 カラムグリッド内でそれぞれ独立したセルとして並べる
  // (THINKING/EFFORT と同様、1 カラム時代の sub-grid は 3 カラム化で不要)

  // MEMORY CHANNEL（fallback 時の channel 値。空欄で f"preset:{model}"）
  const memoryChannelBlock=mkBlock(false);
  requireCapability(memoryChannelBlock,'claude');
  memoryChannelBlock.classList.add('advanced-card','advanced-collapsed');
  memoryChannelBlock.appendChild(mkLabel('MEMORY CHANNEL（fallback 時の channel; 空欄で preset:<model>）'));
  const memoryChannelInput=document.createElement('input');
  memoryChannelInput.className='field-input';memoryChannelInput.id='f-memory-channel';memoryChannelInput.type='text';
  memoryChannelInput.placeholder='例: airi:default / discord:#general';
  memoryChannelInput.value=p.memory_channel||'';
  memoryChannelInput.disabled=true;
  memoryChannelInput.addEventListener('input',markDirty);
  memoryChannelBlock.appendChild(memoryChannelInput);grid.appendChild(memoryChannelBlock);

  // MEMORY SENDER（fallback 時の sender 値。空欄で "default"）
  const memorySenderBlock=mkBlock(false);
  requireCapability(memorySenderBlock,'claude');
  memorySenderBlock.classList.add('advanced-card','advanced-collapsed');
  memorySenderBlock.appendChild(mkLabel('MEMORY SENDER（fallback 時の sender; 空欄で default）'));
  const memorySenderInput=document.createElement('input');
  memorySenderInput.className='field-input';memorySenderInput.id='f-memory-sender';memorySenderInput.type='text';
  memorySenderInput.placeholder='例: <username> / airi-default';
  memorySenderInput.value=p.memory_sender||'';
  memorySenderInput.disabled=true;
  memorySenderInput.addEventListener('input',markDirty);
  memorySenderBlock.appendChild(memorySenderInput);grid.appendChild(memorySenderBlock);

  // FIXED CONVERSATION KEY（ヘッダなし時の固定キー + Clear ボタン。memory section の最後に配置）
  const fkb=mkBlock(true);
  const fkHead=document.createElement('div');
  fkHead.style.cssText='display:flex;justify-content:space-between;align-items:center;margin-bottom:8px';
  const fkLbl=mkLabel('FIXED CONVERSATION KEY（ヘッダなし時の固定セッションキー）');
  const fkHint=document.createElement('span');
  fkHint.style.cssText='color:var(--text-dim);font-size:11px';
  fkHint.textContent='空欄で無効。例: airi:default';
  fkHead.appendChild(fkLbl);fkHead.appendChild(fkHint);
  fkb.appendChild(fkHead);
  const fki=document.createElement('input');
  fki.className='field-input';fki.type='text';fki.id='f-fixed-key';
  fki.placeholder='例: airi:default（空 = ヘッダ駆動 / v2 ハッシュ）';
  fki.value=p.fixed_conversation_key||'';
  fki.addEventListener('input',markDirty);
  fkb.appendChild(fki);grid.appendChild(fkb);
  // SESSION CLEAR ボタンは Sessions タブへ移動済み (Models タブからは撤去)

  while(panel.firstChild)panel.removeChild(panel.firstChild);
  panel.appendChild(header);
  panel.appendChild(grid);

  // DOM 接続後に FORCE の初期 disabled 状態を設定
  updateNativeHints();
  applyForceDisabled(!!p.memory_enabled);
  applyThinkingBudgetVisibility();

  renderDeny();
  // textarea を内容量に合わせて初期表示時に展開する (要素を panel に attach した後でないと scrollHeight が 0)
  autoResizeTextarea(document.getElementById('f-cwd-allowed-roots'));
  autoResizeTextarea(document.getElementById('f-mcp'));
  autoResizeTextarea(document.getElementById('f-plugins-config'));
  autoResizeTextarea(document.getElementById('f-skills-config'));
  autoResizeTextarea(document.getElementById('f-codex-config'));
  autoResizeTextarea(document.getElementById('f-cursor-config'));
  autoResizeTextarea(document.getElementById('f-cursor-model-params-json'));
  autoResizeTextarea(document.getElementById('f-gemini-config'));
  autoResizeTextarea(document.getElementById('f-antigravity-config'));
  autoResizeTextarea(document.getElementById('native-instructions'));
  clearDirty();
  applyRuntimeRefSelection(false);
}

// textarea を内容量に合わせて auto-resize する。
// CSS overflow:hidden + style.height = scrollHeight で全行表示。
// resize:vertical は残しておくのでユーザーが手動で縮めることも可能。
function autoResizeTextarea(el){
  if(!el)return;
  el.style.height='auto';
  // 余白 (padding/border) 込みで合わせる
  el.style.height=(el.scrollHeight+2)+'px';
}

// MCP JSON は長い認証・接続設定を扱うため、画面を押し流さず textarea 内で閲覧できる上限を設ける。
function resizeMcpServerEditor(el){
  if(!el)return;
  const minHeight=320;
  const maxHeight=Math.max(minHeight,Math.floor(window.innerHeight*.65));
  el.style.height='auto';
  const contentHeight=el.scrollHeight+2;
  el.style.height=Math.max(minHeight,Math.min(contentHeight,maxHeight))+'px';
  el.style.overflowY=contentHeight>maxHeight?'auto':'hidden';
}

// Probe は表示中の draft 専用。編集・再描画・移動後の遅延応答は反映しない。
function invalidateMcpProbe(dispose){
  const state=mcpProbeState;
  if(!state)return;
  state.requestToken+=1;
  clearTimeout(state.timer);state.timer=null;
  if(state.controller)state.controller.abort();
  state.controller=null;state.pending=false;
  state.probe.disabled=false;state.probe.textContent='疎通確認';
  state.cancel.classList.add('hidden');
  state.result.textContent='';state.result.className='mcp-probe-result hidden';
  state.result.setAttribute('aria-busy','false');
  if(dispose)mcpProbeState=null;
}

function mkMcpProbeControls(editor){
  const block=document.createElement('div');block.className='mcp-probe';
  const help=mkHelp('現在の JSON（未保存の変更を含む）で stdio / SSE / HTTP の initialize と tools/list のみを確認します。設定の保存・LLM 呼び出し・ツール実行は行いません。stdio は「疎通確認」を押すと設定したコマンドを AHS ホスト上で起動します。');
  help.id='mcp-probe-help';block.appendChild(help);
  const actions=document.createElement('div');actions.className='mcp-probe-actions';
  const probe=document.createElement('button');probe.type='button';probe.id='mcp-probe-btn';probe.className='btn btn-cancel';probe.textContent='疎通確認';probe.setAttribute('aria-describedby',help.id);probe.addEventListener('click',handleMcpProbe);actions.appendChild(probe);
  const cancel=document.createElement('button');cancel.type='button';cancel.id='mcp-probe-cancel';cancel.className='btn btn-cancel hidden';cancel.textContent='疎通確認を中止';cancel.addEventListener('click',cancelMcpProbe);actions.appendChild(cancel);block.appendChild(actions);
  const result=document.createElement('div');result.id='mcp-probe-result';result.className='mcp-probe-result hidden';result.setAttribute('role','status');result.setAttribute('aria-live','polite');result.setAttribute('aria-atomic','true');block.appendChild(result);
  mcpProbeState={editor:editor,probe:probe,cancel:cancel,result:result,requestToken:0,pending:false,controller:null,timer:null};
  return block;
}

function showMcpProbeMessage(state,message,status){
  state.result.className='mcp-probe-result'+(status?' is-'+status:'');
  state.result.textContent=message;
}

function cancelMcpProbe(){
  const state=mcpProbeState;
  if(!state||!state.pending)return;
  invalidateMcpProbe(false);
  showMcpProbeMessage(state,'疎通確認を中止しました。入力内容は保持されています。サーバー側の終了処理には少し時間がかかる場合があります。');
}

function renderMcpProbeResult(state,result){
  const labels={ok:'接続成功',no_tools:'接続成功：公開ツールは 0 件です',tools_unsupported:'接続成功：tools capability は未対応です',error:'疎通確認に失敗しました'};
  if(!result||!Object.prototype.hasOwnProperty.call(labels,result.status)){
    showMcpProbeMessage(state,'疎通確認の応答を確認できませんでした。再度お試しください。','error');return;
  }
  showMcpProbeMessage(state,labels[result.status],result.status==='error'?'error':result.status==='ok'?'success':'notice');
  const stages={validation:'設定の検証',connect:'接続',initialize:'initialize',tools_list:'tools/list',cleanup:'終了処理'};
  const details=[];
  if(stages[result.stage])details.push('段階: '+stages[result.stage]);
  if(Number.isFinite(result.elapsed_ms)&&result.elapsed_ms>=0)details.push('所要時間: '+(result.elapsed_ms/1000).toFixed(2)+' 秒');
  if(result.status==='tools_unsupported')details.push('ツール数: 未対応');
  else if(Number.isInteger(result.tool_count)&&result.tool_count>=0)details.push('ツール数: '+result.tool_count);
  if(details.length){const meta=document.createElement('div');meta.className='mcp-probe-meta';meta.textContent=details.join(' / ');state.result.appendChild(meta);}
  if(typeof result.message==='string'&&result.message){const message=document.createElement('div');message.className='mcp-probe-meta';message.textContent=result.message;state.result.appendChild(message);}
  if(Array.isArray(result.tools)&&result.tools.length){
    const list=document.createElement('ul');list.className='mcp-probe-tools';
    result.tools.forEach(function(tool){if(tool&&typeof tool.name==='string'){const item=document.createElement('li');item.textContent=tool.name;list.appendChild(item);}});
    state.result.appendChild(list);
  }
}

async function handleMcpProbe(){
  const state=mcpProbeState;
  if(!state||state.pending||!cur||cur.type!=='mcp'||document.getElementById('resource-server')!==state.editor)return;
  invalidateMcpProbe(false);
  const draft=state.editor.value;
  let server;
  try{
    server=JSON.parse(draft);
    if(!server||typeof server!=='object'||Array.isArray(server))throw new Error('object required');
  }catch(e){showMcpProbeMessage(state,'MCP SERVER は有効な JSON object で入力してください。','error');return;}
  const requestToken=state.requestToken,navigation=navigationGeneration;
  const isCurrent=function(){return mcpProbeState===state&&requestToken===state.requestToken&&navigation===navigationGeneration&&document.getElementById('resource-server')===state.editor&&state.editor.value===draft;};
  state.pending=true;state.controller=new AbortController();
  state.probe.disabled=true;state.probe.textContent='疎通確認中…';state.cancel.classList.remove('hidden');
  showMcpProbeMessage(state,'接続・initialize・tools/list を確認しています（最大 20 秒）…');state.result.setAttribute('aria-busy','true');
  state.timer=setTimeout(function(){
    if(!isCurrent())return;
    invalidateMcpProbe(false);
    showMcpProbeMessage(state,'疎通確認は 20 秒でタイムアウトしました。接続先と設定を確認してください。','error');
  },20000);
  try{
    const result=await api('/admin/mcp-probe',{method:'POST',body:JSON.stringify({server:server}),signal:state.controller.signal});
    if(isCurrent())renderMcpProbeResult(state,result);
  }catch(e){
    if(!isCurrent())return;
    // validation / transport errors may include sensitive input; do not echo them.
    showMcpProbeMessage(state,e.status===400||e.status===422?'MCP 設定を検証できませんでした。JSON の接続設定を確認してください。':e.status===401||e.status===403?'疎通確認の認証に失敗しました。管理画面の認証を確認してください。':'疎通確認に失敗しました。接続先・設定・管理サーバーの状態を確認してください。','error');
  }finally{
    if(isCurrent()){
      clearTimeout(state.timer);state.timer=null;state.controller=null;state.pending=false;
      state.probe.disabled=false;state.probe.textContent='疎通確認';state.cancel.classList.add('hidden');state.result.setAttribute('aria-busy','false');
    }
  }
}

// thinking=enabled のときのみ THINKING BUDGET TOKENS ブロックを表示する
function applyThinkingBudgetVisibility(){
  const sel=document.getElementById('f-thinking');
  const blk=document.getElementById('thinking-budget-block');
  if(!sel||!blk)return;
  blk.style.display=(sel.value==='enabled')?'':'none';
}

function mkBlock(full){
  const d=document.createElement('div');
  d.className='field-block'+(full?' full':'');
  return d;
}
function mkLabel(text){
  const d=document.createElement('div');d.className='field-label';d.textContent=text;
  const key=Object.keys(FIELD_HELP).find(function(candidate){return text===candidate||text.startsWith(candidate+'（')||text.startsWith(candidate+' ');});
  d.title=key?FIELD_HELP[key]:'用途: Model preset の設定値。既定: 未指定。適用: 表示中の Provider。注意: 保存前に値を確認してください。';
  return d;
}
function mkHelp(text){
  const d=document.createElement('div');d.className='field-help';d.textContent=text;return d;
}
function mkSection(text){
  // セクション見出し: 竹割りバー (横線) + 大文字ラベル。grid 全幅を取る
  const d=document.createElement('div');d.className='section-header';d.textContent=text;return d;
}
// capability はスペース区切りで複数指定できる (例: 'claude mcp prompt-files')。
// いずれか 1 つでも現在 Provider の capability set に含まれれば表示する。
function requireCapability(el,capability){
  el.setAttribute('data-capability',capability);return el;
}
let resourceRefs={},resourceKinds={};

function mkResourceChoices(label,id,resources,kind,capability){
  resourceKinds[id]=kind;
  const block=requireCapability(mkBlock(true),capability||'claude');block.classList.add('resource-choice-block');block.appendChild(mkLabel(label));
  const selection=document.createElement('div');selection.className='resource-selection';
  const selectionHeader=document.createElement('div');selectionHeader.className='resource-selection-header';
  const selectionLabel=document.createElement('span');selectionLabel.textContent='設定済み';
  const selectionCount=document.createElement('span');selectionCount.className='resource-selection-count';selectionCount.id=id+'-count';selectionCount.setAttribute('aria-label','設定済み件数');
  selectionHeader.appendChild(selectionLabel);selectionHeader.appendChild(selectionCount);selection.appendChild(selectionHeader);
  const choices=document.createElement('div');choices.id=id;choices.className='resource-selected-list';choices.setAttribute('role','list');selection.appendChild(choices);block.appendChild(selection);
  const picker=document.createElement('details');picker.className='resource-add-picker';picker.id=id+'-picker';
  const trigger=document.createElement('summary');trigger.className='resource-add-trigger';trigger.textContent='+ '+kind+' を追加';picker.appendChild(trigger);
  const panel=document.createElement('div');panel.className='resource-picker-panel';panel.setAttribute('role','dialog');panel.setAttribute('aria-label',kind+' の追加候補');
  const search=document.createElement('input');search.className='field-input resource-picker-search';search.type='search';search.placeholder='名前または説明を検索…';search.setAttribute('aria-label',kind+' を検索');panel.appendChild(search);
  const options=document.createElement('div');options.className='resource-picker-options';panel.appendChild(options);picker.appendChild(panel);block.appendChild(picker);
  trigger.addEventListener('click',function(event){if(picker.dataset.disabled==='true')event.preventDefault();});
  picker.addEventListener('toggle',function(){
    if(!picker.open)return;
    document.querySelectorAll('.resource-add-picker[open]').forEach(function(other){if(other!==picker)other.open=false;});
    search.value='';renderResourcePickerOptions(id,resources,'',picker);requestAnimationFrame(function(){search.focus();});
  });
  search.addEventListener('input',function(){renderResourcePickerOptions(id,resources,search.value,picker);});
  renderResourceChoices(id,resources,kind,choices);return block;
}

function addResourceRef(id,resources,name){
  if(!name||(resourceRefs[id]||[]).includes(name))return;
  resourceRefs[id].push(name);renderResourceChoices(id,resources);markDirty();
}

function removeResourceRef(id,resources,index){
  resourceRefs[id].splice(index,1);renderResourceChoices(id,resources);markDirty();
}

function renderResourcePickerOptions(id,resources,query,pickerEl){
  const picker=pickerEl||document.getElementById(id+'-picker');
  if(!picker)return;
  const options=picker.querySelector('.resource-picker-options');
  while(options.firstChild)options.removeChild(options.firstChild);
  const selected=resourceRefs[id]||[];
  const needle=(query||'').trim().toLowerCase();
  const available=Object.keys(resources).filter(function(name){
    if(selected.includes(name))return false;
    const description=(resources[name]||{}).description||'';
    return !needle||(name+' '+description).toLowerCase().includes(needle);
  });
  if(!available.length){
    const empty=document.createElement('div');empty.className='resource-picker-empty';empty.textContent=needle?'一致する候補はありません':'追加できる resource はありません';options.appendChild(empty);return;
  }
  available.forEach(function(name){
    const resource=resources[name]||{};
    const option=document.createElement('button');option.className='resource-picker-option';option.type='button';
    const nameEl=document.createElement('div');nameEl.className='resource-picker-option-name';nameEl.textContent=name;option.appendChild(nameEl);
    if(resource.description){const description=document.createElement('div');description.className='resource-picker-option-description';description.textContent=resource.description;option.appendChild(description);}
    option.addEventListener('click',function(){addResourceRef(id,resources,name);picker.open=false;picker.querySelector('.resource-add-trigger').focus();});
    options.appendChild(option);
  });
}

function renderResourceChoices(id,resources,kind,choicesEl){
  const choices=choicesEl||document.getElementById(id);
  if(!choices)return;
  while(choices.firstChild)choices.removeChild(choices.firstChild);
  const selected=resourceRefs[id]||[];
  const block=choices.closest('.resource-choice-block');
  const count=block?block.querySelector('.resource-selection-count'):null;if(count)count.textContent=String(selected.length);
  const picker=block?block.querySelector('.resource-add-picker'):null;
  if(picker){
    // 設定済み resource の重複選択を防ぎ、全件追加後は picker を開けないことを明示する。
    const available=Object.keys(resources).some(function(name){return !selected.includes(name);});
    const trigger=picker.querySelector('.resource-add-trigger');const resourceKind=kind||resourceKinds[id]||'resource';
    picker.dataset.disabled=String(!available);trigger.setAttribute('aria-disabled',String(!available));trigger.textContent=available?'+ '+resourceKind+' を追加':'追加候補なし';
    if(!available)picker.open=false;
    renderResourcePickerOptions(id,resources,'',picker);
  }
  if(!selected.length){
    const empty=document.createElement('div');empty.className='resource-selected-empty';empty.textContent='まだ設定されていません';choices.appendChild(empty);return;
  }
  selected.forEach(function(name,index){
    const resource=resources[name]||{};
    const row=document.createElement('div');row.className='resource-selected-item';row.setAttribute('role','listitem');
    const copy=document.createElement('div');copy.className='resource-selected-copy';
    const nameEl=document.createElement('div');nameEl.className='resource-selected-name';nameEl.textContent=name;nameEl.title=name;copy.appendChild(nameEl);
    if(resource.description){const description=document.createElement('div');description.className='resource-selected-description';description.textContent=resource.description;description.title=resource.description;copy.appendChild(description);}
    const remove=document.createElement('button');remove.className='list-x resource-remove';remove.type='button';remove.textContent='×';remove.title='設定から外す';remove.setAttribute('aria-label',name+' を設定から外す');remove.addEventListener('click',function(){removeResourceRef(id,resources,index);});
    row.appendChild(copy);row.appendChild(remove);choices.appendChild(row);
  });
}

function collectSelectedResources(id){
  return (resourceRefs[id]||[]).slice();
}

// Dropdown らしい light dismiss を補い、編集フォーム上へ開いた panel を残さない。
document.addEventListener('click',function(event){
  if(!event.target.closest('.resource-add-picker'))document.querySelectorAll('.resource-add-picker[open]').forEach(function(picker){picker.open=false;});
  if(!event.target.closest('.model-combobox')&&!event.target.closest('.model-mode-btn'))document.querySelectorAll('.model-options-panel:not(.hidden)').forEach(function(list){const input=list.closest('.model-combobox').querySelector('[role="combobox"]');closeModelOptions(list,input);});
});
document.addEventListener('keydown',function(event){
  if(event.key!=='Escape')return;
  document.querySelectorAll('.resource-add-picker[open]').forEach(function(picker){picker.open=false;picker.querySelector('.resource-add-trigger').focus();});
  document.querySelectorAll('.model-options-panel:not(.hidden)').forEach(function(list){const input=list.closest('.model-combobox').querySelector('[role="combobox"]');closeModelOptions(list,input);});
});

function normalizeCursorModelParams(value){
  if(!value||typeof value!=='object'||Array.isArray(value))throw new Error('cursor.model_params は object で指定してください');
  const normalized={};
  Object.keys(value).forEach(function(key){
    const clean=String(key).trim();if(!clean)throw new Error('cursor.model_params の key は空にできません');
    const raw=value[key];
    if(raw===null||typeof raw==='object')throw new Error('cursor.model_params.'+clean+' は scalar value で指定してください');
    normalized[clean]=typeof raw==='boolean'?(raw?'true':'false'):String(raw);
  });
  return normalized;
}
function syncCursorModelParamsRaw(){
  const raw=document.getElementById('f-cursor-model-params-json');
  if(raw){raw.value=JSON.stringify(cursorModelParamsState,null,2);autoResizeTextarea(raw);}
}
function setEffortSelectValues(values){
  const select=document.getElementById('f-effort');if(!select)return;
  const current=select.value;
  while(select.firstChild)select.removeChild(select.firstChild);
  const def=document.createElement('option');def.value='';def.textContent='(default)';select.appendChild(def);
  values.forEach(function(value){const o=document.createElement('option');o.value=value;o.textContent=value;select.appendChild(o);});
  if(current&&!values.includes(current)){const o=document.createElement('option');o.value=current;o.textContent=current+' (current)';select.appendChild(o);}
  select.value=current;
}
function renderCursorModelParameters(modelId){
  const container=document.getElementById('cursor-model-params-fields');
  const status=document.getElementById('cursor-model-params-status');
  if(!container)return;
  while(container.firstChild)container.removeChild(container.firstChild);
  const detail=cursorModelCatalog[modelId]||null;
  const parameters=detail&&Array.isArray(detail.parameters)?detail.parameters:[];
  const effort=parameters.find(function(parameter){return parameter.id==='effort';});
  if(effort&&Array.isArray(effort.values)&&effort.values.length){setEffortSelectValues(effort.values.map(function(item){return item.value;}));}
  else if((document.getElementById('f-provider')||{}).value==='cursor'){setEffortSelectValues(CURSOR_EFFORT_FALLBACK);}
  const visible=parameters.filter(function(parameter){return parameter.id!=='effort';});
  visible.forEach(function(parameter){
    const wrap=document.createElement('div');wrap.className='field-block';wrap.style.marginTop='10px';
    wrap.appendChild(mkLabel((parameter.label||parameter.id)+' ('+parameter.id+')'));
    const values=Array.isArray(parameter.values)?parameter.values:[];
    let input;
    if(values.length){
      input=document.createElement('select');input.className='field-input';
      const d=document.createElement('option');d.value='';d.textContent='(model default)';input.appendChild(d);
      values.forEach(function(item){const o=document.createElement('option');o.value=item.value;o.textContent=item.label||item.value;input.appendChild(o);});
      const current=cursorModelParamsState[parameter.id]||'';
      if(current&&!values.some(function(item){return item.value===current;})){const o=document.createElement('option');o.value=current;o.textContent=current+' (current)';input.appendChild(o);}
      input.value=current;
      input.addEventListener('change',function(){if(input.value)cursorModelParamsState[parameter.id]=input.value;else delete cursorModelParamsState[parameter.id];syncCursorModelParamsRaw();markDirty();});
    }else{
      input=document.createElement('input');input.type='text';input.className='field-input';input.placeholder='(model default)';input.value=cursorModelParamsState[parameter.id]||'';
      input.addEventListener('input',function(){if(input.value)cursorModelParamsState[parameter.id]=input.value;else delete cursorModelParamsState[parameter.id];syncCursorModelParamsRaw();markDirty();});
    }
    wrap.appendChild(input);container.appendChild(wrap);
  });
  if(status){
    if(detail)status.textContent=visible.length||effort?'取得元: Cursor SDK model catalog':'この model は追加 parameter を公開していません。';
    else status.textContent='Catalog 情報がないため RAW MODEL PARAMS で手入力できます。';
  }
  syncCursorModelParamsRaw();
}
function collectCursorModelParams(){
  const raw=document.getElementById('f-cursor-model-params-json');
  if(!raw)return Object.assign({},cursorModelParamsState);
  const parsed=normalizeCursorModelParams(JSON.parse(raw.value||'{}'));
  delete parsed.effort;
  cursorModelParamsState=parsed;
  return Object.assign({},parsed);
}

function setMemEnabled(v){
  const on=document.getElementById('mem-on');
  const off=document.getElementById('mem-off');
  if(on)on.className='tbtn'+(v?' active':'');
  if(off)off.className='tbtn'+(!v?' active':'');
  applyForceDisabled(v);
  if(!v)setMemForce(false);  // HOOK OFF 時は FORCE もリセット
  markDirty();
}
function setMemForce(v){
  const on=document.getElementById('force-on');
  const off=document.getElementById('force-off');
  if(on)on.className='tbtn'+(v?' active':'');
  if(off)off.className='tbtn'+(!v?' active':'');
  markDirty();
}
function applyForceDisabled(hookEnabled){
  ['force-on','force-off'].forEach(function(id){
    const el=document.getElementById(id);
    if(!el)return;
    if(hookEnabled){el.removeAttribute('disabled');}
    else{el.setAttribute('disabled','');}
  });
}

function setBare(v){
  const on=document.getElementById('bare-on');
  const off=document.getElementById('bare-off');
  if(on)on.className='tbtn'+(v?' active':'');
  if(off)off.className='tbtn'+(!v?' active':'');
  markDirty();
}

function setCwdOverride(v){
  const on=document.getElementById('cwd-ov-on');
  const off=document.getElementById('cwd-ov-off');
  if(on)on.className='tbtn'+(v?' active':'');
  if(off)off.className='tbtn'+(!v?' active':'');
  markDirty();
}

function addDeny(){
  const i=document.getElementById('deny-in');
  const v=(i.value||'').trim();
  if(v&&!deny.includes(v)){deny.push(v);renderDeny();markDirty();}
  i.value='';i.focus();
}
function removeDeny(idx){deny.splice(idx,1);renderDeny();markDirty();}
function renderDeny(){
  const el=document.getElementById('deny-tags');
  if(!el)return;
  while(el.firstChild)el.removeChild(el.firstChild);
  deny.forEach(function(t,i){
    const span=document.createElement('span');span.className='tag';
    const txt=document.createTextNode(t);
    const x=document.createElement('span');x.className='tag-x';x.textContent='\u00D7';
    x.title='削除';
    x.addEventListener('click',function(){removeDeny(i);});
    span.appendChild(txt);span.appendChild(x);el.appendChild(span);
  });
}

function validateMcp(){
  const el=document.getElementById('f-mcp');
  if(!el)return true;
  try{JSON.parse(el.value);el.classList.remove('error');return true;}
  catch(e){el.classList.add('error');return false;}
}

function closeModelOptions(list,input){
  if(!list||!input)return;
  list.classList.add('hidden');list._activeIndex=-1;
  input.setAttribute('aria-expanded','false');input.removeAttribute('aria-activedescendant');
}

function renderModelOptions(list,input,query){
  const needle=(query===undefined?input.value:query||'').trim().toLowerCase();
  const items=(list._modelItems||[]).filter(function(item){return !needle||item.id.toLowerCase().includes(needle)||(item.label||'').toLowerCase().includes(needle);});
  while(list.firstChild)list.removeChild(list.firstChild);
  list._activeIndex=-1;
  if(!items.length){const empty=document.createElement('div');empty.className='model-options-empty';empty.textContent=needle?'一致する候補はありません':'利用可能な候補はありません';list.appendChild(empty);return;}
  items.forEach(function(item,index){
    const option=document.createElement('button');option.type='button';option.tabIndex=-1;option.className='model-option';option.id=list.id+'-option-'+index;option.setAttribute('role','option');option.setAttribute('aria-selected','false');option.dataset.value=item.id;
    const id=document.createElement('span');id.className='model-option-id';id.textContent=item.id;option.appendChild(id);
    if(item.label&&item.label!==item.id){const label=document.createElement('span');label.className='model-option-label';label.textContent=item.label;option.appendChild(label);}
    option.addEventListener('pointerdown',function(event){event.preventDefault();});
    option.addEventListener('click',function(){input.value=item.id;markDirty();closeModelOptions(list,input);input.dispatchEvent(new Event('change'));input.focus();});
    list.appendChild(option);
  });
}

function openModelOptions(list,input,filterCurrent){
  const manual=document.getElementById(input.dataset.manualId||'model-mode-manual');
  if(manual&&manual.classList.contains('active'))return;
  renderModelOptions(list,input,filterCurrent?input.value:'');list.classList.remove('hidden');input.setAttribute('aria-expanded','true');
}

function moveModelOption(list,input,direction){
  const options=Array.from(list.querySelectorAll('.model-option'));
  if(!options.length)return;
  list._activeIndex=list._activeIndex<0?(direction>0?0:options.length-1):(list._activeIndex+direction+options.length)%options.length;
  options.forEach(function(option,index){const active=index===list._activeIndex;option.classList.toggle('active',active);option.setAttribute('aria-selected',String(active));});
  const active=options[list._activeIndex];input.setAttribute('aria-activedescendant',active.id);active.scrollIntoView({block:'nearest'});
}

function initializeModelCombobox(input,list,targets){
  targets=targets||{};list._modelItems=[];list._activeIndex=-1;
  input.setAttribute('role','combobox');input.setAttribute('aria-autocomplete','list');input.setAttribute('aria-haspopup','listbox');input.setAttribute('aria-controls',list.id);input.setAttribute('aria-expanded','false');input.dataset.manualId=targets.manualId||'model-mode-manual';
  input.addEventListener('focus',function(){openModelOptions(list,input,false);});
  input.addEventListener('click',function(){openModelOptions(list,input,false);});
  input.addEventListener('input',function(){openModelOptions(list,input,true);});
  input.addEventListener('keydown',function(event){
    if(event.key==='ArrowDown'||event.key==='ArrowUp'){event.preventDefault();if(list.classList.contains('hidden'))openModelOptions(list,input,false);moveModelOption(list,input,event.key==='ArrowDown'?1:-1);}
    else if(event.key==='Enter'&&!list.classList.contains('hidden')&&list._activeIndex>=0){event.preventDefault();const active=list.querySelectorAll('.model-option')[list._activeIndex];if(active)active.click();}
    else if(event.key==='Escape'||event.key==='Tab'){closeModelOptions(list,input);}
  });
}

function modelDiscoveryContext(provider,targets){
  targets=targets||{};
  const baseUrlId=provider==='claude'?targets.claudeBaseUrlId:provider==='codex'?targets.codexBaseUrlId:null;
  const apiKeyEnvId=provider==='claude'?targets.claudeApiKeyEnvId:provider==='codex'?targets.codexApiKeyEnvId:null;
  return {
    baseUrl:baseUrlId?((document.getElementById(baseUrlId)||{}).value||'').trim():'',
    apiKeyEnv:apiKeyEnvId?((document.getElementById(apiKeyEnvId)||{}).value||'').trim():''
  };
}

async function loadProviderModels(provider,force,targets){
  targets=targets||{};
  const generation=++modelDiscoveryGeneration;
  const list=document.getElementById(targets.listId||'provider-model-options');
  const status=document.getElementById(targets.statusId||'model-source');
  const providerId=targets.providerId||'f-provider';
  const input=document.getElementById(targets.inputId||'f-model');
  if(!list||!status||!input)return;
  const context=modelDiscoveryContext(provider,targets);
  const params=new URLSearchParams();
  if(force)params.set('refresh','true');
  if(context.baseUrl)params.set('endpoint_base_url',context.baseUrl);
  if(context.apiKeyEnv)params.set('endpoint_api_key_env',context.apiKeyEnv);
  const query=params.toString();
  closeModelOptions(list,input);list._modelItems=[];
  status.textContent='候補を取得しています…';
  try{
    const data=await api('/admin/providers/'+encodeURIComponent(provider)+'/models'+(query?'?'+query:''));
    const currentProvider=(document.getElementById(providerId)||{}).value;
    const currentContext=modelDiscoveryContext(provider,targets);
    if(generation!==modelDiscoveryGeneration||currentProvider!==provider||currentContext.baseUrl!==context.baseUrl||currentContext.apiKeyEnv!==context.apiKeyEnv)return;
    list._modelItems=(data.models||[]).map(function(item){return typeof item==='string'?{id:item,label:''}:{id:item.id,label:item.label||''};});
    if(provider==='cursor'&&(targets.inputId||'f-model')==='f-model'){
      cursorModelCatalog={};
      (data.model_details||[]).forEach(function(detail){if(detail&&detail.id)cursorModelCatalog[detail.id]=detail;});
      renderCursorModelParameters(input.value);
    }
    renderModelOptions(list,input);
    status.textContent=(data.warning?'⚠ '+data.warning:'取得元: '+(data.source||'unknown'));
  }catch(err){
    const currentProvider=(document.getElementById(providerId)||{}).value;
    const currentContext=modelDiscoveryContext(provider,targets);
    if(generation!==modelDiscoveryGeneration||currentProvider!==provider||currentContext.baseUrl!==context.baseUrl||currentContext.apiKeyEnv!==context.apiKeyEnv)return;
    status.textContent='⚠ 候補を取得できません: '+err.message+'。手入力は利用できます。';
  }
}

async function loadAntigravityDiagnostics(provider){
  const generation=++antigravityDiagnosticsGeneration;
  const note=document.getElementById('provider-behavior-note');
  if(!note||provider!=='antigravity')return;
  const base=PROVIDER_NOTES.antigravity;
  note.textContent=base+' CLI 診断を取得しています…';
  try{
    const data=await api('/admin/providers/antigravity/diagnostics');
    if(generation!==antigravityDiagnosticsGeneration||!note.isConnected)return;
    const detected=data.detected_version||'未検出';
    const path=data.executable||'PATH 上にありません';
    const status=data.compatible?'利用可能':'要更新 ('+(data.error_code||'unknown')+')';
    note.textContent=base+' Server default CLI: '+detected+' / 最低: '+data.minimum_version+' / '+status+' / '+path;
  }catch(err){
    if(generation!==antigravityDiagnosticsGeneration||!note.isConnected)return;
    note.textContent=base+' CLI 診断を取得できません: '+err.message;
  }
}

function applyProviderVisibility(provider){
  updateExecutionEnvironmentFields(provider);
  const executionToggle=document.getElementById('execution-mode-toggle');
  const legacyNote=document.getElementById('execution-legacy-note');
  const nativeSection=document.getElementById('native-settings');
  if(executionToggle){
    executionToggle.classList.toggle('hidden',provider!=='claude');
    if(legacyNote)legacyNote.classList.toggle('hidden',provider==='claude');
    if(nativeSection)nativeSection.classList.toggle('hidden',provider!=='claude'||(!document.getElementById('execution-native').classList.contains('active')&&nativeOptions.enabled));
  }
  const capabilities=PROVIDER_CAPABILITIES[provider]||new Set();
  const note=document.getElementById('provider-behavior-note');
  if(note)note.textContent=PROVIDER_NOTES[provider]||'';
  loadAntigravityDiagnostics(provider);
  if(provider!=='cursor')setEffortSelectValues(COMMON_EFFORT_VALUES);
  document.querySelectorAll('[data-capability]').forEach(function(el){
    const required=el.getAttribute('data-capability').split(' ');
    const visible=required.some(function(token){return capabilities.has(token);});
    el.classList.toggle('hidden',!visible);
  });
  document.querySelectorAll('[data-provider-config]').forEach(function(el){
    el.classList.toggle('hidden',el.getAttribute('data-provider-config')!==provider);
  });
}

function setModelInputMode(mode,targets){
  targets=targets||{};
  const input=document.getElementById(targets.inputId||'f-model');
  const pick=document.getElementById(targets.pickId||'model-mode-pick');
  const manual=document.getElementById(targets.manualId||'model-mode-manual');
  const list=document.getElementById(targets.listId||'provider-model-options');
  if(!input||!pick||!manual)return;
  const usePicker=mode==='pick';
  input.placeholder=usePicker?'候補から選択、または候補を検索':'Model ID を直接入力';
  pick.classList.toggle('active',usePicker);
  manual.classList.toggle('active',!usePicker);
  if(usePicker)openModelOptions(list,input,false);else closeModelOptions(list,input);
  input.focus();
}

// ── File browser ──────────────────────────────────────
let _browserCallback=null;

function openFileBrowser(callback){
  browserMode='file';
  _browserCallback=callback;
  document.getElementById('file-browser-overlay').classList.remove('hidden');
  // デフォルトは現在の cwd フィールド値、なければ '.'（サーバー起動ディレクトリ = リポジトリ）
  const cwdVal=(document.getElementById('f-cwd')||{}).value||'.';
  navigateBrowser(cwdVal);
}
function openDirectoryBrowser(callback){
  browserMode='directory';
  _browserCallback=callback;
  document.getElementById('file-browser-overlay').classList.remove('hidden');
  const cwdVal=(document.getElementById('f-cwd')||{}).value||'~';
  navigateBrowser(cwdVal);
}
function closeBrowser(){
  document.getElementById('file-browser-overlay').classList.add('hidden');
  _browserCallback=null;
  browserCurrent=null;
}
async function navigateBrowser(path){
  const crumb=document.getElementById('browser-crumb');
  const entries=document.getElementById('browser-entries');
  crumb.textContent='読み込み中…';
  while(entries.firstChild)entries.removeChild(entries.firstChild);
  try{
    const res=await fetch('/admin/browse?path='+encodeURIComponent(path),{credentials:'same-origin'});
    if(!res.ok)throw new Error('HTTP '+res.status);
    const data=await res.json();
    browserCurrent=data.current;
    crumb.textContent=data.current;
    const selectBtn=document.getElementById('browser-select-btn');
    if(selectBtn)selectBtn.classList.toggle('hidden',browserMode!=='directory');

    if(data.parent){
      const up=document.createElement('div');up.className='browser-entry browser-up';
      const icon=document.createElement('span');icon.className='be-icon';icon.textContent='↑';
      const label=document.createElement('span');label.textContent='.. (上へ)';
      up.appendChild(icon);up.appendChild(label);
      up.addEventListener('click',function(){navigateBrowser(data.parent);});
      entries.appendChild(up);
    }

    if(!data.entries.length){
      const empty=document.createElement('div');empty.className='browser-empty';
      empty.textContent='（空のディレクトリ）';entries.appendChild(empty);
    }
    data.entries.forEach(function(e){
      const row=document.createElement('div');
      row.className='browser-entry '+(e.is_dir?'is-dir':'is-file');
      const icon=document.createElement('span');icon.className='be-icon';
      icon.textContent=e.is_dir?'📁':'📄';
      const label=document.createElement('span');label.textContent=e.name;
      row.appendChild(icon);row.appendChild(label);
      row.title=e.path;
      if(e.is_dir){
        row.addEventListener('click',function(){navigateBrowser(e.path);});
      } else if(browserMode==='file') {
        row.addEventListener('click',function(){
          if(_browserCallback)_browserCallback(e.path);
          closeBrowser();
        });
      }
      entries.appendChild(row);
    });
  } catch(err){
    const msg=document.createElement('div');msg.className='browser-empty';
    msg.textContent='エラー: '+err.message;entries.appendChild(msg);
  }
}

// modal のボタンにイベントリスナーを付ける（inline onclick は IIFE スコープ外になるため使用不可）
(function(){
  const closeBtn=document.getElementById('browser-close-btn');
  const cancelBtn=document.getElementById('browser-cancel-btn');
  const selectBtn=document.getElementById('browser-select-btn');
  if(closeBtn)closeBtn.addEventListener('click',closeBrowser);
  if(cancelBtn)cancelBtn.addEventListener('click',closeBrowser);
  if(selectBtn)selectBtn.addEventListener('click',function(){if(_browserCallback&&browserCurrent)_browserCallback(browserCurrent);closeBrowser();});
  const overlay=document.getElementById('file-browser-overlay');
  if(overlay)overlay.addEventListener('click',function(e){if(e.target===overlay)closeBrowser();});
})();

document.addEventListener('keydown',function(e){
  if(e.key==='Escape'){
    const overlay=document.getElementById('file-browser-overlay');
    if(overlay&&!overlay.classList.contains('hidden'))closeBrowser();
  }
});

function collectPreset(){
  function parseJsonField(id,fallback){
    const el=document.getElementById(id);
    if(!el)return fallback;
    const raw=(el.value||'').trim();
    if(!raw)return fallback;
    return JSON.parse(raw);
  }
  const thinkingVal=(document.getElementById('f-thinking')||{}).value||'';
  const budgetRaw=(document.getElementById('f-thinking-budget')||{}).value||'';
  const budgetParsed=budgetRaw.trim()?parseInt(budgetRaw,10):NaN;
  const effortVal=(document.getElementById('f-effort')||{}).value||'';
  // setting_sources: select 値を Python 側の型に戻す
  // "__null__" → null (既定: ["project"] へフォールバック)
  // "__empty__" → [] (隔離モード)
  // "user,project" → ["user","project"] など
  const ssRaw=(document.getElementById('f-setting-sources')||{}).value||'__null__';
  let ssVal;
  if(ssRaw==='__null__'){ssVal=null;}
  else if(ssRaw==='__empty__'){ssVal=[];}
  else{ssVal=ssRaw.split(',').map(function(s){return s.trim();}).filter(Boolean);}
  // codex.sandbox の未指定保持と model_provider の合成に既存 preset の定義 (wire_api 明示や http_headers 等、
  // API 経由でのみ設定された未知キー) を参照するため、preset 本体より先に解決しておく。
  const existing=cur&&cur.type==='model'&&cfg&&cfg.models?cfg.models[cur.id]:(cur&&cur.type==='defaults'&&cfg?cfg.defaults:(cur&&cur.type==='new'?cur.clonePreset:null));
  const nativeSection=document.getElementById('native-settings');
  const execution=((document.getElementById('f-provider')||{}).value||'claude')!=='claude'?'legacy':nativeSection?(document.getElementById('execution-native').classList.contains('active')?'native':'legacy'):(existing&&existing.execution)||'legacy';
  const native=nativeSection&&(execution==='native'||(existing&&existing.native)||nativeSection.dataset.touched==='true')?collectNativeSettings():(existing&&existing.native)||null;
  const preset={
    execution:execution,
    execution_environment:collectExecutionEnvironment(document.getElementById('f-execution-environment'),existing,selectedPresetProvider(),execution),
    native:native,
    provider:(document.getElementById('f-provider')||{}).value||'claude',
    model:document.getElementById('f-model').value.trim()||null,
    route:((document.getElementById('f-route')||{}).value||'').trim()||null,
    agent:(function(){
      const agentPlace=((document.getElementById('f-agent-place')||{}).value||'').trim();
      const agentSurface=((document.getElementById('f-agent-surface')||{}).value||'').trim();
      return agentPlace&&agentSurface?{place:agentPlace,surface:agentSurface}:null;
    })(),
    bare:!!(document.getElementById('bare-on')&&document.getElementById('bare-on').classList.contains('active')),
    codex_home:((document.getElementById('f-codex-home')||{}).value||'').trim()||null,
    cwd:document.getElementById('f-cwd').value.trim()||'~/harness-workspace',
    deny:deny.slice(),
    prompt_file_refs:collectSelectedResources('prompt-file-ref-choices'),
    skill_refs:collectSelectedResources('skill-ref-choices'),
    agent_refs:collectSelectedResources('agent-ref-choices'),
    mcp_refs:collectSelectedResources('mcp-ref-choices'),
    mcp_servers:JSON.parse(document.getElementById('f-mcp').value||'{}'),
    memory_enabled:!!(document.getElementById('mem-on')&&document.getElementById('mem-on').classList.contains('active')),
    memory_force:!!(document.getElementById('force-on')&&document.getElementById('force-on').classList.contains('active')),
    memory_source:((document.getElementById('f-memory-source')||{}).value||'').trim()||null,
    memory_channel:((document.getElementById('f-memory-channel')||{}).value||'').trim()||null,
    memory_sender:((document.getElementById('f-memory-sender')||{}).value||'').trim()||null,
    fixed_conversation_key:((document.getElementById('f-fixed-key')||{}).value||'').trim()||null,
    thinking:thinkingVal||null,
    thinking_budget_tokens:Number.isFinite(budgetParsed)?budgetParsed:null,
    effort:effortVal||null,
    allow_cwd_override:!!(document.getElementById('cwd-ov-on')&&document.getElementById('cwd-ov-on').classList.contains('active')),
    cwd_allowed_roots:(function(){
      const el=document.getElementById('f-cwd-allowed-roots');
      if(!el)return null;
      const raw=(el.value||'').trim();
      if(!raw)return null;
      // 改行で split して trim した非空文字列のみフィルタ
      const roots=raw.split('\n').map(function(s){return s.trim();}).filter(Boolean);
      return roots.length>0?roots:null;
    })(),
    setting_sources:ssVal,
    plugins:parseJsonField('f-plugins-config',[]),
    skills:parseJsonField('f-skills-config',null),
    agents:parseJsonField('f-agents-config',{}),
    codex:(function(){
      const environment=document.getElementById('f-execution-environment');
      const codexBase=collectCodexSandbox(parseJsonField('f-codex-config',{}),document.getElementById('f-codex-sandbox'),existing,selectedPresetProvider()==='codex'&&(!environment||environment.value!=='isolated'));
      // Intentional host selection upgrades only the spelling of the historical alias.
      if(environment&&environment.dataset.touched==='true'&&environment.value==='host'&&codexBase.sandbox==='full-access')codexBase.sandbox='danger-full-access';
      const mpId=((document.getElementById('f-codex-mp-id')||{}).value||'').trim();
      const mpBaseUrl=((document.getElementById('f-codex-mp-base-url')||{}).value||'').trim();
      const mpEnvKey=((document.getElementById('f-codex-mp-env-key')||{}).value||'').trim();
      if(mpBaseUrl){
        // 既存 preset が object 形式だった場合、専用欄に無い未知キーを保持しつつ id/base_url/env_key を上書きする。
        const existingMp=(existing&&existing.codex&&existing.codex.model_provider&&typeof existing.codex.model_provider==='object')?existing.codex.model_provider:{};
        const mp=Object.assign({},existingMp,{id:mpId||'custom',base_url:mpBaseUrl});
        if(mpEnvKey){mp.env_key=mpEnvKey;}else{delete mp.env_key;}
        codexBase.model_provider=mp;
      }else if(mpId){
        codexBase.model_provider=mpId;
      }else{
        delete codexBase.model_provider;
      }
      return codexBase;
    })(),
    cursor:(function(){
      const value=parseJsonField('f-cursor-config',{});
      const modelParams=collectCursorModelParams();
      if(Object.keys(modelParams).length)value.model_params=modelParams;else delete value.model_params;
      return value;
    })(),
    gemini:parseJsonField('f-gemini-config',{}),
    antigravity:parseJsonField('f-antigravity-config',{}),
  };
  // UI 未提供の advanced field も、既存 preset の編集で消さないよう保持する。
  // 専用 UI を追加するまで API 経由でのみ変更可能とし、PM の認証境界を守る。(existing は preset 定義より前で解決済み)
  if(existing){
    // tools / require_isolation を落とすと、tools: [] (ツール一切不可) が null
    // (制限なし) へ黙って緩む。route は専用の選択欄、agent は place / surface の選択欄から収集する。
    // ここに並ぶのは専用 UI が無く、既存値を残す field。tests/test_admin_ui_field_parity.py が ModelPreset の全
    // field を「収集する or ここで保持する」のどちらかに収まっているか検査する。
    ['timeout_seconds','permission_mode','required_request_headers','anthropic_base_url','anthropic_auth_token_env','anthropic_auth_token_secret','tools','require_isolation','strict_mcp_config','system_prompt_snapshot','output_schema','on','place','allow'].forEach(function(key){
      if(Object.prototype.hasOwnProperty.call(existing,key))preset[key]=existing[key];
    });
  }
  if(!preset.route)delete preset.route;
  if(!preset.agent||!preset.route)delete preset.agent;
  if(preset.route){delete preset.provider;delete preset.model;delete preset.anthropic_base_url;delete preset.anthropic_auth_token_env;delete preset.anthropic_auth_token_secret;}
  return preset;
}

async function handleSave(){
  if(!validateMcp()){showErr('mcp_servers の JSON が不正です');return;}
  let p;
  try{p=collectPreset();}
  catch(e){showErr('provider / plugins / skills 設定の JSON が不正です: '+e.message);return;}
  const sourceType=cur.type;
  const sourceId=cur.id;
  let shouldClear=false;
  try{
    if(sourceType==='defaults'){
      await api('/admin/defaults',{method:'PUT',body:JSON.stringify(p)});
      cfg.defaults=p;shouldClear=isCurrentItem(sourceType,sourceId);
    }else if(sourceType==='new'){
      const keyEl=document.getElementById('f-key');
      const key=keyEl?keyEl.value.trim():'';
      if(!key){showErr('モデルキーを入力してください');return;}
      await api('/admin/models',{method:'POST',body:JSON.stringify({model_id:key,preset:p})});
      cfg.models[key]=p;
      shouldClear=isCurrentItem(sourceType,sourceId);if(shouldClear)cur={type:'model',id:key};
    }else{
      const keyEl=document.getElementById('f-key');
      const newKey=keyEl?keyEl.value.trim():'';
      if(!newKey){showErr('モデルキーを入力してください');return;}
      if(newKey!==sourceId){
        if(cfg.models[newKey]){showErr('キー "'+newKey+'" は既に存在します');return;}
        await api('/admin/models/'+encodeURIComponent(sourceId)+'/rename',{method:'POST',body:JSON.stringify({new_name:newKey,preset:p})});
        delete cfg.models[sourceId];
        Object.keys(cfg.pools||{}).forEach(function(poolName){cfg.pools[poolName].candidates=cfg.pools[poolName].candidates.map(function(c){return c===sourceId?newKey:c;});});
        cfg.models[newKey]=p;
        shouldClear=isCurrentItem(sourceType,sourceId);if(shouldClear)cur={type:'model',id:newKey};
      }else{
        await api('/admin/models/'+encodeURIComponent(sourceId),{method:'PUT',body:JSON.stringify(p)});
        cfg.models[sourceId]=p;shouldClear=isCurrentItem(sourceType,sourceId);
      }
    }
    if(shouldClear)clearDirty();
    renderSidebar();
    if(shouldClear)writeViewUrl('replace');
  }catch(e){showErr(e.message);}
}

async function handleResourceSave(type){
  const name=(document.getElementById('resource-name')||{}).value.trim();
  if(!name){showErr(resourceLabel(type)+' name を入力してください');return;}
  // 本文 PUT が参照する path を途中で切り替えないよう、prompt 定義は保存完了後に更新する。
  if(type==='prompt_file'&&promptContentSaveInFlight){showErr('prompt の本文を保存中です。完了後に定義を保存してください');return;}
  let definition={description:((document.getElementById('resource-description')||{}).value||'').trim()};
  try{
    if(type==='skill'){
      definition.plugin=document.getElementById('resource-plugin').value.trim();
      definition.skill=document.getElementById('resource-skill').value.trim();
      // 保存は定義全体の置換。ここで送らないと既存の fallback_prompt が消える。
      definition.fallback_prompt=(document.getElementById('resource-fallback-prompt').value||'').trim()||null;
    }else if(type==='agent'){
      definition.prompt=document.getElementById('resource-agent-prompt').value;
      definition.tools=JSON.parse(document.getElementById('resource-agent-tools').value||'null');
      definition.model=document.getElementById('resource-agent-model').value;
    }else if(type==='mcp'){
      definition.server=JSON.parse(document.getElementById('resource-server').value||'{}');
    }else{
      definition.path=document.getElementById('resource-path').value.trim()||promptDefaultPath(name);
    }
  }catch(e){showErr(type==='mcp'?'MCP server の JSON が不正です: '+e.message:type==='agent'?'TOOLS の JSON が不正です: '+e.message:e.message);return;}
  const base=resourceBase(type);
  let sourceId=cur.id;
  const definitionRevision=promptDefinitionEditRevision;
  const previousPath=type==='prompt_file'&&sourceId!=='__new__'?(cfg.prompt_files[sourceId]||{}).path:null;
  let stillCurrent=false;
  try{
    const resourceConfig=RESOURCE_CONFIG[type];
    if(!cfg[resourceConfig.collection])cfg[resourceConfig.collection]={};
    const resources=cfg[resourceConfig.collection];
    if(sourceId==='__new__'){
      await api(base+'/'+encodeURIComponent(name),{method:'POST',body:JSON.stringify(definition)});
      resources[name]=definition;stillCurrent=isCurrentItem(type,sourceId);if(stillCurrent)cur={type:type,id:name};
    }else{
      if(resourceConfig.refsField&&name!==sourceId){
        const oldName=sourceId;
        await api(base+'/'+encodeURIComponent(oldName)+'/rename',{method:'POST',body:JSON.stringify(Object.assign({new_name:name},definition))});
        resources[name]=definition;delete resources[oldName];
        replaceResourceRefs(type,oldName,name);
        sourceId=name;stillCurrent=isCurrentItem(type,oldName);if(stillCurrent){cur={type:type,id:name};renderSidebar();}
      }else{
        await api(base+'/'+encodeURIComponent(sourceId),{method:'PUT',body:JSON.stringify(definition)});
        resources[sourceId]=definition;stillCurrent=isCurrentItem(type,sourceId);
      }
    }
    if(stillCurrent&&type==='prompt_file'&&definitionRevision===promptDefinitionEditRevision){
      clearPromptDefinitionDirty();
      // 旧 path の未編集本文を、新 path へ誤って保存しないよう再読込する。
      if(previousPath!==null&&previousPath!==definition.path&&!promptContentDirty){
        const content=document.getElementById('resource-content');if(content){content.value='';autoResizeTextarea(content);}
        promptContentStale=true;
        loadPromptContent(sourceId);
      }
    }else if(stillCurrent&&type!=='prompt_file')clearDirty();renderSidebar();
    if(stillCurrent)writeViewUrl('replace');
  }catch(e){showErr(e.message);}
}

async function handlePromptContentSave(){
  if(!cur||cur.type!=='prompt_file'||cur.id==='__new__'){showErr('先に prompt file の定義を保存してください');return;}
  // path の未保存変更がある間は、本文を旧 path へ書き込まない。
  if(promptDefinitionDirty){showErr('path を変更した場合は、先に prompt file の定義を保存してください');return;}
  if(promptContentStale){showErr('prompt の本文を読み込み中です。読み込み完了後に保存してください');return;}
  // writable は content 読み込みで確定するため、stale 判定より後でないと読み込み中に誤メッセージになる。
  if(!promptContentWritable){showErr('外部 path の本文は閲覧のみです');return;}
  // 同じ本文 file への PUT が到着順で逆転しないよう、保存は 1 件ずつにする。
  if(promptContentSaveInFlight){showErr('prompt の本文を保存中です。完了後にもう一度保存してください');return;}
  const name=cur.id;
  const requestToken=++promptContentSaveRequestToken;
  const contentRevision=promptContentEditRevision;
  const definitionRevision=promptDefinitionEditRevision;
  promptContentSaveInFlight=true;
  try{
    await api('/admin/prompt-files/'+encodeURIComponent(name)+'/content',{method:'PUT',body:JSON.stringify({content:document.getElementById('resource-content').value})});
    if(!cur||cur.type!=='prompt_file'||cur.id!==name||requestToken!==promptContentSaveRequestToken||contentRevision!==promptContentEditRevision||definitionRevision!==promptDefinitionEditRevision)return;
    const status=document.getElementById('prompt-content-status');if(status)status.textContent='本文を保存しました。';
    clearPromptContentDirty();
  }catch(e){
    if(!cur||cur.type!=='prompt_file'||cur.id!==name||requestToken!==promptContentSaveRequestToken||contentRevision!==promptContentEditRevision||definitionRevision!==promptDefinitionEditRevision)return;
    const status=document.getElementById('prompt-content-status');if(status)status.textContent='本文保存を backend が拒否しました: '+e.message;showErr(e.message);
  }finally{
    promptContentSaveInFlight=false;
  }
}

async function handleResourceDelete(type){
  if(!confirm('"'+cur.id+'" を削除しますか？'))return;
  const sourceId=cur.id;
  try{
    await api(resourceBase(type)+'/'+encodeURIComponent(sourceId),{method:'DELETE'});
    const resources=cfg[RESOURCE_CONFIG[type].collection];delete resources[sourceId];
    if(isCurrentItem(type,sourceId)){clearDirty();selectItem('defaults','defaults','replace');}
    renderSidebar();
  }catch(e){showErr(e.message);}
}

async function handleDelete(){
  if(!confirm('"'+cur.id+'" を削除しますか？'))return;
  const sourceId=cur.id;
  try{
    await api('/admin/models/'+encodeURIComponent(sourceId),{method:'DELETE'});
    delete cfg.models[sourceId];
    if(!isCurrentItem('model',sourceId)){renderSidebar();return;}
    clearDirty();
    selectItem('defaults','defaults','replace');
    renderSidebar();
  }catch(e){showErr(e.message);}
}

function handleCancel(){
  clearDirty();
  if(cur&&cur.type!=='new'&&cur.id!=='__new__'){
    selectItem(cur.type,cur.id,'none');
  }else{
    selectItem('defaults','defaults','replace');
  }
}

async function handleReload(){
  if(!confirmDiscardChanges())return;
  invalidateMcpProbe(false);
  try{
    await api('/admin/reload',{method:'POST'});
    document.getElementById('last-reload').textContent='\u25CF 最終 reload: '+new Date().toLocaleString('ja-JP');
    await loadConfig();
    if(cur&&cur.type!=='new'&&cur.id!=='__new__')selectItem(cur.type,cur.id,'none');
    clearDirty();
  }catch(e){showErr(e.message);}
}

document.getElementById('reload-btn').addEventListener('click',handleReload);
document.getElementById('item-defaults').addEventListener('click',function(){
  if(!confirmDiscardChanges())return;
  stopObsPoll();selectItem('defaults','defaults');
});
document.getElementById('item-api-keys').addEventListener('click',function(){
  if(confirmDiscardChanges())selectItem('api-keys','api-keys');
});
document.getElementById('item-settings').addEventListener('click',function(){
  if(!confirmDiscardChanges())return;
  stopObsPoll();selectItem('settings','settings');
});
// セクションヘッダー: クリック / Enter / Space で開閉トグル。
// 「＋」は stopPropagation して既存の新規作成ハンドラを呼び、かつ対象セクションを展開する
// (新規作成フォームを開いた文脈でそのセクションが見えている方が自然なため)。
SIDEBAR_SECTIONS.forEach(function(section){
  const header=document.getElementById(section.headerId);
  if(header){
    header.addEventListener('click',function(){toggleSidebarSection(section.key);});
    header.addEventListener('keydown',function(e){
      // 「＋」ボタンからのバブリングを除外 (preventDefault するとボタンの Space 発火が潰れる)
      if(e.target!==header)return;
      if(e.key==='Enter'){toggleSidebarSection(section.key);}
      else if(e.key===' '||e.key==='Spacebar'){e.preventDefault();toggleSidebarSection(section.key);}
    });
  }
  const addBtn=document.getElementById(section.addBtnId);
  if(addBtn)addBtn.addEventListener('click',function(e){e.stopPropagation();expandSidebarSection(section.key);section.onAdd();});
});
applySidebarCollapseState();

// ── Observability handlers (textContent + createElement only) ──
let obsPollHandle=null;
let interactionEventSource=null;
let activeInteractionId=null;

function fmtTime(iso){
  if(!iso)return '';
  const d=new Date(iso);
  const now=new Date();
  const diffSec=(now-d)/1000;
  if(diffSec<60)return Math.floor(diffSec)+'s ago';
  if(diffSec<3600)return Math.floor(diffSec/60)+'m ago';
  if(diffSec<86400)return Math.floor(diffSec/3600)+'h ago';
  return d.toLocaleString('ja-JP');
}
function fmtElapsed(ms){
  const sec=Math.max(0,Math.floor(ms/1000));
  if(sec<60)return sec+'s';
  if(sec<3600)return Math.floor(sec/60)+'m '+(sec%60)+'s';
  return Math.floor(sec/3600)+'h '+Math.floor((sec%3600)/60)+'m';
}
function fmtOutputThroughput(item){
  if(item.output_tokens_per_second==null)return '—';
  const rate=Number(item.output_tokens_per_second);
  if(!Number.isFinite(rate))return '—';
  const prefix=item.tokens_source==='estimated'?'~':'';
  return prefix+rate.toFixed(1)+' tok/s';
}
function statusClass(s){
  if(s==='completed')return 'obs-status-ok';
  if(s==='failed')return 'obs-status-fail';
  return 'obs-status-running';
}
function statusGlyph(s){
  if(s==='completed')return '✓';
  if(s==='failed')return '✗';
  return '●';
}

function clearActive(){
  ['item-defaults','obs-recent','obs-sessions','obs-stats'].forEach(function(id){
    const el=document.getElementById(id);
    if(el)el.classList.remove('active');
  });
  Array.from(document.querySelectorAll('#models-list .sidebar-item')).forEach(function(el){
    el.classList.remove('active');
  });
}

function stopObsPoll(){
  if(obsPollHandle){clearInterval(obsPollHandle);obsPollHandle=null;}
}
function stopInteractionEvents(){
  if(interactionEventSource){interactionEventSource.close();interactionEventSource=null;}
}

function makeHeaderRow(labels){
  const tr=document.createElement('tr');
  labels.forEach(function(text){
    const th=document.createElement('th');
    th.textContent=text;
    tr.appendChild(th);
  });
  return tr;
}

async function loadInteractions(){
  const url='/admin/interactions?limit=50';
  try{
    const data=await api(url);
    if(cur&&cur.type==='obs'&&cur.id==='recent')renderInteractions(data.items||[]);
  }catch(e){showErr(e.message);}
}

function renderInteractions(items){
  const panel=document.getElementById('panel');
  while(panel.firstChild)panel.removeChild(panel.firstChild);

  const header=document.createElement('div');
  header.className='panel-header';
  const title=document.createElement('div');
  title.className='panel-title';title.textContent='Recent Requests';
  header.appendChild(title);
  panel.appendChild(header);

  const tbl=document.createElement('table');
  tbl.className='obs-table';

  const thead=document.createElement('thead');
  thead.appendChild(makeHeaderRow(['Time','Source','Model','Status','Prompt','Activity','Tokens','E2E tok/s','Duration']));
  tbl.appendChild(thead);

  const body=document.createElement('tbody');
  items.forEach(function(it){
    const tr=document.createElement('tr');
    tr.addEventListener('click',function(){selectInteractionDetail(it.id);});

    const tdTime=document.createElement('td');tdTime.textContent=fmtTime(it.received_at);
    tdTime.title=it.received_at||'';tr.appendChild(tdTime);

    const tdSrc=document.createElement('td');
    if(it.source){
      const badge=document.createElement('span');badge.className='obs-source-badge';
      badge.textContent=it.source;tdSrc.appendChild(badge);
    }
    tr.appendChild(tdSrc);

    const tdModel=document.createElement('td');tdModel.className='obs-cell-mono';
    tdModel.textContent=it.model||'';tr.appendChild(tdModel);

    const tdStatus=document.createElement('td');
    tdStatus.className=statusClass(it.status);tdStatus.textContent=statusGlyph(it.status);
    tdStatus.title=it.status||'';tr.appendChild(tdStatus);

    const tdPrompt=document.createElement('td');
    tdPrompt.textContent=(it.prompt_preview||'').slice(0,80);tr.appendChild(tdPrompt);

    const tdActivity=document.createElement('td');
    if(it.status==='in_progress'){
      const activity=[
        (it.event_count||0)+' events',
        it.latest_tool_name?it.latest_tool_name+': '+(it.latest_summary||''):(it.latest_summary||'')
      ].filter(Boolean);
      tdActivity.textContent=activity.join(' · ');
    }
    tr.appendChild(tdActivity);

    const tdTok=document.createElement('td');tdTok.className='obs-cell-mono';
    const inT=it.tokens_in==null?'?':it.tokens_in;
    const outT=it.tokens_out==null?'?':it.tokens_out;
    const prefix=it.tokens_source==='estimated'?'~':'';
    tdTok.textContent=prefix+inT+'/'+outT;tr.appendChild(tdTok);

    const tdRate=document.createElement('td');tdRate.className='obs-cell-mono';
    tdRate.textContent=fmtOutputThroughput(it);
    tdRate.title=it.output_tokens_per_second==null
      ?'完了済みで token と duration がある場合に表示'
      :'E2E output throughput (tool 実行を含む)';
    tr.appendChild(tdRate);

    const tdDur=document.createElement('td');tdDur.className='obs-cell-mono';
    tdDur.textContent=it.status==='in_progress'
      ?fmtElapsed(Date.now()-new Date(it.received_at).getTime())
      :(it.duration_ms==null?'':fmtElapsed(it.duration_ms));
    tr.appendChild(tdDur);

    body.appendChild(tr);
  });
  tbl.appendChild(body);
  panel.appendChild(tbl);

}

function makeDetailSection(label,content){
  const sec=document.createElement('div');sec.className='obs-detail-section';
  const lbl=document.createElement('div');lbl.className='obs-detail-label';lbl.textContent=label;
  const c=document.createElement('div');c.className='obs-detail-content';c.textContent=content||'';
  sec.appendChild(lbl);sec.appendChild(c);return sec;
}

async function selectInteractionDetail(id,historyMode){
  stopInteractionEvents();
  activeInteractionId=id;
  writeViewUrl(historyMode||'push');
  try{
    const results=await Promise.all([
      api('/admin/interactions/'+encodeURIComponent(id)),
      api('/admin/interactions/'+encodeURIComponent(id)+'/events')
    ]);
    const it=results[0];
    if(activeInteractionId!==id)return;
    const initialEvents=results[1].items||[];
    const body=document.getElementById('obs-drawer-body');
    const titleEl=document.getElementById('obs-drawer-title');
    if(!body||!titleEl)return;
    titleEl.textContent=it.request_id||id;
    while(body.firstChild)body.removeChild(body.firstChild);

    const pane=document.createElement('div');
    pane.appendChild(makeDetailSection('PROMPT',it.prompt));
    const statusSection=makeDetailSection('STATUS',it.status);
    const responseSection=makeDetailSection('RESPONSE',it.response||'(no response)');
    const statusContent=statusSection.querySelector('.obs-detail-content');
    const responseContent=responseSection.querySelector('.obs-detail-content');
    pane.appendChild(statusSection);
    pane.appendChild(responseSection);
    if(it.error_message)pane.appendChild(makeDetailSection('ERROR',it.error_message));
    function formatMeta(detail){
      let stored=detail.metadata||{};
      if(typeof stored==='string'){
        try{stored=JSON.parse(stored);}catch(e){stored={};}
      }
      return 'request_id: '+detail.request_id+'\n'+
        'source: '+(detail.source||'')+'\n'+
        'provider: '+(detail.provider||'')+'\n'+
        (stored.principal?'principal: '+stored.principal+'\n':'')+
        (stored.cost_usd!=null?'cost_usd: '+stored.cost_usd+'\n':'')+
        'session_event: '+(detail.session_event||'')+'\n'+
        'streamed: '+detail.streamed+'\n'+
        'received_at: '+detail.received_at+'\n'+
        'completed_at: '+(detail.completed_at||'')+'\n'+
        'duration_ms: '+(detail.duration_ms==null?'':detail.duration_ms)+'\n'+
        'tokens: '+(detail.tokens_source==='estimated'?'~':'')+
          (detail.tokens_in==null?'?':detail.tokens_in)+' in / '+
          (detail.tokens_out==null?'?':detail.tokens_out)+' out\n'+
        'E2E tok/s: '+fmtOutputThroughput(detail);
    }
    const metaSection=makeDetailSection('META',formatMeta(it));
    const metaContent=metaSection.querySelector('.obs-detail-content');
    pane.appendChild(metaSection);
    const timelineSection=document.createElement('div');
    timelineSection.className='obs-detail-section';
    const timelineLabel=document.createElement('div');
    timelineLabel.className='obs-detail-label';timelineLabel.textContent='TIMELINE';
    const timeline=document.createElement('div');timeline.className='obs-timeline';
    timelineSection.appendChild(timelineLabel);timelineSection.appendChild(timeline);
    pane.appendChild(timelineSection);

    const seen=new Set();
    let lastSeq=-1;
    let runningIndicator=null;
    let detailFinalized=false;
    function isNearTimelineEnd(){
      return timeline.scrollHeight-timeline.scrollTop-timeline.clientHeight<=40;
    }
    function followTimeline(){
      timeline.scrollTop=timeline.scrollHeight;
    }
    function markExpandable(summary){
      requestAnimationFrame(function(){
        if(summary.scrollHeight>summary.clientHeight+1){
          summary.classList.add('is-expandable');
        }
      });
    }
    function appendEvent(ev){
      if(seen.has(ev.seq))return;
      const shouldFollow=isNearTimelineEnd();
      seen.add(ev.seq);lastSeq=Math.max(lastSeq,ev.seq);
      const row=document.createElement('div');
      row.className='obs-event-row'+
        (ev.kind==='tool_result'?' is-result':'')+
        (ev.kind==='error'?' is-error':'');
      const time=document.createElement('div');time.className='obs-event-time';
      time.textContent=ev.ts?new Date(ev.ts).toLocaleTimeString('ja-JP'):'';
      const icon=document.createElement('div');icon.className='obs-event-icon';
      icon.textContent=ev.kind==='tool_use'?'▶':ev.kind==='tool_result'?'✓':ev.kind==='error'?'✗':'•';
      const tool=document.createElement('div');tool.className='obs-event-tool';
      tool.textContent=ev.tool_name||ev.kind;
      const summary=document.createElement('div');summary.className='obs-event-summary';
      summary.textContent=ev.summary||'';summary.title=ev.summary||'';
      summary.addEventListener('click',function(){
        if(!summary.classList.contains('is-expandable'))return;
        summary.classList.toggle('is-expanded');
      });
      row.appendChild(time);row.appendChild(icon);row.appendChild(tool);row.appendChild(summary);
      timeline.insertBefore(row,runningIndicator);
      markExpandable(summary);
      if(shouldFollow)followTimeline();
    }
    function addRunningIndicator(){
      runningIndicator=document.createElement('div');
      runningIndicator.className='obs-event-running';
      const dot=document.createElement('span');dot.className='obs-event-running-dot';
      dot.textContent='●';
      runningIndicator.appendChild(dot);
      runningIndicator.appendChild(document.createTextNode(' 実行中…'));
      timeline.appendChild(runningIndicator);
    }
    function removeRunningIndicator(){
      if(runningIndicator&&runningIndicator.parentNode){
        runningIndicator.parentNode.removeChild(runningIndicator);
      }
      runningIndicator=null;
    }
    async function finalizeDetail(){
      if(detailFinalized||activeInteractionId!==id)return;
      try{
        const finalDetail=await api('/admin/interactions/'+id);
        if(activeInteractionId!==id)return;
        if(finalDetail.status==='in_progress'){
          subscribeInteractionEvents();
          return;
        }
        detailFinalized=true;
        stopInteractionEvents();
        statusContent.textContent=finalDetail.status||'';
        responseContent.textContent=finalDetail.response||'(no response)';
        metaContent.textContent=formatMeta(finalDetail);
        removeRunningIndicator();
        if(document.getElementById('obs-recent').classList.contains('active')){
          await loadInteractions();
        }
      }catch(e){showErr(e.message);}
    }
    function subscribeInteractionEvents(){
      if(detailFinalized||activeInteractionId!==id)return;
      stopInteractionEvents();
      const source=new EventSource(
        '/admin/interactions/'+id+'/events/stream?after_seq='+lastSeq
      );
      interactionEventSource=source;
      source.addEventListener('activity',function(event){
        appendEvent(JSON.parse(event.data));
      });
      source.onerror=function(){
        source.close();
        if(interactionEventSource===source)interactionEventSource=null;
        finalizeDetail();
      };
    }
    initialEvents.forEach(appendEvent);
    if(it.status==='in_progress')addRunningIndicator();
    body.appendChild(pane);
    requestAnimationFrame(followTimeline);

    document.getElementById('obs-drawer-overlay').classList.add('open');
    document.getElementById('obs-drawer').classList.add('open');
    if(it.status==='in_progress'){
      subscribeInteractionEvents();
    }
  }catch(e){
    if(activeInteractionId===id){
      if(e.status===404)selectItem('defaults','defaults','replace');
      else{closeDrawer(false);writeViewUrl('replace');}
    }
    showErr(e.message);
  }
}

function closeDrawer(updateUrl){
  const wasOpen=!!activeInteractionId;
  stopInteractionEvents();
  activeInteractionId=null;
  document.getElementById('obs-drawer-overlay').classList.remove('open');
  document.getElementById('obs-drawer').classList.remove('open');
  if(updateUrl!==false&&wasOpen)writeViewUrl('push');
}

async function loadSessions(){
  try{
    const data=await api('/admin/sessions?limit=50');
    if(cur&&cur.type==='obs'&&cur.id==='sessions'&&!sessionViewState)renderSessions(data.items||[]);
  }catch(e){showErr(e.message);}
}

function renderSessions(items){
  const panel=document.getElementById('panel');
  while(panel.firstChild)panel.removeChild(panel.firstChild);

  const header=document.createElement('div');
  header.className='panel-header';
  const title=document.createElement('div');
  title.className='panel-title';title.textContent='Sessions';
  header.appendChild(title);panel.appendChild(header);

  const tbl=document.createElement('table');
  tbl.className='obs-table';

  const thead=document.createElement('thead');
  thead.appendChild(makeHeaderRow(['Conversation Key','Session ID','Model','Sources','Last seen','Turns','Tokens','']));
  tbl.appendChild(thead);

  const body=document.createElement('tbody');
  items.forEach(function(s){
    const tr=document.createElement('tr');
    tr.addEventListener('click',function(){openSessionView(s.conversation_key,s.runtime_session_id||null,s.provider||null);});

    const tdKey=document.createElement('td');tdKey.className='obs-cell-mono';
    tdKey.textContent=s.conversation_key||'';tr.appendChild(tdKey);

    const tdSid=document.createElement('td');tdSid.className='obs-cell-mono';
    tdSid.style.color='#888';tdSid.style.fontSize='11px';
    tdSid.textContent=s.runtime_session_id?(s.runtime_session_id.slice(0,12)+'…'):'—';
    tdSid.title=s.runtime_session_id||'(legacy / unknown)';
    tr.appendChild(tdSid);

    const tdModel=document.createElement('td');tdModel.className='obs-cell-mono';
    tdModel.textContent=s.model||'';tr.appendChild(tdModel);

    const tdSrc=document.createElement('td');
    (s.sources||[]).forEach(function(src){
      const b=document.createElement('span');b.className='obs-source-badge';
      b.textContent=src;b.style.marginRight='4px';tdSrc.appendChild(b);
    });
    tr.appendChild(tdSrc);

    const tdLast=document.createElement('td');
    tdLast.textContent=fmtTime(s.last_seen_at);tdLast.title=s.last_seen_at||'';
    tr.appendChild(tdLast);

    const tdTurns=document.createElement('td');tdTurns.className='obs-cell-mono';
    tdTurns.textContent=s.turn_count;tr.appendChild(tdTurns);

    const tdTok=document.createElement('td');tdTok.className='obs-cell-mono';
    tdTok.textContent=(s.total_tokens_in||0)+'/'+(s.total_tokens_out||0);tr.appendChild(tdTok);

    // アクションボタン群 (行クリックの伝播を止める)
    const tdAct=document.createElement('td');tdAct.style.textAlign='right';tdAct.style.whiteSpace='nowrap';

    // リセット: active セッションのみ表示。harness.sessions 行削除 + client 切断、interactions は保全
    if(s.is_active){
      const resetBtn=document.createElement('button');
      resetBtn.className='btn btn-cancel';resetBtn.textContent='リセット';
      resetBtn.style.marginRight='6px';
      resetBtn.title='SDK セッションを切って次回チャットから新規開始 (履歴は保持)';
      resetBtn.addEventListener('click',function(ev){
        ev.stopPropagation();
        handleResetSession(s.conversation_key);
      });
      tdAct.appendChild(resetBtn);
    }

    // 削除: 全行に表示。soft-delete (admin 非表示) + active なら SDK client も切断
    const delBtn=document.createElement('button');
    delBtn.className='btn btn-delete';delBtn.textContent='削除';
    delBtn.title='このセッションを admin 表示から非表示にします (audit log は保全)';
    delBtn.addEventListener('click',function(ev){
      ev.stopPropagation();
      handleDeleteSession(s.conversation_key,s.runtime_session_id||null,s.provider||null);
    });
    tdAct.appendChild(delBtn);tr.appendChild(tdAct);

    // active 行は視覚的に強調 (淡いハイライト)
    if(s.is_active){
      tr.style.background='rgba(46,160,67,0.08)';
    }

    body.appendChild(tr);
  });
  tbl.appendChild(body);
  panel.appendChild(tbl);
}

async function handleResetSession(key){
  if(!confirm('セッションをリセットしますか？\n\nconversation_key: '+key+'\n\n次回のチャットから新しい SDK セッションが開始されます。\n会話履歴 (interactions) は admin 上に残ります。'))return;
  try{
    const r=await api('/admin/sessions/clear',{method:'POST',body:JSON.stringify({conversation_key:key})});
    const memo=[];
    if(r.memory_cleared)memo.push('メモリクライアント切断');
    if(r.db_deleted)memo.push('DB 行削除');
    if(r.disconnect_error)memo.push('disconnect 警告: '+r.disconnect_error);
    if(memo.length===0)memo.push('対象セッションは存在しませんでした');
    showErr('✓ '+key+' をリセット ('+memo.join(' / ')+')');
    await loadSessions();
  }catch(e){showErr(e.message);}
}

async function handleDeleteSession(key,sessionId,provider){
  const sidLabel=sessionId?sessionId.slice(0,12)+'…':'(legacy)';
  if(!confirm('セッションを削除しますか？\n\nconversation_key: '+key+'\nsession_id: '+sidLabel+'\n\n会話ログは soft-delete (admin 表示から除外) で保全されます。\nこのセッションが現在 active な場合、SDK クライアントも切断されます。'))return;
  try{
    const r=await api('/admin/sessions/delete',{method:'POST',body:JSON.stringify({
      conversation_key:key,
      runtime_session_id:sessionId,
      provider:provider
    })});
    const memo=[];
    memo.push(r.interactions_marked_deleted+' 行を soft-delete');
    if(r.active_session_cleared)memo.push('active session 切断');
    if(r.disconnect_error)memo.push('disconnect 警告: '+r.disconnect_error);
    showErr('✓ '+key+' / '+sidLabel+' ('+memo.join(' / ')+')');
    await loadSessions();
  }catch(e){showErr(e.message);}
}

async function openSessionView(key,sessionId,provider,historyMode){
  invalidateMcpProbe(true);
  const generation=++navigationGeneration;
  stopObsPoll();
  try{
    let url='/admin/sessions/'+encodeURIComponent(key);
    if(sessionId)url+='?runtime_session_id='+encodeURIComponent(sessionId);
    if(provider)url+=(sessionId?'&':'?')+'provider='+encodeURIComponent(provider);
    const data=await api(url);
    if(generation!==navigationGeneration)return;
    closeDrawer(false);cur={type:'obs',id:'sessions'};
    sessionViewState={id:key,session:sessionId||'',provider:provider||''};
    renderSidebar();writeViewUrl(historyMode||'push');
    const panel=document.getElementById('panel');
    while(panel.firstChild)panel.removeChild(panel.firstChild);

    const header=document.createElement('div');
    header.className='panel-header';
    const title=document.createElement('div');
    title.className='panel-title';
    title.textContent='Conversation: '+key+(sessionId?' ['+sessionId.slice(0,12)+'…]':'');
    header.appendChild(title);

    const back=document.createElement('button');
    back.className='btn btn-cancel';back.textContent='← Sessions';
    back.addEventListener('click',function(){showObs('sessions');});
    header.appendChild(back);panel.appendChild(header);

    (data.turns||[]).forEach(function(t){
      const userBlk=document.createElement('div');userBlk.className='obs-detail-pane';
      const userLbl=document.createElement('div');userLbl.className='obs-detail-label';
      userLbl.textContent='USER ('+t.received_at+')';
      const userBody=document.createElement('div');userBody.className='obs-detail-content';
      userBody.textContent=t.prompt||'';
      userBlk.appendChild(userLbl);userBlk.appendChild(userBody);
      panel.appendChild(userBlk);

      const asstBlk=document.createElement('div');asstBlk.className='obs-detail-pane';
      const asstLbl=document.createElement('div');asstLbl.className='obs-detail-label';
      const dur=t.duration_ms?(', '+(t.duration_ms/1000).toFixed(1)+'s'):'';
      asstLbl.textContent='ASSISTANT ('+(t.completed_at||'')+dur+')';
      const asstBody=document.createElement('div');asstBody.className='obs-detail-content';
      asstBody.textContent=t.response||(t.error_message?('[error: '+t.error_message+']'):'(no response)');
      asstBlk.appendChild(asstLbl);asstBlk.appendChild(asstBody);

      const meta=document.createElement('div');meta.className='obs-detail-label';
      meta.style.marginTop='6px';
      const inT=t.tokens_in==null?'?':t.tokens_in;
      const outT=t.tokens_out==null?'?':t.tokens_out;
      const prefix=t.tokens_source==='estimated'?'~':'';
      const throughput=fmtOutputThroughput(t);
      meta.textContent='tokens: '+prefix+inT+' in / '+prefix+outT+' out'+
        ', E2E: '+throughput+', session_event: '+(t.session_event||'');
      asstBlk.appendChild(meta);

      panel.appendChild(asstBlk);
    });
  }catch(e){if(generation===navigationGeneration){showErr(e.message);selectItem('defaults','defaults','replace');}}
}

function showObs(view,historyMode){
  invalidateMcpProbe(true);
  navigationGeneration++;
  stopObsPoll();
  closeDrawer(false);sessionViewState=null;
  cur={type:'obs',id:view};renderSidebar();writeViewUrl(historyMode||'push');
  if(view==='sessions'){loadSessions();obsPollHandle=setInterval(loadSessions,5000);}
  else if(view==='stats'){loadStats();obsPollHandle=setInterval(loadStats,10000);}
  else{loadInteractions();obsPollHandle=setInterval(loadInteractions,5000);}
}
document.getElementById('obs-sessions').addEventListener('click',function(){if(confirmDiscardChanges())showObs('sessions');});

async function loadStats(){
  try{
    const s=await api('/admin/stats');
    if(cur&&cur.type==='obs'&&cur.id==='stats')renderStats(s);
  }catch(e){showErr(e.message);}
}

function renderStats(s){
  const panel=document.getElementById('panel');
  while(panel.firstChild)panel.removeChild(panel.firstChild);

  const header=document.createElement('div');
  header.className='panel-header';
  const title=document.createElement('div');
  title.className='panel-title';title.textContent='Stats';
  header.appendChild(title);panel.appendChild(header);

  const grid=document.createElement('div');
  grid.style.cssText='display:grid;grid-template-columns:1fr 1fr 1fr;gap:12px';

  function card(label,bucket){
    const c=document.createElement('div');c.className='field-block full';
    const lbl=document.createElement('div');lbl.className='field-label';lbl.textContent=label;
    c.appendChild(lbl);
    const lines=[
      bucket.total_requests+' requests',
      '✓ '+bucket.successful+' / ✗ '+bucket.failed,
      bucket.total_tokens_in+' → '+bucket.total_tokens_out+' tokens',
      'avg '+(bucket.avg_duration_ms/1000).toFixed(1)+'s',
    ];
    lines.forEach(function(t){
      const row=document.createElement('div');
      row.style.cssText='font-family:Fira Code,monospace;font-size:13px;color:var(--text-hi);margin:3px 0';
      row.textContent=t;c.appendChild(row);
    });
    return c;
  }

  function breakdown(label,obj){
    const c=document.createElement('div');c.className='field-block full';
    const lbl=document.createElement('div');lbl.className='field-label';lbl.textContent=label;
    c.appendChild(lbl);
    const total=Object.values(obj||{}).reduce(function(a,b){return a+b;},0)||1;
    Object.keys(obj||{}).forEach(function(k){
      const pct=Math.round(100*obj[k]/total);
      const row=document.createElement('div');
      row.style.cssText='font-family:Fira Code,monospace;font-size:13px;color:var(--text-hi);margin:3px 0';
      row.textContent=k+': '+pct+'% ('+obj[k]+')';c.appendChild(row);
    });
    return c;
  }

  grid.appendChild(card('PAST 24H',s.past_24h));
  grid.appendChild(card('PAST 7D',s.past_7d));
  grid.appendChild(breakdown('SOURCE (24H)',s.past_24h.by_source));
  panel.appendChild(grid);
}

document.getElementById('obs-stats').addEventListener('click',function(){if(confirmDiscardChanges())showObs('stats');});

document.getElementById('obs-drawer-close').addEventListener('click',closeDrawer);
document.getElementById('obs-drawer-overlay').addEventListener('click',closeDrawer);

document.getElementById('obs-recent').addEventListener('click',function(){if(confirmDiscardChanges())showObs('recent');});

// ── Route / Pool alias / Risk 承諾の編集 ─────────────────────────────────
// 接続先 (driver / model / endpoint / credential) を書く場所は route だけ。
// credential は env:NAME か credential 名で、秘密の値そのものは書かない。
function driverCatalog(){return (cfg&&cfg.catalog&&cfg.catalog.drivers)||{};}
function decorateRouteSidebar(){
  const list=document.getElementById('runtime-models-list');if(!list)return;
  Array.prototype.forEach.call(list.children,function(el){
    const sanction=(cfg.route_sanctions||{})[el.textContent];if(!sanction)return;
    if(sanction.ack_stale||sanction.sanction==='needs_ack'||sanction.sanction==='acknowledged'){
      const badge=document.createElement('span');badge.className='agent-mode-badge';
      badge.textContent=sanction.ack_stale?'stale':sanction.sanction;el.appendChild(badge);
    }
  });
}
function agentPlaceChoices(driver){
  const entry=driverCatalog()[driver];return entry?Object.keys(entry.places):[];
}
function agentSurfaceChoices(driver,place){
  const entry=driverCatalog()[driver];return entry&&entry.places[place]?entry.places[place]:[];
}
// select を values で作り直す。current が values に無ければ「未対応の既存値」として残し、黙って書き換えない。
function fillSelect(select,values,current,blankLabel){
  select.textContent='';
  if(blankLabel!==undefined){const blank=document.createElement('option');blank.value='';blank.textContent=blankLabel;select.appendChild(blank);}
  values.forEach(function(value){const option=document.createElement('option');option.value=value;option.textContent=value;select.appendChild(option);});
  if(current&&!values.includes(current)){const option=document.createElement('option');option.value=current;option.textContent='未対応の既存値: '+current;select.appendChild(option);}
  select.value=current||(blankLabel!==undefined?'':(values[0]||''));
}
function renderAgentBinding(p,routeSelect){
  const block=mkBlock(true);block.appendChild(mkLabel('AGENT (place / surface)'));
  const row=document.createElement('div');row.className='field-inline';
  const place=document.createElement('select');place.className='field-input';place.id='f-agent-place';
  const surface=document.createElement('select');surface.className='field-input';surface.id='f-agent-surface';
  row.appendChild(place);row.appendChild(surface);block.appendChild(row);
  block.appendChild(mkHelp('Agent として公開する場所と surface の上限です。選べるのは route の driver が受け付ける組み合わせだけです。「公開しない」は chat 専用の alias です。'));
  function driver(){const route=((cfg&&cfg.routes)||{})[routeSelect.value];return route?route.driver:'';}
  function fillSurface(current){
    fillSelect(surface,place.value?agentSurfaceChoices(driver(),place.value):[],place.value?current:'');
    surface.disabled=!place.value;
  }
  fillSelect(place,agentPlaceChoices(driver()),(p.agent&&p.agent.place)||'','公開しない (chat 専用)');
  fillSurface((p.agent&&p.agent.surface)||'');
  place.addEventListener('change',function(){fillSurface('');markDirty();});
  surface.addEventListener('change',markDirty);
  routeSelect.addEventListener('change',function(){
    fillSelect(place,agentPlaceChoices(driver()),place.value,'公開しない (chat 専用)');
    fillSurface(surface.value);
  });
  return block;
}
const SECRET_LIKE=/^(sk-|sk_|ghp_|gho_|github_pat_|xox[abpr]-|AIza|eyJ|Bearer\s)/i;
function credentialError(value){
  if(!value)return 'credential を入力してください';
  if(SECRET_LIKE.test(value))return 'credential に秘密の値は書けません。env:NAME か credential 名を指定してください';
  if(value.startsWith('env:'))return /^env:[A-Za-z_][A-Za-z0-9_]*$/.test(value)?'':'env: の後は環境変数名です';
  return /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(value)?'':'credential 名は英数字と . _ - だけです (秘密の値は書かないでください)';
}

function handleNewRoute(historyMode){
  if(!confirmDiscardChanges())return;
  navigationGeneration++;
  cur={type:'route',id:'__new__'};
  const drivers=Object.keys(driverCatalog());
  renderRouteForm('',{driver:drivers[0]||'claude.agent-sdk',model:'',credential:'env:'},true);
  renderSidebar();
  writeViewUrl(historyMode||'push');
}

function renderRouteForm(id,route,isNew){
  invalidateMcpProbe(true);
  const panel=document.getElementById('panel');
  const data=JSON.parse(JSON.stringify(route||{}));
  const header=document.createElement('div');header.className='panel-header';
  const title=document.createElement('input');title.className='panel-title-input';title.id='route-name';title.type='text';title.value=isNew?'':id;title.placeholder='Route name';title.addEventListener('input',markDirty);header.appendChild(title);
  const buttons=document.createElement('div');buttons.className='btn-group';
  const cancel=document.createElement('button');cancel.className='btn btn-cancel';cancel.textContent='キャンセル';cancel.addEventListener('click',handleCancel);buttons.appendChild(cancel);
  const save=document.createElement('button');save.className='btn btn-save';save.id='route-save';save.textContent='保存';save.addEventListener('click',handleRouteSave);buttons.appendChild(save);
  if(!isNew){const del=document.createElement('button');del.className='btn btn-delete';del.id='route-delete';del.textContent='削除';del.addEventListener('click',handleRouteDelete);buttons.appendChild(del);}
  header.appendChild(buttons);
  const grid=document.createElement('div');grid.className='fields-grid';grid.appendChild(mkSection('Route'));
  function field(label,idName,value,full,help,placeholder){
    const b=mkBlock(!!full);b.appendChild(mkLabel(label));
    const input=document.createElement('input');input.className='field-input';input.id=idName;input.type='text';input.value=value||'';input.setAttribute('autocomplete','off');input.setAttribute('spellcheck','false');
    if(placeholder)input.placeholder=placeholder;input.addEventListener('input',markDirty);b.appendChild(input);
    if(help)b.appendChild(mkHelp(help));grid.appendChild(b);return input;
  }
  const driverBlock=mkBlock(false);driverBlock.appendChild(mkLabel('DRIVER'));
  const driver=document.createElement('select');driver.className='field-input';driver.id='route-driver';
  fillSelect(driver,Object.keys(driverCatalog()),data.driver||'');driver.addEventListener('change',markDirty);
  driverBlock.appendChild(driver);driverBlock.appendChild(mkHelp('driver 表にある実行方式です。'));grid.appendChild(driverBlock);
  field('MODEL','route-model',data.model,false,'provider に渡す model id。');
  field('ENDPOINT (任意)','route-endpoint',data.endpoint,true,'空なら公式の口。userinfo の無い絶対 http(s) URL。','https://…');
  field('CREDENTIAL (env:NAME または credential 名)','route-credential',data.credential,true,'環境変数名は env:NAME、machine の drivers.credentials に置いた名前はそのまま。トークンや API key の値は絶対に貼らないでください (値の欄ではありません)。','env:ANTHROPIC_AUTH_TOKEN');
  field('POOL (任意)','route-pool',data.pool,false,'利用枠を共有する route は同じ名前にします。空なら route 名。');
  const sub=mkBlock(false);sub.appendChild(mkLabel('SUBSCRIPTION ONLY'));
  const subCheck=document.createElement('input');subCheck.type='checkbox';subCheck.id='route-subscription-only';subCheck.checked=!!data.subscription_only;subCheck.addEventListener('change',markDirty);sub.appendChild(subCheck);
  sub.appendChild(mkHelp('この endpoint と credential の組が定額 (subscription) 専用だと断言します。Claude の明示 endpoint と env credential だけに付けられます。'));grid.appendChild(sub);
  const mp=mkBlock(true);mp.appendChild(mkLabel('MODEL PROVIDER (Codex のみ・任意)'));
  const mpInput=document.createElement('textarea');mpInput.className='field-input';mpInput.id='route-model-provider';mpInput.rows=3;
  mpInput.value=data.model_provider==null?'':(typeof data.model_provider==='string'?data.model_provider:JSON.stringify(data.model_provider,null,2));mpInput.addEventListener('input',markDirty);mp.appendChild(mpInput);
  mp.appendChild(mkHelp('config.toml 定義済みの provider id (文字列)、または {"id":"…","base_url":"…"} の JSON。'));grid.appendChild(mp);
  if(!isNew)grid.appendChild(renderRouteSanction(id));
  while(panel.firstChild)panel.removeChild(panel.firstChild);panel.appendChild(header);panel.appendChild(grid);
  clearDirty();
}

function renderRouteSanction(id){
  const info=(cfg.route_sanctions||{})[id]||{};
  const wrap=document.createElement('div');wrap.className='field-block full';wrap.id='route-sanction';
  wrap.appendChild(mkSection('Risk 承諾'));
  const status=document.createElement('div');status.id='route-sanction-status';
  const reasons=info.sanction==='official'?[]:(info.sanction_reasons||[]);
  status.textContent='状態: '+(info.sanction||'official')+(reasons.length?' ('+reasons.join(', ')+')':'');wrap.appendChild(status);
  if(info.ack){
    const ack=document.createElement('div');ack.id='route-ack-record';ack.className='field-help';
    ack.textContent='承諾: '+info.ack.acknowledged_by+' / '+info.ack.at+(info.ack.note?' / '+info.ack.note:'')+' (digest '+info.ack.digest.slice(0,12)+'…)';wrap.appendChild(ack);
  }
  if(info.ack_stale){
    const stale=document.createElement('div');stale.id='route-ack-stale';stale.className='field-help native-warning';
    stale.textContent='この承諾は古くなっています。route が変わり、承諾した時点の姿と一致しません。今の route を確認して承諾し直してください。';wrap.appendChild(stale);
  }
  if(info.sanction==='needs_ack'){
    const note=document.createElement('input');note.className='field-input';note.id='route-ack-note';note.type='text';note.placeholder='メモ (任意)';note.maxLength=500;wrap.appendChild(note);
    const ack=document.createElement('button');ack.className='btn btn-save';ack.id='route-ack-btn';ack.type='button';ack.textContent=info.ack_stale?'再承諾 (Acknowledge risk)':'Acknowledge risk';
    ack.addEventListener('click',function(){handleRouteAck(id);});wrap.appendChild(ack);
  }
  if(info.ack){
    const revoke=document.createElement('button');revoke.className='btn btn-delete';revoke.id='route-ack-revoke';revoke.type='button';revoke.textContent='Revoke';
    revoke.addEventListener('click',function(){handleRouteRevoke(id);});wrap.appendChild(revoke);
  }
  if(info.sanction==='official'&&!info.ack)wrap.appendChild(mkHelp('公式の口です。承諾は不要です。'));
  return wrap;
}

function collectRoute(){
  const get=function(idName){return (document.getElementById(idName).value||'').trim();};
  const definition={driver:get('route-driver'),model:get('route-model'),credential:get('route-credential')};
  const credentialMessage=credentialError(definition.credential);
  if(credentialMessage)throw new Error(credentialMessage);
  if(!definition.model)throw new Error('model を入力してください');
  if(get('route-endpoint'))definition.endpoint=get('route-endpoint');
  if(get('route-pool'))definition.pool=get('route-pool');
  if(document.getElementById('route-subscription-only').checked)definition.subscription_only=true;
  const raw=get('route-model-provider');
  if(raw){
    if(raw.charAt(0)==='{'){try{definition.model_provider=JSON.parse(raw);}catch(e){throw new Error('model_provider の JSON が不正です: '+e.message);}}
    else definition.model_provider=raw;
  }
  return definition;
}

async function handleRouteSave(){
  const name=(document.getElementById('route-name').value||'').trim();
  if(!name){showErr('Route name を入力してください');return;}
  let definition;
  try{definition=collectRoute();}catch(e){showErr(e.message);return;}
  const sourceId=cur.id;
  const renamed=sourceId!=='__new__'&&name!==sourceId;
  try{
    if(sourceId==='__new__'){
      await api('/admin/routes/'+encodeURIComponent(name),{method:'POST',body:JSON.stringify(definition)});
    }else{
      if(renamed)await api('/admin/routes/'+encodeURIComponent(sourceId)+'/rename',{method:'POST',body:JSON.stringify({new_name:name})});
      await api('/admin/routes/'+encodeURIComponent(name),{method:'PUT',body:JSON.stringify(definition)});
    }
    clearDirty();
    await loadConfig();
    selectItem('route',name,sourceId==='__new__'||renamed?'replace':'none');
  }catch(e){showErr(e.message);if(renamed)await loadConfig();}
}

async function handleRouteDelete(){
  const sourceId=cur.id;
  if(!confirm('route "'+sourceId+'" を削除しますか？ (この route への承諾も消えます)'))return;
  try{
    await api('/admin/routes/'+encodeURIComponent(sourceId),{method:'DELETE'});
    clearDirty();await loadConfig();selectItem('defaults','defaults','replace');
  }catch(e){showErr(e.message);}
}

async function handleRouteAck(id){
  if(hasUnsavedChanges()){showErr('未保存の変更があります。承諾は保存済みの route に対して行うため、先に保存してください');return;}
  const note=((document.getElementById('route-ack-note')||{}).value||'').trim();
  try{
    await api('/admin/routes/'+encodeURIComponent(id)+'/ack',{method:'POST',body:JSON.stringify({note:note||null})});
    await loadConfig();selectItem('route',id,'none');
  }catch(e){showErr(e.message);}
}

async function handleRouteRevoke(id){
  if(!confirm('route "'+id+'" の承諾を取り消しますか？'))return;
  try{
    await api('/admin/routes/'+encodeURIComponent(id)+'/ack',{method:'DELETE'});
    await loadConfig();selectItem('route',id,'none');
  }catch(e){showErr(e.message);}
}

function handleNewPool(historyMode){
  if(!confirmDiscardChanges())return;
  navigationGeneration++;
  cur={type:'pool',id:'__new__'};
  const strategies=(cfg.catalog&&cfg.catalog.pool&&cfg.catalog.pool.strategies)||[];
  renderPoolForm('',{candidates:[],policy:strategies[0]||'first_available',requires:[]},true);
  renderSidebar();
  writeViewUrl(historyMode||'push');
}

function renderPoolForm(id,pool,isNew){
  invalidateMcpProbe(true);
  const panel=document.getElementById('panel');
  const data=JSON.parse(JSON.stringify(pool||{candidates:[],requires:[]}));
  const candidates=(data.candidates||[]).slice();
  const header=document.createElement('div');header.className='panel-header';
  const title=document.createElement('input');title.className='panel-title-input';title.id='pool-name';title.type='text';title.value=isNew?'':id;title.readOnly=!isNew;title.placeholder='Pool alias name';title.addEventListener('input',markDirty);header.appendChild(title);
  const buttons=document.createElement('div');buttons.className='btn-group';
  const cancel=document.createElement('button');cancel.className='btn btn-cancel';cancel.textContent='キャンセル';cancel.addEventListener('click',handleCancel);buttons.appendChild(cancel);
  const save=document.createElement('button');save.className='btn btn-save';save.id='pool-save';save.textContent='保存';save.addEventListener('click',function(){handlePoolSave(candidates);});buttons.appendChild(save);
  if(!isNew){const del=document.createElement('button');del.className='btn btn-delete';del.id='pool-delete';del.textContent='削除';del.addEventListener('click',handlePoolDelete);buttons.appendChild(del);}
  header.appendChild(buttons);
  const grid=document.createElement('div');grid.className='fields-grid';grid.appendChild(mkSection('Pool alias'));
  const list=document.createElement('div');list.id='pool-candidates';
  const cb=mkBlock(true);cb.appendChild(mkLabel('CANDIDATES (優先順)'));cb.appendChild(list);
  const picker=document.createElement('select');picker.className='field-input';picker.id='pool-candidate-add';
  const addBtn=document.createElement('button');addBtn.type='button';addBtn.className='btn btn-cancel';addBtn.id='pool-candidate-add-btn';addBtn.textContent='候補を追加';
  function shape(alias){const preset=cfg.models[alias];return preset&&preset.agent?preset.agent.place+'/'+preset.agent.surface:'agent なし';}
  function renderCandidates(){
    list.textContent='';
    candidates.forEach(function(alias,index){
      const row=document.createElement('div');row.className='field-inline';
      const label=document.createElement('span');label.textContent=(index+1)+'. '+alias+' ('+shape(alias)+')';row.appendChild(label);
      [['↑',-1],['↓',1]].forEach(function(item){
        const b=document.createElement('button');b.type='button';b.className='btn btn-cancel';b.textContent=item[0];b.disabled=index+item[1]<0||index+item[1]>=candidates.length;
        b.addEventListener('click',function(){const swap=candidates[index+item[1]];candidates[index+item[1]]=candidates[index];candidates[index]=swap;markDirty();renderCandidates();});row.appendChild(b);
      });
      const rm=document.createElement('button');rm.type='button';rm.className='btn btn-delete';rm.textContent='外す';rm.addEventListener('click',function(){candidates.splice(index,1);markDirty();renderCandidates();});row.appendChild(rm);
      list.appendChild(row);
    });
    picker.textContent='';
    Object.keys(cfg.models).filter(function(alias){return !candidates.includes(alias)&&cfg.models[alias].agent;}).forEach(function(alias){const option=document.createElement('option');option.value=alias;option.textContent=alias+' ('+shape(alias)+')';picker.appendChild(option);});
    addBtn.disabled=!picker.options.length;
  }
  addBtn.addEventListener('click',function(){if(picker.value){candidates.push(picker.value);markDirty();renderCandidates();}});
  const addRow=document.createElement('div');addRow.className='field-inline';addRow.appendChild(picker);addRow.appendChild(addBtn);cb.appendChild(addRow);
  cb.appendChild(mkHelp('候補は agent を持つ通常の alias で、place と surface が全員同じでなければなりません。pool alias は入れ子にできません。'));
  grid.appendChild(cb);
  const pb=mkBlock(false);pb.appendChild(mkLabel('POLICY'));
  const policy=document.createElement('select');policy.className='field-input';policy.id='pool-policy';
  fillSelect(policy,((cfg.catalog&&cfg.catalog.pool&&cfg.catalog.pool.strategies)||[]),data.policy||'');
  policy.addEventListener('change',markDirty);pb.appendChild(policy);grid.appendChild(pb);
  const rb=mkBlock(false);rb.appendChild(mkLabel('REQUIRES'));
  const requiresBox=document.createElement('div');requiresBox.id='pool-requires';
  ((cfg.catalog&&cfg.catalog.pool&&cfg.catalog.pool.requires)||[]).forEach(function(name){
    const label=document.createElement('label');const check=document.createElement('input');check.type='checkbox';check.value=name;check.checked=(data.requires||[]).includes(name);check.addEventListener('change',markDirty);
    label.appendChild(check);label.appendChild(document.createTextNode(' '+name+' '));requiresBox.appendChild(label);
  });
  rb.appendChild(requiresBox);rb.appendChild(mkHelp('候補の driver が満たせるものだけが選ばれます。'));grid.appendChild(rb);
  renderCandidates();
  while(panel.firstChild)panel.removeChild(panel.firstChild);panel.appendChild(header);panel.appendChild(grid);
  clearDirty();
}

async function handlePoolSave(candidates){
  const name=(document.getElementById('pool-name').value||'').trim();
  if(!name){showErr('Pool alias name を入力してください');return;}
  const body={
    candidates:candidates.slice(),policy:document.getElementById('pool-policy').value,
    requires:Array.from(document.querySelectorAll('#pool-requires input:checked')).map(function(el){return el.value;}),
  };
  const isNew=cur.id==='__new__';
  try{
    await api('/admin/pools/'+encodeURIComponent(name),{method:isNew?'POST':'PUT',body:JSON.stringify(body)});
    clearDirty();await loadConfig();selectItem('pool',name,isNew?'replace':'none');
  }catch(e){showErr(e.message);}
}

async function handlePoolDelete(){
  const sourceId=cur.id;
  if(!confirm('pool alias "'+sourceId+'" を削除しますか？'))return;
  try{
    await api('/admin/pools/'+encodeURIComponent(sourceId),{method:'DELETE'});
    clearDirty();await loadConfig();selectItem('defaults','defaults','replace');
  }catch(e){showErr(e.message);}
}

async function renderApiKeys(){
  const panel=document.getElementById('panel');
  panel.textContent='';
  const header=document.createElement('div');header.className='panel-header';
  const title=document.createElement('h2');title.textContent='API keys';header.appendChild(title);panel.appendChild(header);
  const body=document.createElement('div');body.className='fields-grid';panel.appendChild(body);
  try{
    const data=await api('/admin/api-keys');
    if(!cur||cur.type!=='api-keys')return;
    const legacy=document.createElement('p');
    legacy.textContent='Legacy bearer: '+(data.legacy_bearer?'enabled':'disabled')+'; uses: '+data.legacy.use_count+'; last use: '+(data.legacy.last_used_at||'never');body.appendChild(legacy);
    const form=document.createElement('form');form.className='field-inline';
    const name=document.createElement('input');name.className='field-input';name.placeholder='Client name';name.required=true;form.appendChild(name);
    const caller=document.createElement('select');caller.className='field-input';
    const none=document.createElement('option');none.value='';none.textContent='Chat only';caller.appendChild(none);
    (data.clients||[]).forEach(function(value){const opt=document.createElement('option');opt.value=value;opt.textContent=value;caller.appendChild(opt);});form.appendChild(caller);
    const create=document.createElement('button');create.className='btn btn-save';create.textContent='Create';form.appendChild(create);body.appendChild(form);
    form.addEventListener('submit',async function(e){
      e.preventDefault();create.disabled=true;
      try{
        const result=await api('/admin/api-keys',{method:'POST',body:JSON.stringify({name:name.value,client:caller.value||null})});
        const dialog=document.createElement('dialog');const text=document.createElement('p');text.textContent='Copy this key now. You will not see it again.';dialog.appendChild(text);
        const secret=document.createElement('input');secret.readOnly=true;secret.value=result.key;secret.className='field-input';dialog.appendChild(secret);
        const copy=document.createElement('button');copy.className='btn btn-save';copy.textContent='Copy';copy.addEventListener('click',async function(){try{await navigator.clipboard.writeText(secret.value);copy.textContent='Copied';}catch(e){secret.select();copy.textContent='Select and copy';}});dialog.appendChild(copy);
        const close=document.createElement('button');close.className='btn btn-cancel';close.textContent='Close';close.addEventListener('click',function(){dialog.close();});dialog.appendChild(close);
        dialog.addEventListener('close',function(){secret.value='';dialog.remove();if(cur&&cur.type==='api-keys')renderApiKeys();});document.body.appendChild(dialog);dialog.showModal();
      }catch(e){showErr(e.message);create.disabled=false;}
    });
    data.keys.forEach(function(key){
      const row=document.createElement('div');row.className='field-inline';
      const label=document.createElement('span');label.textContent=key.name+' | '+(key.client||'Unbound')+' | '+key.prefix+'…'+key.last4+' | Created: '+key.created_at+' | Last used: '+(key.last_used_at||'never')+' | '+(key.revoked_at?'Revoked: '+key.revoked_at:'Active');row.appendChild(label);
      const action=document.createElement('button');action.className='btn btn-delete';action.textContent=key.revoked_at?'Delete':'Revoke';
      action.addEventListener('click',async function(){if(!confirm(action.textContent+' '+key.name+'?'))return;try{await api('/admin/api-keys/'+encodeURIComponent(key.name)+(key.revoked_at?'':'/revoke'),{method:key.revoked_at?'DELETE':'POST'});renderApiKeys();}catch(e){showErr(e.message);}});row.appendChild(action);body.appendChild(row);
    });
  }catch(e){showErr(e.message);}
}

// パネルへの入力で dirty フラグを立てる (フォーム表示中のみ反応)
const _panelEl=document.getElementById('panel');
function _maybeMarkDirty(){
  if(cur&&(cur.type==='defaults'||cur.type==='model'||cur.type==='new'))markDirty();
}
_panelEl.addEventListener('input',_maybeMarkDirty);
_panelEl.addEventListener('change',_maybeMarkDirty);

// ブラウザ離脱時の警告 (未保存があるとき)
window.addEventListener('beforeunload',function(e){
  if(hasUnsavedChanges()){e.preventDefault();e.returnValue='';}
});

window.addEventListener('popstate',function(){
  invalidateMcpProbe(false);
  if(!confirmDiscardChanges()){writeViewUrl('push');return;}
  restoreViewState(parseViewState(location.search),'none');
});
window.addEventListener('pagehide',function(){invalidateMcpProbe(false);});
loadConfig().then(function(){if(cfg)restoreViewState(parseViewState(location.search),'replace');});
})();
