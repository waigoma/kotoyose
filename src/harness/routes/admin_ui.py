"""
管理 Web UI エンドポイント。

GET /admin/ui — 管理用 HTML ページを返す。
HTTP Basic 認証で保護 (user=HARNESS_BASIC_USER, pass=HARNESS_TOKEN)。
ブラウザがネイティブの認証ダイアログを表示し、以降の /admin/* API
リクエストにも自動的に Basic ヘッダを付与する。
"""

from fastapi import APIRouter, Depends
from fastapi.responses import HTMLResponse

from ..auth import require_basic_auth

router = APIRouter(tags=["admin"], dependencies=[Depends(require_basic_auth)])

_HTML = r"""<!DOCTYPE html>
<html lang="ja">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Harness Admin</title>
<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
<link href="https://fonts.googleapis.com/css2?family=Fira+Code:wght@400;500;600&family=Fira+Sans:wght@300;400;500;600&display=swap" rel="stylesheet">
<style>
:root{
  --bg:        #0d1117;
  --bg-panel:  #161b22;
  --bg-card:   #21262d;
  --bg-input:  #0d1117;
  --border:    #30363d;
  --border-hi: #58a6ff;
  --text-hi:   #f0f6fc;
  --text-md:   #c9d1d9;
  --text-lo:   #8b949e;
  --text-dim:  #6e7681;
  --blue:      #2563eb;
  --blue-hi:   #58a6ff;
  --green:     #059669;
  --green-hi:  #3fb950;
  --red:       #dc2626;
  --red-hi:    #f85149;
  --amber:     #d97706;
}
*{box-sizing:border-box;margin:0;padding:0}
/* Firefox と WebKit 系で同じ濃色のスクロールトラックを使い、OS 既定の白を露出させない。 */
*{scrollbar-width:thin;scrollbar-color:var(--text-dim) var(--bg-panel)}
*::-webkit-scrollbar{width:12px;height:12px}
*::-webkit-scrollbar-track{background:var(--bg-panel)}
*::-webkit-scrollbar-thumb{background:var(--text-dim);border:3px solid var(--bg-panel);border-radius:999px}
*::-webkit-scrollbar-thumb:hover{background:var(--text-lo)}
*::-webkit-scrollbar-corner{background:var(--bg-panel)}
body{
  font-family:'Fira Sans',system-ui,sans-serif;
  font-size:14px;
  line-height:1.6;
  background:var(--bg);
  color:var(--text-md);
  height:100vh;
  display:flex;
  flex-direction:column;
}

/* ── Header ─────────────────────────────────────────── */
.header{
  background:var(--bg-panel);
  padding:12px 20px;
  border-bottom:1px solid var(--border);
  color:var(--text-hi);
  font-weight:600;
  font-size:15px;
  display:flex;
  align-items:center;
  gap:8px;
  flex-shrink:0;
  letter-spacing:.01em;
}
.header-icon{font-size:17px;opacity:.9}

/* ── Layout ─────────────────────────────────────────── */
.layout{display:flex;flex:1;overflow:hidden}

/* ── Sidebar ─────────────────────────────────────────── */
.sidebar{
  width:230px;
  background:var(--bg-panel);
  border-right:1px solid var(--border);
  display:flex;
  flex-direction:column;
  flex-shrink:0;
  overflow-y:auto;
}
/* Reload ボタンと Observability (固定表示) の間だけをスクロール対象にする。
   セクションが増減してもサイドバー全体ではなくここだけが伸縮する。
   min-height を確保しつつ、ウィンドウが極端に低く sidebar 自体が収まりきらない
   場合は親 (.sidebar) 側のスクロールに委ね、Observability への到達性を保つ。 */
.sidebar-scroll{flex:1;overflow-y:auto;min-height:80px;padding-bottom:6px}
.sidebar-pinned{border-top:1px solid var(--border);flex-shrink:0;padding-bottom:6px}
.sidebar-footer{border-top:1px solid var(--border);flex-shrink:0;padding:6px 0}
.reload-btn{
  margin:12px 12px 8px;
  background:var(--blue);
  color:#fff;
  border:none;
  padding:9px 12px;
  border-radius:6px;
  font-size:13px;
  font-family:'Fira Sans',sans-serif;
  font-weight:500;
  cursor:pointer;
  display:flex;
  align-items:center;
  justify-content:center;
  gap:6px;
  transition:background .15s;
}
.reload-btn:hover{background:#1d4ed8}
.reload-btn:focus-visible{outline:2px solid var(--border-hi);outline-offset:2px}
.section-label{
  padding:16px 14px 6px;
  color:var(--text-dim);
  font-size:11px;
  font-weight:600;
  letter-spacing:.08em;
  text-transform:uppercase;
}
.sidebar-item{
  padding:8px 14px;
  color:var(--text-lo);
  font-size:13px;
  cursor:pointer;
  border-left:3px solid transparent;
  transition:color .12s, background .12s;
  display:flex;
  align-items:center;
  gap:8px;
}
.sidebar-item:hover{color:var(--text-md);background:rgba(139,148,158,.08)}
.sidebar-item.active{
  color:var(--blue-hi);
  background:rgba(88,166,255,.1);
  border-left-color:var(--blue-hi);
  font-weight:500;
}
/* ── Discord 風アコーディオンセクション ───────────────── */
.sidebar-section-header{
  display:flex;
  align-items:center;
  gap:6px;
  padding:9px 12px 9px 14px;
  color:var(--text-dim);
  font-size:11px;
  font-weight:600;
  letter-spacing:.07em;
  text-transform:uppercase;
  cursor:pointer;
  user-select:none;
  transition:color .12s;
}
.sidebar-section-header:hover{color:var(--text-md)}
.sidebar-section-header:focus-visible{outline:2px solid var(--border-hi);outline-offset:-2px}
.sidebar-arrow{
  flex-shrink:0;
  font-size:9px;
  display:inline-block;
  transform:rotate(90deg);
  transition:transform .15s;
}
.sidebar-section.collapsed .sidebar-arrow{transform:rotate(0)}
.sidebar-section-title{flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.sidebar-count{color:var(--text-dim);font-size:10px;font-weight:500}
.sidebar-add-btn{
  background:none;
  border:none;
  color:var(--text-lo);
  font-size:14px;
  line-height:1;
  padding:1px 4px;
  border-radius:4px;
  cursor:pointer;
  flex-shrink:0;
  transition:color .12s,background .12s;
}
.sidebar-add-btn:hover{color:var(--text-hi);background:rgba(139,148,158,.12)}
.sidebar-add-btn:focus-visible{outline:2px solid var(--border-hi);outline-offset:1px}
.sidebar-section-body{display:flex;flex-direction:column}
/* セクション配下の項目はヘッダのトグル (▸) と同じ左位置に並ぶと階層が読めないため、
   セクションタイトル文字の開始位置 (14px + arrow + gap ≈ 28px) までインデントする。
   縦 padding もヘッダより詰めて一覧の密度を上げる (8px → 5px)。 */
.sidebar-section-body .sidebar-item{padding:5px 14px 5px 25px}
.sidebar-section.collapsed .sidebar-section-body{display:none}

/* ── Error banner ────────────────────────────────────── */
.err-banner{
  background:rgba(220,38,38,.15);
  color:#fca5a5;
  border-bottom:1px solid rgba(248,81,73,.3);
  padding:10px 20px;
  font-size:13px;
  display:none;
  flex-shrink:0;
  align-items:center;
  gap:8px;
}

/* ── Main panel ──────────────────────────────────────── */
.panel{flex:1;padding:20px 24px;overflow-y:auto;background:var(--bg)}
.panel-header{
  display:flex;
  justify-content:space-between;
  align-items:center;
  margin-bottom:20px;
  padding-bottom:16px;
  border-bottom:1px solid var(--border);
}
.panel-title{
  color:var(--text-hi);
  font-size:18px;
  font-weight:600;
  letter-spacing:-.01em;
}
.btn-group{display:flex;gap:8px}
.btn{
  padding:7px 16px;
  border:none;
  border-radius:6px;
  font-size:13px;
  font-family:'Fira Sans',sans-serif;
  font-weight:500;
  cursor:pointer;
  transition:filter .15s,opacity .15s;
  display:flex;
  align-items:center;
  gap:5px;
}
.btn:focus-visible{outline:2px solid var(--border-hi);outline-offset:2px}
.btn-cancel{background:var(--bg-card);color:var(--text-md);border:1px solid var(--border)}
.btn-cancel:hover{border-color:var(--text-lo)}
.btn-save{background:var(--green);color:#fff}
.btn-save:hover{filter:brightness(1.1)}
.btn-delete{background:transparent;color:var(--red-hi);border:1px solid rgba(248,81,73,.4)}
.btn-delete:hover{background:rgba(220,38,38,.12);border-color:var(--red-hi)}

/* ── Fields grid ─────────────────────────────────────── */
.fields-grid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:14px;margin:0 0 72px}
/* Model 編集はパネル幅を使い切り、主要項目を 2 カラムで見せ、長い CWD だけ全幅を確保する。 */
.model-fields-grid{grid-template-columns:repeat(2,minmax(0,1fr))}
/* Claude の設定ソースと思考設定だけは、関連する 3 項目を一行で比較できるようにする。 */
.claude-runtime-fields{display:grid;grid-column:1/-1;grid-template-columns:repeat(3,minmax(0,1fr));gap:14px}
.field-block{
  background:var(--bg-card);
  padding:14px 16px;
  border-radius:8px;
  border:1px solid var(--border);
}
.field-block.full{grid-column:1/-1}
.field-help{color:var(--text-dim);font-size:12px;line-height:1.55;margin-top:8px}
.field-inline{display:flex;gap:8px;align-items:center}
.field-inline .field-input{min-width:0;flex:1}
.settings-fields{grid-template-columns:repeat(2,minmax(0,1fr));gap:10px}
.settings-field-head{display:flex;align-items:center;justify-content:space-between;gap:12px;margin-bottom:8px}
.settings-field-head .field-label{margin:0}
.settings-status-pill{
  display:inline-flex;align-items:center;gap:5px;padding:2px 8px;border:1px solid var(--border);
  border-radius:10px;background:var(--bg-input);color:var(--text-dim);font-size:11px;white-space:nowrap
}
.settings-status-pill.is-set{color:var(--green-hi);border-color:rgba(63,185,80,.35)}
.settings-status-pill.is-pending-delete{color:var(--red-hi);border-color:rgba(248,81,73,.4)}
.settings-clear-btn{padding:6px 10px;background:transparent;color:var(--text-lo);border:1px solid var(--border);font-size:12px}
.settings-clear-btn:hover{color:var(--text-md);border-color:var(--text-dim);background:rgba(139,148,158,.08)}
.model-source{color:var(--text-dim);font-size:11px;margin-top:7px;min-height:17px}
.model-combobox{position:relative;min-width:0;flex:1}
.model-options-panel{
  position:absolute;z-index:25;top:calc(100% + 5px);left:0;width:100%;max-height:280px;overflow-y:auto;
  padding:6px;border:1px solid var(--border-hi);border-radius:8px;background:var(--bg-panel);
  box-shadow:0 14px 36px rgba(0,0,0,.5)
}
.model-option{
  display:block;width:100%;padding:8px 10px;border:1px solid transparent;border-radius:6px;
  background:transparent;color:var(--text-md);text-align:left;cursor:pointer
}
.model-option:hover,.model-option.active{background:rgba(88,166,255,.12);border-color:rgba(88,166,255,.32)}
.model-option-id{display:block;color:var(--text-hi);font:500 12px 'Fira Code','Fira Mono',monospace}
.model-option-label{display:block;margin-top:2px;color:var(--text-dim);font-size:11px;line-height:1.35}
.model-options-empty{padding:12px 10px;color:var(--text-dim);font-size:12px;text-align:center}
.provider-card{border-color:rgba(88,166,255,.45);background:linear-gradient(135deg,rgba(37,99,235,.12),var(--bg-card))}
.advanced-card{border-style:dashed}
.advanced-card.advanced-collapsed{display:none}
@media (max-width:1280px){.fields-grid{grid-template-columns:repeat(2,minmax(0,1fr))}}
@media (max-width:900px){.fields-grid,.model-fields-grid,.claude-runtime-fields{grid-template-columns:1fr}.field-block.full,.section-header{grid-column:1}.panel{padding-left:16px;padding-right:16px}}
/* セクション見出し: 竹割りバー (─── LABEL ──────────) */
.section-header{
  grid-column:1/-1;
  display:flex;
  align-items:center;
  gap:10px;
  margin:8px 0 -2px 0;
  color:var(--text-lo);
  font-size:11px;
  font-weight:700;
  letter-spacing:.18em;
  text-transform:uppercase;
}
.section-header::before{content:"";flex:0 0 16px;height:1px;background:var(--border)}
.section-header::after{content:"";flex:1 1 auto;height:1px;background:var(--border)}
.section-header:first-child{margin-top:0}
.field-label{
  color:var(--text-lo);
  font-size:11px;
  font-weight:600;
  letter-spacing:.07em;
  text-transform:uppercase;
  margin-bottom:8px;
}
.field-input{
  background:var(--bg-input);
  border:1px solid var(--border);
  border-radius:6px;
  padding:8px 10px;
  color:var(--text-hi);
  font-size:13px;
  font-family:'Fira Code','Fira Mono',monospace;
  width:100%;
  transition:border-color .15s;
}
.field-input::placeholder{color:var(--text-dim)}
.field-input:focus{outline:none;border-color:var(--border-hi);box-shadow:0 0 0 3px rgba(88,166,255,.12)}
.field-input.error{border-color:var(--red-hi);box-shadow:0 0 0 3px rgba(248,81,73,.12)}
.hidden{display:none!important}

/* ── Bare toggle ─────────────────────────────────────── */
.toggle-group{display:flex;gap:6px}
.tbtn{
  padding:7px 18px;
  border:1px solid var(--border);
  border-radius:6px;
  font-size:13px;
  font-family:'Fira Sans',sans-serif;
  font-weight:500;
  cursor:pointer;
  background:var(--bg-input);
  color:var(--text-lo);
  transition:all .15s;
}
.tbtn:hover{color:var(--text-md);border-color:var(--text-lo)}
.tbtn.active{background:var(--green);color:#fff;border-color:var(--green)}
.tbtn[disabled]{opacity:.4;cursor:not-allowed;border-color:var(--border)}
.tbtn[disabled]:hover{color:var(--text-lo);border-color:var(--border)}

/* ── Deny tags ───────────────────────────────────────── */
.tags{display:flex;flex-wrap:wrap;gap:6px;margin-bottom:8px;min-height:26px}
.tag{
  background:rgba(220,38,38,.15);
  border:1px solid rgba(248,81,73,.3);
  color:#fca5a5;
  padding:3px 10px;
  border-radius:20px;
  font-size:12px;
  font-family:'Fira Sans',sans-serif;
  display:flex;
  align-items:center;
  gap:5px;
}
.tag-x{
  color:var(--red-hi);
  cursor:pointer;
  font-size:14px;
  line-height:1;
  opacity:.8;
  transition:opacity .1s;
}
.tag-x:hover{opacity:1}

/* ── Prompt files list ───────────────────────────────── */
.list-items{display:flex;flex-direction:column;gap:6px;margin-bottom:8px}
.list-item-row{display:flex;align-items:center;gap:6px}
.list-item-row .field-input{flex:1}
.list-x{
  color:var(--text-lo);
  cursor:pointer;
  font-size:18px;
  background:none;
  border:none;
  padding:0 4px;
  line-height:1;
  transition:color .1s;
  flex-shrink:0;
}
.list-x:hover{color:var(--red-hi)}

/* ── 個別 resource 選択 UI ──────────────────────────── */
.resource-choice-block{align-self:start;padding:12px 14px}
.resource-selection{
  background:rgba(88,166,255,.045);
  border:1px solid rgba(88,166,255,.2);
  border-radius:6px;
  padding:8px;
  margin-bottom:10px;
}
.resource-selection-header{
  display:flex;
  align-items:center;
  justify-content:space-between;
  margin-bottom:7px;
  color:var(--text-lo);
  font-size:11px;
  font-weight:600;
  letter-spacing:.04em;
}
.resource-selection-count{
  min-width:22px;
  padding:1px 7px;
  border-radius:10px;
  background:rgba(88,166,255,.14);
  color:var(--blue-hi);
  font-family:'Fira Code',monospace;
  text-align:center;
}
.resource-selected-list{display:flex;flex-direction:column;gap:5px}
.resource-selected-item{
  display:flex;
  align-items:center;
  min-width:0;
  gap:6px;
  padding:6px 7px 6px 9px;
  border:1px solid var(--border);
  border-radius:5px;
  background:var(--bg-card);
}
.resource-selected-copy{flex:1;min-width:0}
.resource-selected-name{
  overflow:hidden;
  color:var(--text-hi);
  font-family:'Fira Code','Fira Mono',monospace;
  font-size:12px;
  font-weight:500;
  text-overflow:ellipsis;
  white-space:nowrap;
}
.resource-selected-description{
  overflow:hidden;
  margin-top:1px;
  color:var(--text-dim);
  font-size:11px;
  line-height:1.35;
  text-overflow:ellipsis;
  white-space:nowrap;
}
.resource-selected-empty{color:var(--text-dim);font-size:12px;padding:2px 1px}
.resource-remove{
  width:26px;
  height:26px;
  padding:0;
  border:1px solid transparent;
  border-radius:5px;
}
.resource-remove:hover{background:rgba(220,38,38,.12);border-color:rgba(248,81,73,.3)}
.resource-add-picker{position:relative;width:100%}
.resource-add-trigger{
  display:inline-flex;
  align-items:center;
  gap:7px;
  padding:6px 10px;
  border:1px solid transparent;
  border-radius:6px;
  color:var(--blue-hi);
  font-size:12px;
  font-weight:600;
  cursor:pointer;
  list-style:none;
  transition:background .12s,border-color .12s,color .12s;
}
.resource-add-trigger::-webkit-details-marker{display:none}
.resource-add-trigger::after{content:'▾';font-size:9px;transition:transform .12s}
.resource-add-trigger:hover{background:rgba(88,166,255,.08);border-color:rgba(88,166,255,.28)}
.resource-add-trigger:focus-visible{outline:2px solid var(--border-hi);outline-offset:2px}
.resource-add-picker[open] .resource-add-trigger{background:rgba(88,166,255,.1);border-color:rgba(88,166,255,.35)}
.resource-add-picker[open] .resource-add-trigger::after{transform:rotate(180deg)}
.resource-add-picker[data-disabled='true'] .resource-add-trigger{color:var(--text-dim);cursor:not-allowed}
.resource-add-picker[data-disabled='true'] .resource-add-trigger::after{display:none}
.resource-picker-panel{
  position:absolute;
  z-index:20;
  top:calc(100% + 5px);
  left:0;
  width:min(520px,100%);
  padding:9px;
  border:1px solid var(--border-hi);
  border-radius:8px;
  background:var(--bg-panel);
  box-shadow:0 12px 32px rgba(0,0,0,.45);
}
.resource-picker-search{margin-bottom:7px}
.resource-picker-options{display:flex;flex-direction:column;gap:4px;max-height:260px;overflow-y:auto}
.resource-picker-option{
  width:100%;
  padding:7px 9px;
  border:1px solid transparent;
  border-radius:6px;
  background:transparent;
  color:var(--text-md);
  text-align:left;
  cursor:pointer;
}
.resource-picker-option:hover,.resource-picker-option:focus-visible{outline:none;background:rgba(88,166,255,.1);border-color:rgba(88,166,255,.3)}
.resource-picker-option-name{color:var(--text-hi);font-family:'Fira Code','Fira Mono',monospace;font-size:12px;font-weight:500}
.resource-picker-option-description{margin-top:1px;color:var(--text-dim);font-size:11px;line-height:1.35}
.resource-picker-empty{padding:10px 8px;color:var(--text-dim);font-size:12px;text-align:center}

/* ── Add row ─────────────────────────────────────────── */
.add-row{display:flex;gap:6px}
.add-row .field-input{flex:1}
.add-btn{
  background:var(--bg-card);
  color:var(--text-md);
  border:1px solid var(--border);
  padding:6px 12px;
  border-radius:6px;
  font-size:16px;
  cursor:pointer;
  font-family:monospace;
  transition:border-color .15s,color .15s;
  flex-shrink:0;
}
.add-btn:hover{border-color:var(--text-lo);color:var(--text-hi)}

/* ── Textarea ────────────────────────────────────────── */
textarea.field-input{resize:vertical;min-height:100px;line-height:1.6;overflow:hidden}
textarea.field-input.mcp-server-editor{min-height:320px;max-height:65vh;overflow-y:auto}

/* ── Status bar ──────────────────────────────────────── */
.statusbar{
  background:var(--bg-panel);
  padding:7px 20px;
  border-top:1px solid var(--border);
  display:flex;
  align-items:center;
  gap:12px;
  font-size:12px;
  flex-shrink:0;
}
.s-ok{color:var(--green-hi)}
.s-sep{color:var(--border)}
.s-cfg{color:var(--text-dim)}

/* ── Editable panel title ────────────────────────────── */
.panel-title-input{
  background:transparent;
  border:none;
  border-bottom:1px dashed transparent;
  color:var(--text-hi);
  font-size:18px;
  font-weight:600;
  letter-spacing:-.01em;
  font-family:'Fira Sans',system-ui,sans-serif;
  padding:0 2px;
  cursor:text;
  min-width:120px;
  max-width:420px;
  width:auto;
  transition:border-color .15s;
}
.panel-title-input:hover{border-bottom-color:var(--text-dim);}
.panel-title-input:focus{outline:none;border-bottom-color:var(--border-hi);}
.panel-title-input::placeholder{color:var(--text-dim);font-weight:400}

/* ── Observability ─────────────────────────────────────── */
.obs-toolbar{display:flex;gap:8px;margin-bottom:12px;flex-wrap:wrap;align-items:center}
.obs-toolbar select,.obs-toolbar input{
  background:var(--bg-input);border:1px solid var(--border);color:var(--text-md);
  padding:6px 10px;border-radius:6px;font-size:12px;font-family:'Fira Code',monospace
}
.obs-table{width:100%;border-collapse:collapse;font-size:12px;font-family:'Fira Sans',sans-serif}
.obs-table th{
  text-align:left;padding:8px 10px;color:var(--text-dim);
  border-bottom:1px solid var(--border);font-weight:600;font-size:11px;
  text-transform:uppercase;letter-spacing:.06em
}
.obs-table td{
  padding:8px 10px;border-bottom:1px solid var(--border);
  vertical-align:top;color:var(--text-md)
}
.obs-table tr:hover{background:rgba(88,166,255,.04);cursor:pointer}
.obs-cell-mono{font-family:'Fira Code',monospace;font-size:12px}
.obs-source-badge{
  display:inline-block;padding:2px 8px;border-radius:10px;font-size:11px;
  background:rgba(88,166,255,.15);border:1px solid rgba(88,166,255,.3);color:#79c0ff
}
.obs-status-ok{color:var(--green-hi)}
.obs-status-fail{color:var(--red-hi)}
.obs-status-running{color:var(--amber)}
.obs-detail-pane{
  margin-top:16px;background:var(--bg-card);border:1px solid var(--border);
  border-radius:8px;padding:14px 16px
}
.obs-detail-section{margin-bottom:12px}
.obs-detail-label{
  color:var(--text-dim);font-size:11px;font-weight:600;
  letter-spacing:.07em;text-transform:uppercase;margin-bottom:6px
}
.obs-detail-content{
  background:var(--bg-input);padding:10px 12px;border-radius:6px;
  white-space:pre-wrap;word-break:break-word;color:var(--text-hi);
  font-family:'Fira Code',monospace;font-size:12px;max-height:300px;overflow-y:auto
}
.obs-timeline{
  display:flex;flex-direction:column;gap:2px;margin-top:8px;
  max-height:50vh;overflow-y:auto;padding-right:6px;scrollbar-gutter:stable
}
.obs-event-row{display:grid;grid-template-columns:84px 20px minmax(90px,140px) minmax(0,1fr);gap:8px;align-items:start;padding:7px 0;border-bottom:1px solid var(--border)}
.obs-event-time{color:var(--text-dim);font:11px 'Fira Code',monospace}
.obs-event-icon{color:var(--blue-hi);text-align:center}
.obs-event-tool{color:var(--text-hi);font:600 12px 'Fira Code',monospace;overflow-wrap:anywhere}
.obs-event-summary{
  color:var(--text-lo);font-size:12px;overflow-wrap:anywhere;white-space:pre-wrap;
  display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden
}
.obs-event-summary.is-expandable{cursor:pointer}
.obs-event-summary.is-expandable:hover{color:var(--text-md)}
.obs-event-summary.is-expanded{display:block;overflow:visible}
.obs-event-row.is-result .obs-event-icon{color:var(--text-dim)}
.obs-event-row.is-error .obs-event-icon,.obs-event-row.is-error .obs-event-tool{color:var(--red-hi)}
.obs-event-running{
  color:var(--text-lo);font:12px 'Fira Code',monospace;padding:8px 0 4px 92px
}
.obs-event-running-dot{display:inline-block;color:var(--blue-hi);animation:obs-pulse 1.2s ease-in-out infinite}
@keyframes obs-pulse{0%,100%{opacity:.3}50%{opacity:1}}

/* ── Interaction detail drawer ────────────────────────── */
.obs-drawer-overlay{
  position:fixed;inset:0;background:rgba(0,0,0,.45);z-index:200;
  display:none;
}
.obs-drawer-overlay.open{display:block}
.obs-drawer{
  position:fixed;top:0;right:0;bottom:0;
  width:min(680px,90vw);
  background:var(--bg-panel);
  border-left:1px solid var(--border);
  display:flex;flex-direction:column;
  z-index:201;
  transform:translateX(100%);
  transition:transform .22s cubic-bezier(.4,0,.2,1);
  overflow:hidden;
}
.obs-drawer.open{transform:translateX(0)}
.obs-drawer-header{
  display:flex;align-items:center;justify-content:space-between;
  padding:14px 18px;border-bottom:1px solid var(--border);flex-shrink:0;
}
.obs-drawer-title{
  color:var(--text-hi);font-size:14px;font-weight:600;
  font-family:'Fira Code',monospace;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;
}
.obs-drawer-close{
  background:none;border:none;color:var(--text-lo);
  font-size:22px;cursor:pointer;line-height:1;padding:0 4px;
  transition:color .15s;flex-shrink:0;
}
.obs-drawer-close:hover{color:var(--text-hi)}
.obs-drawer-body{flex:1;overflow-y:auto;padding:16px}

/* ── Placeholder ─────────────────────────────────────── */
.placeholder{
  color:var(--text-dim);
  font-size:14px;
  margin-top:80px;
  text-align:center;
  line-height:2;
}

/* ── File browser modal ──────────────────────────────── */
.modal-overlay{
  position:fixed;inset:0;background:rgba(0,0,0,.6);
  display:flex;align-items:center;justify-content:center;
  z-index:1000;
}
.modal-overlay.hidden{display:none}
.browser-modal{
  background:var(--bg-panel);
  border:1px solid var(--border);
  border-radius:10px;
  width:560px;max-width:95vw;
  max-height:80vh;
  display:flex;flex-direction:column;
  overflow:hidden;
  box-shadow:0 20px 60px rgba(0,0,0,.5);
}
.browser-header{
  padding:14px 16px;
  border-bottom:1px solid var(--border);
  display:flex;align-items:center;gap:10px;
}
.browser-crumb{
  flex:1;font-size:12px;color:var(--text-lo);
  font-family:'Fira Code',monospace;
  white-space:nowrap;overflow:hidden;text-overflow:ellipsis;
  direction:rtl;text-align:left;
}
.browser-close{
  background:none;border:none;color:var(--text-lo);
  font-size:18px;cursor:pointer;padding:0 4px;line-height:1;
  flex-shrink:0;
}
.browser-close:hover{color:var(--text-hi)}
.browser-entries{
  flex:1;overflow-y:auto;padding:8px 0;
}
.browser-entry{
  display:flex;align-items:center;gap:10px;
  padding:7px 16px;
  cursor:pointer;
  font-size:13px;
  border-left:2px solid transparent;
  transition:background .1s,border-color .1s;
}
.browser-entry:hover{background:var(--bg-card);border-left-color:var(--border-hi)}
.browser-entry.is-dir{color:var(--blue-hi)}
.browser-entry.is-file{color:var(--text-md)}
.browser-entry .be-icon{width:16px;flex-shrink:0;opacity:.7}
.browser-up{
  color:var(--text-lo);
  font-size:12px;
  font-family:'Fira Code',monospace;
}
.browser-empty{
  padding:24px 16px;
  color:var(--text-dim);
  font-size:13px;
  text-align:center;
}
.browser-footer{
  padding:10px 16px;
  border-top:1px solid var(--border);
  display:flex;gap:8px;justify-content:flex-end;
}
.browser-footer button{
  padding:7px 16px;border-radius:6px;
  font-size:13px;font-family:'Fira Sans',sans-serif;
  cursor:pointer;border:1px solid var(--border);
  transition:background .1s,border-color .1s;
}
.browser-cancel{background:var(--bg-card);color:var(--text-md)}
.browser-cancel:hover{border-color:var(--text-lo)}

/* ── Deny tool picker ────────────────────────────────── */
.tool-picker{
  margin-top:6px;
  border:1px solid var(--border);
  border-radius:6px;
  overflow:hidden;
}
.tool-picker-toggle{
  display:flex;align-items:center;gap:6px;
  padding:6px 10px;
  background:var(--bg-card);
  cursor:pointer;
  font-size:12px;
  color:var(--text-lo);
  user-select:none;
  border:none;width:100%;text-align:left;
  font-family:'Fira Sans',sans-serif;
  transition:color .1s;
}
.tool-picker-toggle:hover{color:var(--text-md)}
.tool-picker-toggle .tp-arrow{font-size:10px;transition:transform .15s}
.tool-picker-toggle.open .tp-arrow{transform:rotate(90deg)}
.tool-picker-body{display:none;padding:10px}
.tool-picker-body.open{display:block}
.tp-section-label{
  font-size:11px;color:var(--text-dim);
  font-weight:500;letter-spacing:.04em;text-transform:uppercase;
  margin-bottom:6px;margin-top:8px;
}
.tp-section-label:first-child{margin-top:0}
.tp-chips{display:flex;flex-wrap:wrap;gap:5px;margin-bottom:4px}
.tp-chip{
  background:var(--bg-input);
  border:1px solid var(--border);
  color:var(--text-md);
  padding:3px 10px;
  border-radius:4px;
  font-size:12px;
  font-family:'Fira Code',monospace;
  cursor:pointer;
  transition:border-color .1s,color .1s;
}
.tp-chip:hover{border-color:var(--border-hi);color:var(--text-hi)}
.tp-bundle{
  background:rgba(37,99,235,.12);
  border:1px solid rgba(88,166,255,.25);
  color:var(--blue-hi);
}
.tp-bundle:hover{border-color:var(--blue-hi);background:rgba(37,99,235,.2)}
</style>
</head>
<body>
<!-- File browser modal -->
<div class="modal-overlay hidden" id="file-browser-overlay">
  <div class="browser-modal">
    <div class="browser-header">
      <span style="font-size:14px;opacity:.7">📂</span>
      <span class="browser-crumb" id="browser-crumb"></span>
      <button class="browser-close" id="browser-close-btn" title="閉じる">&times;</button>
    </div>
    <div class="browser-entries" id="browser-entries"></div>
    <div class="browser-footer">
      <button class="browser-cancel hidden" id="browser-select-btn">このフォルダを選択</button>
      <button class="browser-cancel" id="browser-cancel-btn">キャンセル</button>
    </div>
  </div>
</div>
<div class="obs-drawer-overlay" id="obs-drawer-overlay"></div>
<div class="obs-drawer" id="obs-drawer">
  <div class="obs-drawer-header">
    <div class="obs-drawer-title" id="obs-drawer-title">Request Detail</div>
    <button class="obs-drawer-close" id="obs-drawer-close" title="閉じる">&#x00D7;</button>
  </div>
  <div class="obs-drawer-body" id="obs-drawer-body"></div>
</div>
<div class="err-banner" id="err"></div>
<div class="header">
  <span class="header-icon">&#x2699;</span>
  Harness Admin
</div>
<div class="layout">
  <div class="sidebar">
    <button class="reload-btn" id="reload-btn">
      &#x27F3; Reload Config
    </button>
    <div class="sidebar-scroll" id="sidebar-scroll">
      <div class="sidebar-item" id="item-defaults">defaults</div>
      <div class="sidebar-section" id="section-models">
        <div class="sidebar-section-header" id="section-models-header" tabindex="0" role="button" aria-expanded="true">
          <span class="sidebar-arrow">&#x25B8;</span>
          <span class="sidebar-section-title">MODELS</span>
          <span class="sidebar-count" id="count-models">(0)</span>
          <button class="sidebar-add-btn" id="add-model-btn" title="モデル追加" aria-label="モデル追加">&#xFF0B;</button>
        </div>
        <div class="sidebar-section-body" id="models-list"></div>
      </div>
      <div class="sidebar-section" id="section-runtime-models">
        <div class="sidebar-section-header" id="section-runtime-models-header" tabindex="0" role="button" aria-expanded="true">
          <span class="sidebar-arrow">&#x25B8;</span>
          <span class="sidebar-section-title">RUNTIME MODELS</span>
          <span class="sidebar-count" id="count-runtime-models">(0)</span>
          <button class="sidebar-add-btn" id="add-runtime-model-btn" title="runtime model 追加" aria-label="runtime model 追加">&#xFF0B;</button>
        </div>
        <div class="sidebar-section-body" id="runtime-models-list"></div>
      </div>
      <div class="sidebar-section" id="section-skills">
        <div class="sidebar-section-header" id="section-skills-header" tabindex="0" role="button" aria-expanded="true">
          <span class="sidebar-arrow">&#x25B8;</span>
          <span class="sidebar-section-title">SKILLS</span>
          <span class="sidebar-count" id="count-skills">(0)</span>
          <button class="sidebar-add-btn" id="add-skill-btn" title="Skill 追加" aria-label="Skill 追加">&#xFF0B;</button>
        </div>
        <div class="sidebar-section-body" id="skills-list"></div>
      </div>
      <div class="sidebar-section" id="section-agents">
        <div class="sidebar-section-header" id="section-agents-header" tabindex="0" role="button" aria-expanded="true">
          <span class="sidebar-arrow">&#x25B8;</span>
          <span class="sidebar-section-title">AGENTS</span>
          <span class="sidebar-count" id="count-agents">(0)</span>
          <button class="sidebar-add-btn" id="add-agent-btn" title="agent 追加" aria-label="agent 追加">&#xFF0B;</button>
        </div>
        <div class="sidebar-section-body" id="agents-list"></div>
      </div>
      <div class="sidebar-section" id="section-mcps">
        <div class="sidebar-section-header" id="section-mcps-header" tabindex="0" role="button" aria-expanded="true">
          <span class="sidebar-arrow">&#x25B8;</span>
          <span class="sidebar-section-title">MCPS</span>
          <span class="sidebar-count" id="count-mcps">(0)</span>
          <button class="sidebar-add-btn" id="add-mcp-btn" title="MCP 追加" aria-label="MCP 追加">&#xFF0B;</button>
        </div>
        <div class="sidebar-section-body" id="mcps-list"></div>
      </div>
      <div class="sidebar-section" id="section-prompt-files">
        <div class="sidebar-section-header" id="section-prompt-files-header" tabindex="0" role="button" aria-expanded="true">
          <span class="sidebar-arrow">&#x25B8;</span>
          <span class="sidebar-section-title">PROMPT FILES</span>
          <span class="sidebar-count" id="count-prompt-files">(0)</span>
          <button class="sidebar-add-btn" id="add-prompt-file-btn" title="prompt file 追加" aria-label="prompt file 追加">&#xFF0B;</button>
        </div>
        <div class="sidebar-section-body" id="prompt-files-list"></div>
      </div>
    </div>
    <div class="sidebar-pinned">
      <div class="section-label">OBSERVABILITY</div>
      <div class="sidebar-item" id="obs-recent">Recent Requests</div>
      <div class="sidebar-item" id="obs-sessions">Sessions</div>
      <div class="sidebar-item" id="obs-stats">Stats</div>
    </div>
    <div class="sidebar-footer">
      <div class="sidebar-item" id="item-settings">&#x2699; Settings</div>
    </div>
  </div>
  <div class="panel" id="panel">
    <div class="placeholder">
      &#x2190; 左から項目を選んでください
    </div>
  </div>
</div>
<div class="statusbar">
  <span class="s-ok" id="last-reload">&#x25CF; 未 reload</span>
  <span class="s-sep">|</span>
  <span class="s-cfg" id="cfg-file"></span>
</div>
<script>
(function(){
'use strict';

// HTML エスケープ — API レスポンス由来の値を DOM に挿入する前に必ず通す
function esc(s){const d=document.createElement('div');d.textContent=s??'';return d.innerHTML;}

let cfg=null,cur=null,deny=[];
let browserMode='file',browserCurrent=null;
let modelDiscoveryGeneration=0;

// 表示可否と説明文を UI 全体で共有し、Provider 追加時の条件分岐の散在を防ぐ。
const PROVIDER_CAPABILITIES={
  claude:new Set(['claude','prompt-files','mcp','skills','agents','effort']),
  codex:new Set(['codex','prompt-files','mcp','skills','agents','effort']),
  cursor:new Set(['cursor','prompt-files','mcp','agents','tool-policy','setting-sources']),
  gemini:new Set(['gemini','prompt-files']),
  antigravity:new Set(['antigravity','prompt-files']),
};
// Provider ごとの Prompt Files / MCP 注入の実現方法。注入経路が CLI ごとに異なる
// (フラグ / 初回ターン前置 / 設定ファイル自動検出) ため、挙動を選択時に明示する。
const PROVIDER_NOTES={
  claude:'Prompt Files は system prompt へ追加、MCP は SDK へ直接注入。Skills / Agents / Thinking など全機能が使えます。',
  codex:'Prompt Files / MCP / Skills / Agents / Effort を Codex native 設定へ翻訳します。MCP は stdio / http 対応、sse は非対応です。{{header:...}} は request ごとに解決します。バイナリは codex_bin 明示時を除き SDK 同梱版を使います。',
  cursor:'Cursor SDK 1.x へ MCP / Agents / Tools / Deny / Setting Sources を直接注入します。Prompt Files は新規会話の初回プロンプト先頭に前置します (resume 時は前置なし)。Skill bundle の path 注入は非対応です。',
  gemini:'Prompt Files は新規会話の初回プロンプト先頭に前置します。MCP は workspace または ~/.gemini の settings.json (mcpServers) を gemini CLI が自動検出します (project 設定は workspace trust が必要)。',
  antigravity:'Prompt Files は新規会話の初回プロンプト先頭に前置します (conversation / continue 設定時は前置なし)。MCP は CLI に注入フラグが無く未対応 — 有効なのはグローバル ~/.gemini/config/mcp_config.json のみです (CLI 1.0.0 は project ローカル設定を無視)。',
};
const FIELD_HELP={
  'NAME':'用途: リソースの参照名。既定: なし。適用: 全リソース。注意: preset の runtime_ref から参照されます。',
  'RUNTIME MODEL':'用途: named runtime model 定義を参照。既定: 直接指定。適用: 全 Provider。注意: 選択中は Provider / Model ID が定義値で固定されます。',
  'PROVIDER':'用途: 実行する SDK / CLI を選択。既定: claude。適用: 全 Provider。注意: 選択により表示項目と Model 候補が切り替わります。',
  'MODEL ID':'用途: Provider へ渡すモデル識別子。既定: Provider 既定値。適用: 全 Provider。注意: 候補外の ID も手入力できます。',
  'CWD':'用途: agent の作業ディレクトリ。既定: ~/harness-workspace。適用: 全 Provider。注意: サーバー側のパスです。',
  'BARE':'用途: Claude の設定自動読込を抑制。既定: ON。適用: Claude。注意: 他 Provider では使用されません。',
  'CWD OVERRIDE':'用途: request ごとの cwd 上書きを許可。既定: OFF。適用: 全 Provider。注意: allowed roots と併用してください。',
  'CWD ALLOWED ROOTS':'用途: cwd override の許可範囲。既定: 未指定。適用: 全 Provider。注意: 1 行に 1 path を指定します。',
  'SETTING SOURCES':'用途: Claude 設定の読込元。既定: project。適用: Claude。注意: 空配列は隔離モードです。',
  'THINKING':'用途: Claude の思考モード。既定: SDK 任せ。適用: Claude。注意: enabled は budget が必要です。',
  'EFFORT':'用途: Claude / Codex の推論量。既定: model 既定値。適用: Claude / Codex。注意: 対応値は model ごとに異なり、非対応値は実行時に拒否されます。',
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
  'SKILLS':'用途: Claude skill filter の inline 定義。既定: null。適用: Claude。注意: 個別 Skill resource を推奨します。',
  'AGENTS':'用途: Claude subagent 定義。既定: 空。適用: Claude。注意: 個別 agent resource を推奨します (inline は JSON object)。',
  'CODEX':'用途: Codex SDK 固有設定 (sandbox / timeout / codex_bin / approval_mode / profile / config)。既定: 空。適用: Codex。注意: model_provider は専用欄 (Codex Endpoint) で編集します。',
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
  const headers={'Content-Type':'application/json'};
  const r=await fetch(path,Object.assign({},opts,{headers:headers}));
  if(!r.ok){
    let msg=r.statusText;
    try{
      const e=await r.json();
      if(e&&e.error&&e.error.message)msg=e.error.message;
      else if(e&&e.detail)msg=typeof e.detail==='string'?e.detail:JSON.stringify(e.detail);
    }catch(e2){}
    throw new Error(msg);
  }
  return r.json();
}

function showErr(msg){
  const b=document.getElementById('err');
  b.textContent='\u26A0 '+msg;b.style.display='flex';
  clearTimeout(b._t);b._t=setTimeout(function(){b.style.display='none';},5000);
}

async function loadConfig(){
  try{
    const data=await Promise.all([api('/admin/config'),api('/admin/settings')]);
    cfg=data[0];cfg.settings=data[1];
    renderSidebar();
    document.getElementById('cfg-file').textContent='config: '+cfg.config_file;
  }catch(e){showErr(e.message);}
}

// ── サイドバーのアコーディオン開閉状態 (localStorage 永続化) ──────
// Discord のチャンネルサイドバー風にセクションを開閉できるようにする。
// プライベートモード等で localStorage が使えない環境でも壊れないよう try/catch で保護する。
const SIDEBAR_COLLAPSE_KEY='harness-admin-sidebar-collapsed';
const SIDEBAR_COLLAPSE_DEFAULTS={
  models:false,runtime_models:false,skills:false,agents:false,mcps:false,prompt_files:false,
};
const SIDEBAR_SECTIONS=[
  {key:'models',type:'model',cfgKey:'models',wrapperId:'section-models',headerId:'section-models-header',countId:'count-models',addBtnId:'add-model-btn',
    onAdd:function(){handleNewModel();}},
  {key:'runtime_models',type:'runtime_model',cfgKey:'runtime_models',wrapperId:'section-runtime-models',headerId:'section-runtime-models-header',countId:'count-runtime-models',addBtnId:'add-runtime-model-btn',
    onAdd:function(){handleNewResource('runtime_model');}},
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

function renderSidebar(){
  const list=document.getElementById('models-list');
  while(list.firstChild)list.removeChild(list.firstChild);
  Object.keys(cfg.models).forEach(function(id){
    const el=document.createElement('div');
    el.className='sidebar-item'+(cur&&cur.id===id&&cur.type==='model'?' active':'');
    el.textContent=id;
    el.addEventListener('click',function(){if(!confirmDiscardChanges())return;selectItem('model',id);});
    list.appendChild(el);
  });
  renderResourceSidebar('skill','skills-list',cfg.skill_definitions||{});
  renderResourceSidebar('agent','agents-list',cfg.agent_definitions||{});
  renderResourceSidebar('runtime_model','runtime-models-list',cfg.runtime_models||{});
  renderResourceSidebar('mcp','mcps-list',cfg.mcps||{});
  renderResourceSidebar('prompt_file','prompt-files-list',cfg.prompt_files||{});
  const defEl=document.getElementById('item-defaults');
  defEl.className='sidebar-item'+(cur&&cur.type==='defaults'?' active':'');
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

function selectItem(type,id){
  stopObsPoll();
  cur={type:type,id:id};
  // 選択項目が閉じたセクション内にある場合は自動で開く (明示的なユーザー操作のときのみ)
  const sectionKey=TYPE_TO_SIDEBAR_SECTION[type];
  if(sectionKey)expandSidebarSection(sectionKey);
  if(type==='settings'){
    renderSettingsForm();
  }else if(type==='skill'||type==='agent'||type==='mcp'||type==='prompt_file'||type==='runtime_model'){
    const resources=cfg[RESOURCE_CONFIG[type].collection]||{};
    renderResourceForm(type,id,resources[id],false);
  }else{
    const p=type==='defaults'?cfg.defaults:cfg.models[id];
    renderForm(type,id,p,false);
  }
  renderSidebar();
}

function renderSettingsForm(){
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
  try{await api('/admin/settings',{method:'PUT',body:JSON.stringify(payload)});await loadConfig();clearDirty();selectItem('settings','settings');}catch(e){showErr(e.message);}
}

function handleNewResource(type){
  if(!confirmDiscardChanges())return;
  cur={type:type,id:'__new__'};
  const blank=type==='skill'?{description:'',plugin:'',skill:''}:type==='agent'?{description:'',prompt:'',tools:null,model:'inherit'}:type==='mcp'?{description:'',server:{}}:type==='runtime_model'?{provider:'claude',model:'',model_provider:null,anthropic_base_url:null,anthropic_auth_token_env:null}:{description:'',path:'',content:''};
  renderResourceForm(type,'',blank,true);
  renderSidebar();
}

function promptDefaultPath(name){
  if(cfg&&cfg.prompt_root)return cfg.prompt_root.replace(/\/$/,'')+'/'+name+'.md';
  const configPath=(cfg&&cfg.config_file)||'config.yml';
  const slash=Math.max(configPath.lastIndexOf('/'),configPath.lastIndexOf('\\'));
  const dir=slash>=0?configPath.slice(0,slash):'.';
  return (dir==='.'?'':dir+'/')+'prompts/'+name+'.md';
}

const RESOURCE_CONFIG={skill:{collection:'skill_definitions',base:'/admin/skills',label:'Skill'},agent:{collection:'agent_definitions',refsField:'agent_refs',base:'/admin/agents',label:'agent'},mcp:{collection:'mcps',refsField:'mcp_refs',base:'/admin/mcps',label:'MCP'},runtime_model:{collection:'runtime_models',refsField:'runtime_ref',base:'/admin/runtime-models',label:'runtime model'},prompt_file:{collection:'prompt_files',refsField:'prompt_file_refs',base:'/admin/prompt-files',label:'prompt file'}};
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

function handleResourceClone(type){
  if(type!=='runtime_model'||!cur||cur.type!==type)return;
  if(!confirmDiscardChanges())return;
  const resources=cfg&&cfg.runtime_models?cfg.runtime_models:{};
  const src=resources[cur.id];
  if(!src){showErr('複製元の runtime model が見つかりません');return;}
  const cloned=JSON.parse(JSON.stringify(src));
  const baseName=cur.id+'-copy';
  let newName=baseName;
  let n=2;
  while(resources[newName]){newName=baseName+n;n++;}
  cur={type:type,id:'__new__',cloneResource:cloned};
  renderResourceForm(type,'',cloned,true);
  const name=document.getElementById('resource-name');
  if(name)name.value=newName;
  renderSidebar();
  markDirty();
}

function renderResourceForm(type,id,resource,isNew){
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
  title.value=isNew?'':id;title.placeholder=type==='runtime_model'?'daily-coding':resourceLabel(type)+' name';title.readOnly=!isNew&&type!=='prompt_file'&&type!=='mcp'&&type!=='runtime_model'&&type!=='agent';title.addEventListener('input',function(){type==='prompt_file'?markPromptDefinitionDirty():markDirty();if(type==='prompt_file'&&document.getElementById('resource-path')&&!document.getElementById('resource-path').dataset.edited)document.getElementById('resource-path').value=promptDefaultPath(title.value.trim());});
  if(type==='runtime_model'){
    const titleGroup=document.createElement('div');titleGroup.appendChild(mkLabel('NAME'));titleGroup.appendChild(title);titleGroup.appendChild(mkHelp('preset 側から runtime_ref で参照する名前です。モデル更新時はこの定義を 1 箇所書き換えるだけで、参照する全 preset に反映されます。'));header.appendChild(titleGroup);
  }else header.appendChild(title);
  const buttons=document.createElement('div');buttons.className='btn-group';
  const cancel=document.createElement('button');cancel.className='btn btn-cancel';cancel.textContent='キャンセル';cancel.addEventListener('click',handleCancel);buttons.appendChild(cancel);
  const save=document.createElement('button');save.className='btn btn-save';save.textContent=type==='prompt_file'?'定義を保存':'保存';save.addEventListener('click',function(){handleResourceSave(type);});buttons.appendChild(save);
  if(type==='prompt_file'){
    const contentSave=document.createElement('button');contentSave.className='btn btn-save';contentSave.id='prompt-content-save';contentSave.textContent='本文を保存';contentSave.addEventListener('click',handlePromptContentSave);buttons.appendChild(contentSave);
  }
  if(!isNew){
    const del=document.createElement('button');del.className='btn btn-delete';del.textContent='削除';del.addEventListener('click',function(){handleResourceDelete(type);});buttons.appendChild(del);
    if(type==='runtime_model'){const clone=document.createElement('button');clone.className='btn btn-cancel';clone.textContent='複製';clone.addEventListener('click',function(){handleResourceClone(type);});buttons.appendChild(clone);}
  }
  header.appendChild(buttons);
  const grid=document.createElement('div');grid.className='fields-grid'+(type==='runtime_model'?' model-fields-grid':'');if(type!=='runtime_model')grid.appendChild(mkSection(resourceLabel(type)));
  let runtimeModelTargets=null;
  if(type!=='runtime_model'){
    const descBlock=mkBlock(true);descBlock.appendChild(mkLabel('DESCRIPTION'));const desc=document.createElement('input');desc.className='field-input';desc.id='resource-description';desc.value=data.description||'';desc.addEventListener('input',type==='prompt_file'?markPromptDefinitionDirty:markDirty);descBlock.appendChild(desc);grid.appendChild(descBlock);
  }
  if(type==='skill'){
    [['PLUGIN PATH','resource-plugin',data.plugin||''],['SKILL NAME','resource-skill',data.skill||'']].forEach(function(item){const b=mkBlock(false);b.appendChild(mkLabel(item[0]));const input=document.createElement('input');input.className='field-input';input.id=item[1];input.value=item[2];input.addEventListener('input',markDirty);b.appendChild(input);grid.appendChild(b);});
  }else if(type==='agent'){
    const pb=mkBlock(true);pb.appendChild(mkLabel('PROMPT'));const prompt=document.createElement('textarea');prompt.className='field-input';prompt.id='resource-agent-prompt';prompt.value=data.prompt||'';prompt.addEventListener('input',function(){autoResizeTextarea(prompt);markDirty();});pb.appendChild(prompt);pb.appendChild(mkHelp('subagent へ渡す system prompt です。'));grid.appendChild(pb);
    const tb=mkBlock(false);tb.appendChild(mkLabel('TOOLS (JSON)'));const tools=document.createElement('textarea');tools.className='field-input';tools.id='resource-agent-tools';tools.value=JSON.stringify(data.tools===undefined?null:data.tools,null,2);tools.addEventListener('input',function(){autoResizeTextarea(tools);markDirty();});tb.appendChild(tools);tb.appendChild(mkHelp('null なら親の tool 構成を継承します。["Read","Grep"] のように列挙すると絞り込めます。'));grid.appendChild(tb);
    const mb=mkBlock(false);mb.appendChild(mkLabel('MODEL'));const model=document.createElement('select');model.className='field-input';model.id='resource-agent-model';[['inherit','inherit (親と同じ)'],['haiku','haiku'],['sonnet','sonnet'],['opus','opus']].forEach(function(option){const el=document.createElement('option');el.value=option[0];el.textContent=option[1];model.appendChild(el);});model.value=data.model||'inherit';model.addEventListener('change',markDirty);mb.appendChild(model);grid.appendChild(mb);
  }else if(type==='mcp'){
    const b=mkBlock(true);b.appendChild(mkLabel('MCP SERVER (JSON)'));const editor=document.createElement('textarea');editor.className='field-input mcp-server-editor';editor.id='resource-server';editor.value=JSON.stringify(data.server||{},null,2);editor.addEventListener('input',function(){resizeMcpServerEditor(editor);markDirty();});b.appendChild(editor);grid.appendChild(b);
  }else if(type==='runtime_model'){
    runtimeModelTargets={listId:'runtime-model-options',statusId:'runtime-model-source',providerId:'resource-runtime-provider',inputId:'resource-runtime-model',pickId:'runtime-model-mode-pick',manualId:'runtime-model-mode-manual',codexBaseUrlId:'resource-runtime-mp-base-url',codexApiKeyEnvId:'resource-runtime-mp-env-key',claudeBaseUrlId:'resource-runtime-anthropic-base-url',claudeApiKeyEnvId:'resource-runtime-auth-token-env'};
    grid.appendChild(mkSection('Provider & Model'));
    const providerBlock=mkBlock(false);providerBlock.appendChild(mkLabel('PROVIDER'));const provider=document.createElement('select');provider.className='field-input';provider.id='resource-runtime-provider';[['claude','Claude Agent SDK'],['codex','Codex SDK'],['cursor','Cursor SDK'],['gemini','Gemini CLI'],['antigravity','Antigravity CLI']].forEach(function(option){const el=document.createElement('option');el.value=option[0];el.textContent=option[1];provider.appendChild(el);});provider.value=data.provider||'claude';provider.addEventListener('change',function(){applyRuntimeProviderFields(provider.value);loadProviderModels(provider.value,false,runtimeModelTargets);markDirty();});providerBlock.appendChild(provider);providerBlock.appendChild(mkHelp('実行基盤を選びます。この定義を参照した preset の表示項目も、この provider に合わせて切り替わります。'));grid.appendChild(providerBlock);

    const modelBlock=mkBlock(false);modelBlock.appendChild(mkLabel('MODEL ID'));
    const modelRow=document.createElement('div');modelRow.className='field-inline';
    const modelCombo=document.createElement('div');modelCombo.className='model-combobox';
    const model=document.createElement('input');model.className='field-input';model.id='resource-runtime-model';model.type='text';model.placeholder='候補から選択、または Model ID を手入力';model.value=data.model||'';model.setAttribute('autocomplete','off');model.setAttribute('spellcheck','false');model.addEventListener('input',markDirty);
    const modelOptions=document.createElement('div');modelOptions.className='model-options-panel hidden';modelOptions.id='runtime-model-options';modelOptions.setAttribute('role','listbox');modelOptions.setAttribute('aria-label','利用可能モデル');
    modelCombo.appendChild(model);modelCombo.appendChild(modelOptions);initializeModelCombobox(model,modelOptions,runtimeModelTargets);
    const refreshModels=document.createElement('button');refreshModels.className='add-btn';refreshModels.type='button';refreshModels.textContent='↻';refreshModels.title='利用可能モデルを再取得';refreshModels.addEventListener('click',function(){loadProviderModels(provider.value,true,runtimeModelTargets);});
    modelRow.appendChild(modelCombo);modelRow.appendChild(refreshModels);modelBlock.appendChild(modelRow);
    const modelMode=document.createElement('div');modelMode.className='toggle-group';modelMode.style.marginTop='8px';
    const modelPick=document.createElement('button');modelPick.className='tbtn model-mode-btn active';modelPick.id='runtime-model-mode-pick';modelPick.textContent='候補から選択';modelPick.addEventListener('click',function(){setModelInputMode('pick',runtimeModelTargets);});
    const modelManual=document.createElement('button');modelManual.className='tbtn model-mode-btn';modelManual.id='runtime-model-mode-manual';modelManual.textContent='手入力';modelManual.addEventListener('click',function(){setModelInputMode('manual',runtimeModelTargets);});
    modelMode.appendChild(modelPick);modelMode.appendChild(modelManual);modelBlock.appendChild(modelMode);
    const modelSource=document.createElement('div');modelSource.className='model-source';modelSource.id='runtime-model-source';modelSource.textContent='候補を取得しています…';modelBlock.appendChild(modelSource);
    modelBlock.appendChild(mkHelp('候補にない ID も入力できます。候補取得の失敗は保存を妨げません。'));grid.appendChild(modelBlock);

    const modelProvider=data.model_provider;
    let modelProviderId='',modelProviderBaseUrl='',modelProviderEnvKey='';
    if(typeof modelProvider==='string'){modelProviderId=modelProvider;}
    else if(modelProvider&&typeof modelProvider==='object'){modelProviderId=modelProvider.id||'';modelProviderBaseUrl=modelProvider.base_url||'';modelProviderEnvKey=modelProvider.env_key||'';}
    const codexSection=mkSection('Codex Endpoint');grid.appendChild(codexSection);
    const codexBlock=mkBlock(true);codexBlock.id='runtime-model-codex-fields';
    [['ENDPOINT PROVIDER ID','resource-runtime-mp-id',modelProviderId,'custom (または config.toml 定義済み provider の id)'],['ENDPOINT BASE URL','resource-runtime-mp-base-url',modelProviderBaseUrl,'http://localhost:4000/v1 (空 = OpenAI 既定 / サブスク)'],['ENDPOINT ENV KEY','resource-runtime-mp-env-key',modelProviderEnvKey,'API キーを読む環境変数名 (省略可)']].forEach(function(item){const label=mkLabel(item[0]);if(codexBlock.childNodes.length)label.style.marginTop='12px';codexBlock.appendChild(label);const input=document.createElement('input');input.className='field-input';input.id=item[1];input.type='text';input.value=item[2];input.placeholder=item[3];input.addEventListener('input',markDirty);if(item[1]!=='resource-runtime-mp-id')input.addEventListener('change',function(){if(provider.value==='codex')loadProviderModels(provider.value,false,runtimeModelTargets);});codexBlock.appendChild(input);});
    codexBlock.appendChild(mkHelp('BASE URL を指定すると model_provider 定義として注入されます (wire_api は responses 固定 — chat は codex 0.144 で廃止)。ID だけ指定した場合は config.toml 定義済み provider の選択になります。課金はサブスク枠ではなく指定 endpoint 側の API キーになります。preset 側で model_provider を明示した場合はそちらが優先されます。'));grid.appendChild(codexBlock);

    const claudeSection=mkSection('Claude Endpoint');grid.appendChild(claudeSection);
    const claudeBlock=mkBlock(true);claudeBlock.id='runtime-model-claude-fields';
    [['ANTHROPIC BASE URL','resource-runtime-anthropic-base-url',data.anthropic_base_url||'','https://proxy.example/v1 (空 = Settings の既定)'],['AUTH TOKEN ENV','resource-runtime-auth-token-env',data.anthropic_auth_token_env||'','MYPROXY_TOKEN (API キーを読む環境変数名)']].forEach(function(item){const label=mkLabel(item[0]);if(claudeBlock.childNodes.length)label.style.marginTop='12px';claudeBlock.appendChild(label);const input=document.createElement('input');input.className='field-input';input.id=item[1];input.type='text';input.value=item[2];input.placeholder=item[3];input.addEventListener('input',markDirty);input.addEventListener('change',function(){if(provider.value==='claude')loadProviderModels(provider.value,false,runtimeModelTargets);});claudeBlock.appendChild(input);});claudeBlock.appendChild(mkHelp('Settings 画面の一括設定より優先されます。token の秘密値は .env 側に置き、ここには環境変数名だけを書きます。未定義の環境変数名は実行時エラーになります。'));grid.appendChild(claudeBlock);
    const unsupported=mkHelp('この provider には runtime model 定義で指定できる endpoint 固有設定がありません。');unsupported.id='runtime-model-unsupported-fields';grid.appendChild(unsupported);
    function applyRuntimeProviderFields(value){codexSection.classList.toggle('hidden',value!=='codex');codexBlock.classList.toggle('hidden',value!=='codex');claudeSection.classList.toggle('hidden',value!=='claude');claudeBlock.classList.toggle('hidden',value!=='claude');unsupported.classList.toggle('hidden',value==='codex'||value==='claude');}
    applyRuntimeProviderFields(provider.value);
  }else{
    const pathBlock=mkBlock(true);pathBlock.appendChild(mkLabel('MANAGED PATH'));const path=document.createElement('input');path.className='field-input';path.id='resource-path';path.value=data.path||promptDefaultPath(isNew?'':id);path.dataset.edited=isNew?'':'true';path.addEventListener('input',function(){path.dataset.edited='true';markPromptDefinitionDirty();});pathBlock.appendChild(path);pathBlock.appendChild(mkHelp('本文保存先。外部 path は backend が拒否します。'));grid.appendChild(pathBlock);
    const contentBlock=mkBlock(true);contentBlock.appendChild(mkLabel('CONTENT'));const content=document.createElement('textarea');content.className='field-input';content.id='resource-content';content.placeholder='prompt の本文';content.value=data.content||'';content.addEventListener('input',function(){autoResizeTextarea(content);markPromptContentDirty();promptContentStale=false;});contentBlock.appendChild(content);const status=document.createElement('div');status.className='field-help';status.id='prompt-content-status';status.textContent='本文を保存すると backend の managed path へ送信します。外部 path は backend に拒否されます。';contentBlock.appendChild(status);grid.appendChild(contentBlock);autoResizeTextarea(content);
  }
  while(panel.firstChild)panel.removeChild(panel.firstChild);panel.appendChild(header);panel.appendChild(grid);
  if(type==='runtime_model')loadProviderModels(document.getElementById('resource-runtime-provider').value,false,runtimeModelTargets);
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

function handleNewModel(){
  if(!confirmDiscardChanges())return;
  cur={type:'new',id:'__new__'};
  renderForm('model','',{provider:'claude',model:null,bare:true,cwd:'~/harness-workspace',cwd_allowed_roots:null,deny:[],mcp_servers:{},memory_enabled:false,memory_force:false,memory_source:null,memory_channel:null,memory_sender:null,fixed_conversation_key:null,thinking:null,thinking_budget_tokens:null,effort:null,allow_cwd_override:false,setting_sources:null,plugins:[],skills:null,agents:{},codex:{},cursor:{},gemini:{},antigravity:{}},true);
  renderSidebar();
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
}

function renderForm(type,id,p,isNew){
  deny=(p.deny||[]).slice();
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

  // Provider を先に確定すると、後続の候補と設定項目を runtime に合わせて絞り込める。
  grid.appendChild(mkSection('Provider & Model'));
  const runtimeBlock=mkBlock(true);runtimeBlock.classList.add('provider-card');runtimeBlock.appendChild(mkLabel('RUNTIME MODEL (individual)'));
  const runtimeSelect=document.createElement('select');runtimeSelect.className='field-input';runtimeSelect.id='f-runtime-ref';
  const directRuntime=document.createElement('option');directRuntime.value='';directRuntime.textContent='— 直接指定 —';runtimeSelect.appendChild(directRuntime);
  Object.keys((cfg&&cfg.runtime_models)||{}).forEach(function(name){const option=document.createElement('option');option.value=name;option.textContent=name;runtimeSelect.appendChild(option);});
  runtimeSelect.value=p.runtime_ref||'';runtimeBlock.appendChild(runtimeSelect);runtimeBlock.appendChild(mkHelp('選択時は定義側の Provider / Model ID / Endpoint を使用するため、個別指定欄を省略します。'));grid.appendChild(runtimeBlock);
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
    const definition=((cfg&&cfg.runtime_models)||{})[runtimeSelect.value];
    return definition?definition.provider:providerSelect.value;
  }
  function applyRuntimeRefSelection(markChanged){
    const definition=((cfg&&cfg.runtime_models)||{})[runtimeSelect.value];
    const usesRuntimeModel=!!definition;
    providerSelect.disabled=!!definition;mi.disabled=!!definition;
    if(definition){providerSelect.value=definition.provider;mi.value=definition.model;}
    const provider=effectivePresetProvider();
    applyProviderVisibility(provider);
    providerBlock.classList.toggle('hidden',usesRuntimeModel);
    mb.classList.toggle('hidden',usesRuntimeModel);
    codexEndpointSection.classList.toggle('hidden',usesRuntimeModel||provider!=='codex');
    cmpb.classList.toggle('hidden',usesRuntimeModel||provider!=='codex');
    if(!usesRuntimeModel)loadProviderModels(provider);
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
  cmpb.appendChild(mkHelp('BASE URL を指定すると model_provider 定義として注入されます（wire_api は responses 固定 — chat は codex 0.144 で廃止）。ID だけ指定した場合は config.toml 定義済み provider の選択になります。runtime model 定義にも model_provider がある場合、ここに入力した preset 側の値が優先されます。'));
  grid.appendChild(cmpb);

  grid.appendChild(mkSection('Runtime Defaults'));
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
  [['','(default)'],['low','low'],['medium','medium'],['high','high'],['xhigh','xhigh'],['max','max']]
    .forEach(function(opt){const o=document.createElement('option');o.value=opt[0];o.textContent=opt[1];efs.appendChild(o);});
  efs.value=p.effort||'';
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
  // codex.model_provider は専用欄 (Codex Endpoint) が single source of truth なので、
  // JSON textarea 側の表示・編集対象からは除外する。
  const codexJsonValue=(function(){
    const rest=Object.assign({},p.codex||{});
    delete rest.model_provider;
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
    ta.value=JSON.stringify(name==='codex'?codexJsonValue:(p[name]===undefined?(name==='skills'?null:(name==='plugins'?[]:{})):p[name]),null,2);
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
  autoResizeTextarea(document.getElementById('f-gemini-config'));
  autoResizeTextarea(document.getElementById('f-antigravity-config'));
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
    option.addEventListener('click',function(){input.value=item.id;markDirty();closeModelOptions(list,input);input.focus();});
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
    renderModelOptions(list,input);
    status.textContent=(data.warning?'⚠ '+data.warning:'取得元: '+(data.source||'unknown'));
  }catch(err){
    const currentProvider=(document.getElementById(providerId)||{}).value;
    const currentContext=modelDiscoveryContext(provider,targets);
    if(generation!==modelDiscoveryGeneration||currentProvider!==provider||currentContext.baseUrl!==context.baseUrl||currentContext.apiKeyEnv!==context.apiKeyEnv)return;
    status.textContent='⚠ 候補を取得できません: '+err.message+'。手入力は利用できます。';
  }
}

function applyProviderVisibility(provider){
  const capabilities=PROVIDER_CAPABILITIES[provider]||new Set();
  const note=document.getElementById('provider-behavior-note');
  if(note)note.textContent=PROVIDER_NOTES[provider]||'';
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
    const res=await fetch('/admin/browse?path='+encodeURIComponent(path));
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
  // codex.model_provider の合成に既存 preset の object 定義 (wire_api 明示や http_headers 等、
  // API 経由でのみ設定された未知キー) を参照するため、preset 本体より先に解決しておく。
  const existing=cur&&cur.type==='model'&&cfg&&cfg.models?cfg.models[cur.id]:(cur&&cur.type==='defaults'&&cfg?cfg.defaults:(cur&&cur.type==='new'?cur.clonePreset:null));
  const preset={
    provider:(document.getElementById('f-provider')||{}).value||'claude',
    model:document.getElementById('f-model').value.trim()||null,
    runtime_ref:((document.getElementById('f-runtime-ref')||{}).value||'').trim()||null,
    bare:!!(document.getElementById('bare-on')&&document.getElementById('bare-on').classList.contains('active')),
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
      const codexBase=parseJsonField('f-codex-config',{});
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
    cursor:parseJsonField('f-cursor-config',{}),
    gemini:parseJsonField('f-gemini-config',{}),
    antigravity:parseJsonField('f-antigravity-config',{}),
  };
  // UI 未提供の advanced field も、既存 preset の編集で消さないよう保持する。
  // 専用 UI を追加するまで API 経由でのみ変更可能とし、PM の認証境界を守る。(existing は preset 定義より前で解決済み)
  if(existing){
    ['timeout_seconds','permission_mode','required_request_headers','anthropic_base_url','anthropic_auth_token_env'].forEach(function(key){
      if(Object.prototype.hasOwnProperty.call(existing,key))preset[key]=existing[key];
    });
  }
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
        await api('/admin/models',{method:'POST',body:JSON.stringify({model_id:newKey,preset:p})});
        await api('/admin/models/'+encodeURIComponent(sourceId),{method:'DELETE'});
        delete cfg.models[sourceId];
        cfg.models[newKey]=p;
        shouldClear=isCurrentItem(sourceType,sourceId);if(shouldClear)cur={type:'model',id:newKey};
      }else{
        await api('/admin/models/'+encodeURIComponent(sourceId),{method:'PUT',body:JSON.stringify(p)});
        cfg.models[sourceId]=p;shouldClear=isCurrentItem(sourceType,sourceId);
      }
    }
    if(shouldClear)clearDirty();
    renderSidebar();
  }catch(e){showErr(e.message);}
}

async function handleResourceSave(type){
  const name=(document.getElementById('resource-name')||{}).value.trim();
  if(!name){showErr(resourceLabel(type)+' name を入力してください');return;}
  // 本文 PUT が参照する path を途中で切り替えないよう、prompt 定義は保存完了後に更新する。
  if(type==='prompt_file'&&promptContentSaveInFlight){showErr('prompt の本文を保存中です。完了後に定義を保存してください');return;}
  const existingRuntime=type==='runtime_model'?(cur.id==='__new__'?cur.cloneResource:((cfg.runtime_models||{})[cur.id])):null;
  let definition=type==='runtime_model'?{}:{description:((document.getElementById('resource-description')||{}).value||'').trim()};
  try{
    if(type==='skill'){
      definition.plugin=document.getElementById('resource-plugin').value.trim();
      definition.skill=document.getElementById('resource-skill').value.trim();
    }else if(type==='agent'){
      definition.prompt=document.getElementById('resource-agent-prompt').value;
      definition.tools=JSON.parse(document.getElementById('resource-agent-tools').value||'null');
      definition.model=document.getElementById('resource-agent-model').value;
    }else if(type==='mcp'){
      definition.server=JSON.parse(document.getElementById('resource-server').value||'{}');
    }else if(type==='runtime_model'){
      definition.provider=document.getElementById('resource-runtime-provider').value;
      definition.model=document.getElementById('resource-runtime-model').value.trim();
      if(definition.provider==='codex'){
        const mpId=document.getElementById('resource-runtime-mp-id').value.trim();
        const mpBaseUrl=document.getElementById('resource-runtime-mp-base-url').value.trim();
        const mpEnvKey=document.getElementById('resource-runtime-mp-env-key').value.trim();
        if(mpBaseUrl){
          const existingMp=existingRuntime&&existingRuntime.model_provider&&typeof existingRuntime.model_provider==='object'?existingRuntime.model_provider:{};
          definition.model_provider=Object.assign({},existingMp,{id:mpId||'custom',base_url:mpBaseUrl});
          if(mpEnvKey)definition.model_provider.env_key=mpEnvKey;else delete definition.model_provider.env_key;
        }
        else if(mpId)definition.model_provider=mpId;
      }else if(definition.provider==='claude'){
        const baseUrl=document.getElementById('resource-runtime-anthropic-base-url').value.trim();
        const tokenEnv=document.getElementById('resource-runtime-auth-token-env').value.trim();
        if(baseUrl)definition.anthropic_base_url=baseUrl;
        if(tokenEnv)definition.anthropic_auth_token_env=tokenEnv;
      }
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
    if(isCurrentItem(type,sourceId)){cur=null;clearDirty();const panel=document.getElementById('panel');while(panel.firstChild)panel.removeChild(panel.firstChild);const ph=document.createElement('div');ph.className='placeholder';ph.textContent='← 左から項目を選んでください';panel.appendChild(ph);}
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
    cur=null;
    const panel=document.getElementById('panel');
    while(panel.firstChild)panel.removeChild(panel.firstChild);
    const ph=document.createElement('div');ph.className='placeholder';ph.textContent='← 左から項目を選んでください';
    panel.appendChild(ph);
    clearDirty();
    renderSidebar();
  }catch(e){showErr(e.message);}
}

function handleCancel(){
  clearDirty();
  if(cur&&cur.type!=='new'&&cur.id!=='__new__'){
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
  if(!confirmDiscardChanges())return;
  try{
    await api('/admin/reload',{method:'POST'});
    document.getElementById('last-reload').textContent='\u25CF 最終 reload: '+new Date().toLocaleString('ja-JP');
    await loadConfig();
    if(cur&&cur.type!=='new'&&cur.id!=='__new__')selectItem(cur.type,cur.id);
    clearDirty();
  }catch(e){showErr(e.message);}
}

document.getElementById('reload-btn').addEventListener('click',handleReload);
document.getElementById('item-defaults').addEventListener('click',function(){
  if(!confirmDiscardChanges())return;
  stopObsPoll();selectItem('defaults','defaults');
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
    renderInteractions(data.items||[]);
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
  thead.appendChild(makeHeaderRow(['Time','Source','Model','Status','Prompt','Activity','Tokens','Duration']));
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

async function selectInteractionDetail(id){
  stopInteractionEvents();
  activeInteractionId=id;
  try{
    const results=await Promise.all([
      api('/admin/interactions/'+id),
      api('/admin/interactions/'+id+'/events')
    ]);
    const it=results[0];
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
      return 'request_id: '+detail.request_id+'\n'+
        'session_event: '+(detail.session_event||'')+'\n'+
        'streamed: '+detail.streamed+'\n'+
        'received_at: '+detail.received_at+'\n'+
        'completed_at: '+(detail.completed_at||'')+'\n'+
        'duration_ms: '+(detail.duration_ms||'')+'\n'+
        'tokens: '+(detail.tokens_source==='estimated'?'~':'')+
          (detail.tokens_in||0)+' in / '+(detail.tokens_out||0)+' out';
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
  }catch(e){showErr(e.message);}
}

function closeDrawer(){
  stopInteractionEvents();
  activeInteractionId=null;
  document.getElementById('obs-drawer-overlay').classList.remove('open');
  document.getElementById('obs-drawer').classList.remove('open');
}

async function loadSessions(){
  try{
    const data=await api('/admin/sessions?limit=50');
    renderSessions(data.items||[]);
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

async function openSessionView(key,sessionId,provider){
  stopObsPoll();
  try{
    let url='/admin/sessions/'+encodeURIComponent(key);
    if(sessionId)url+='?runtime_session_id='+encodeURIComponent(sessionId);
    if(provider)url+=(sessionId?'&':'?')+'provider='+encodeURIComponent(provider);
    const data=await api(url);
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
    back.addEventListener('click',function(){
      cur={type:'obs',id:'sessions'};
      clearActive();document.getElementById('obs-sessions').classList.add('active');
      loadSessions();
    });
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
      meta.textContent='tokens: '+prefix+inT+' in / '+prefix+outT+' out, session_event: '+(t.session_event||'');
      asstBlk.appendChild(meta);

      panel.appendChild(asstBlk);
    });
  }catch(e){showErr(e.message);}
}

document.getElementById('obs-sessions').addEventListener('click',function(){
  if(!confirmDiscardChanges())return;
  clearActive();this.classList.add('active');cur={type:'obs',id:'sessions'};
  stopObsPoll();
  closeDrawer();
  loadSessions();
  obsPollHandle=setInterval(loadSessions,5000);
});

async function loadStats(){
  try{
    const s=await api('/admin/stats');
    renderStats(s);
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

document.getElementById('obs-stats').addEventListener('click',function(){
  if(!confirmDiscardChanges())return;
  clearActive();this.classList.add('active');cur={type:'obs',id:'stats'};
  stopObsPoll();
  closeDrawer();
  loadStats();
  obsPollHandle=setInterval(loadStats,10000);
});

document.getElementById('obs-drawer-close').addEventListener('click',closeDrawer);
document.getElementById('obs-drawer-overlay').addEventListener('click',closeDrawer);

document.getElementById('obs-recent').addEventListener('click',function(){
  if(!confirmDiscardChanges())return;
  clearActive();this.classList.add('active');cur={type:'obs',id:'recent'};
  stopObsPoll();
  closeDrawer();
  loadInteractions();
  obsPollHandle=setInterval(loadInteractions,5000);
});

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

loadConfig();
})();
</script>
</body>
</html>"""


@router.get("/admin/ui", response_class=HTMLResponse, include_in_schema=False)
async def admin_ui():
    """管理 Web UI を返す。認証は JS 側で行うため、このエンドポイント自体は認証不要。"""
    return _HTML
