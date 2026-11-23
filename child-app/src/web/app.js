'use strict';

let token = '';
const byId = (id) => document.getElementById(id);
const connectionLabels = {
  connected: '接続済み',
  trying: '接続を試行中',
  waiting: '再接続を待っています',
  unregistered: '登録が必要です',
  stopped: '接続停止',
};
const connectionTones = { connected: 'positive', trying: 'warning', waiting: 'warning', stopped: 'negative' };
const providers = {
  claude: ['Anthropic', 'claude'],
  codex: ['OpenAI', 'openai'],
  antigravity: ['Google', 'google'],
  cursor: ['Cursor', 'cursor'],
  grok: ['xAI', 'xai'],
};
let initialPage = 'status';
let revision;
let settingsRevision;
let policyDirty = false;
let policyBusy = false;
let codexSandboxMax;
let idleBusy = false;
let closed = false;
let heartbeatTimer;

function message(id, text = '', error = false) {
  const target = byId(id);
  target.textContent = text ?? '';
  target.toggleAttribute('data-error', error);
}

function stopHeartbeat() {
  clearInterval(heartbeatTimer);
  heartbeatTimer = undefined;
}

function closeSession() {
  token = '';
  closed = true;
  stopHeartbeat();
  document.querySelectorAll('main button, main input, main textarea').forEach((control) => {
    control.disabled = true;
  });
}

function disconnected() {
  closeSession();
  byId('closed').hidden = false;
}

async function request(path, data) {
  const headers = token ? { Authorization: `Bearer ${token}` } : {};
  let response;
  try {
    response = await fetch(`/api/${path}`, data === undefined ? { headers, credentials: 'omit' } : {
      method: 'POST',
      credentials: 'omit',
      headers: { ...headers, 'Content-Type': 'application/json' },
      body: JSON.stringify(data),
    });
  } catch {
    if (!closed) disconnected();
    throw new Error('設定画面との接続が切れました。');
  }
  if (response.status === 401 && !closed) disconnected();
  const result = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(result.error || `操作に失敗しました (HTTP ${response.status})。`);
  return result;
}

async function openSession() {
  const code = location.hash.slice(1);
  history.replaceState(null, '', location.pathname);
  if (!code) {
    disconnected();
    return;
  }
  try {
    const session = await request('session', { code });
    token = session.token;
    initialPage = session.start_page;
  } catch (error) {
    disconnected();
    message('status-message', error.message, true);
  }
}

async function api(path, data) {
  await sessionReady;
  if (!token) throw new Error('新しい設定 URL で開き直してください。');
  return request(path, data);
}

async function operate(id, target, task) {
  message(id);
  if (target) target.disabled = true;
  try {
    await task();
  } catch (error) {
    message(id, error.message, true);
  } finally {
    if (target && !closed) target.disabled = false;
  }
}

function show(id, value) {
  byId(id).textContent = value ?? '';
  byId(id).hidden = value == null;
}

function renderStatus(result) {
  const link = result.link;
  message('connection', connectionLabels[link.connection]);
  byId('connection-dot').className = `dot ${connectionTones[link.connection] || ''}`;
  show('host', link.host);
  byId('last-error').hidden = !link.error;
  message('error-text', link.error);
  byId('applying-policy').hidden = !link.applying_policy;

  message('runner', link.runner ? '起動中' : '休止中');
  byId('runner-dot').className = link.runner ? 'dot positive' : 'dot';
  byId('work').hidden = !link.work;
  message('work-count', link.work);
  const memory = result.runner_bytes == null
    ? null
    : `${(result.runner_bytes / 1048576).toFixed(1)} MiB`;
  byId('memory').className = memory ? 'mono' : '';
  show('memory', link.runner ? (memory ?? 'メモリを取得できません') : null);

  message('version', result.version);
  byId('host-version-label').hidden = !link.host_version;
  show('host-version', link.host_version);
  message('interrupt-hint', link.work
    ? `再起動や停止を行うと、実行中・起動待ちの仕事 ${link.work} 件が中断されます。`
    : '');
  return link;
}

async function refreshStatus() {
  return renderStatus(await api('status'));
}

function updateHeartbeat() {
  stopHeartbeat();
  if (closed || !token || document.visibilityState !== 'visible') return;
  const heartbeat = () => refreshStatus().catch((error) => message('status-message', error.message, true));
  heartbeatTimer = setInterval(heartbeat, 60_000);
  heartbeat();
}

async function confirmInterruption() {
  const link = await refreshStatus();
  if (!link.work) return false;
  return window.confirm(`実行中・起動待ちの仕事 ${link.work} 件を中断して続けますか？`) ? true : null;
}

function field(text, value = '', { password = false, required = false, mono = false } = {}) {
  const label = document.createElement('label');
  label.className = 'field';
  const title = document.createElement('span');
  title.className = 'field-label';
  title.textContent = text;
  const input = document.createElement('input');
  input.className = mono ? 'input input-mono' : 'input';
  if (password) input.type = 'password';
  input.value = value;
  input.required = required;
  input.spellcheck = false;
  label.append(title, input);
  return { label, input };
}

function button(text, handler) {
  const element = document.createElement('button');
  element.type = 'button';
  element.className = 'btn btn-sm';
  element.textContent = text;
  element.addEventListener('click', handler);
  return element;
}

function listRow(container, fields, className = 'input-row') {
  const row = document.createElement('div');
  row.className = className;
  row.append(...fields, button('削除', () => {
    row.remove();
    policyDirty = true;
  }));
  container.append(row);
  return row;
}

function addText(container, label, value = '', options = {}) {
  const control = field(label, value, options);
  listRow(container, [control.label]);
  return control.input;
}

function addEnvironment(container, name = '', value = '') {
  const key = field('変数名', name, { required: true, mono: true });
  const secret = field('値', value, { password: true });
  const row = listRow(container, [key.label, secret.label]);
  const reveal = button('表示', () => {
    secret.input.type = secret.input.type === 'password' ? 'text' : 'password';
    reveal.textContent = secret.input.type === 'password' ? '表示' : '隠す';
  });
  row.insertBefore(reveal, row.lastElementChild);
  return key.input;
}

function addMcp(name = '', entry = { args: [] }) {
  const card = document.createElement('fieldset');
  card.className = 'card card-body mcp-entry';
  const legend = document.createElement('legend');
  legend.className = 'row-title';
  legend.textContent = name || 'MCP';
  const nameField = field('名前', name, { required: true });
  nameField.input.addEventListener('input', () => { legend.textContent = nameField.input.value || 'MCP'; });
  nameField.input.pattern = String.raw`[A-Za-z0-9_.\-]{1,64}`;
  nameField.input.title = '半角英数字、_、.、- を使って 1〜64 文字で入力してください。';
  const command = field('コマンド', entry.command, { required: true, mono: true });
  const description = field('説明', entry.description || '');
  const args = document.createElement('div');
  const env = document.createElement('div');
  args.className = env.className = 'form';
  for (const arg of entry.args || []) addText(args, '引数', arg);
  for (const [key, value] of Object.entries(entry.env || {})) addEnvironment(env, key, value);
  const addArg = button('引数を追加', () => {
    addText(args, '引数').focus();
    policyDirty = true;
  });
  const addEnv = button('環境変数を追加', () => {
    addEnvironment(env).focus();
    policyDirty = true;
  });
  const actions = document.createElement('div');
  actions.className = 'actions';
  actions.append(addArg, addEnv);
  card.append(legend, nameField.label, description.label, command.label, args, env, actions);
  listRow(byId('mcp'), [card], 'mcp-item');
  card.readEntry = () => {
    const variables = Object.create(null);
    for (const row of env.children) {
      const [key, value] = row.querySelectorAll('input');
      if (Object.hasOwn(variables, key.value)) throw new Error('MCP の環境変数名が重複しています。');
      variables[key.value] = value.value;
    }
    return [nameField.input.value, {
      ...entry,
      command: command.input.value,
      description: description.input.value || null,
      args: Array.from(args.querySelectorAll('input'), (arg) => arg.value),
      env: variables,
    }];
  };
  return nameField.input;
}

function updateProviderMark(mark, provider) {
  const [company, tone] = Object.hasOwn(providers, provider) ? providers[provider] : [provider, 'other'];
  mark.className = `provider-mark is-${tone}`;
  mark.textContent = company.slice(0, 1).toUpperCase() || '?';
  return company;
}

function addLogin(name = '') {
  const control = field('プロバイダー名', name, { required: true });
  const mark = document.createElement('span');
  mark.setAttribute('aria-hidden', 'true');
  const update = () => updateProviderMark(mark, control.input.value.trim());
  update();
  control.input.addEventListener('input', update);
  listRow(byId('logins'), [mark, control.label]);
  return control.input;
}

function adapterRow(name, enabled, available) {
  const checkbox = document.createElement('input');
  checkbox.type = 'checkbox';
  checkbox.value = name;
  checkbox.checked = enabled;
  const mark = document.createElement('span');
  mark.setAttribute('aria-hidden', 'true');
  const company = updateProviderMark(mark, name.split('.')[0]);

  const title = document.createElement('span');
  title.className = 'row-title';
  title.textContent = company;
  const key = document.createElement('span');
  key.className = 'mono';
  key.textContent = name;
  const meta = document.createElement('span');
  meta.className = 'row-sub';
  meta.append(key);
  if (!available) {
    const exception = document.createElement('span');
    exception.textContent = 'この環境では未検出';
    meta.append(exception);
  }
  const body = document.createElement('span');
  body.className = 'row-main';
  body.append(title, meta);
  const label = document.createElement('label');
  label.className = 'row';
  label.append(mark, body, checkbox);
  return label;
}

async function editPolicy(task) {
  if (policyBusy) return;
  policyBusy = true;
  byId('policy-inputs').disabled = true;
  byId('reload-policy').disabled = true;
  try {
    await task();
  } finally {
    policyBusy = false;
    if (!closed) {
      byId('policy-inputs').disabled = !revision;
      byId('reload-policy').disabled = false;
    }
  }
}

async function loadPolicy() {
  await editPolicy(async () => {
    const result = await api('policy');
    const { workspace_roots: roots, adapters, mcp, logins } = result.policy;
    // TODO(方針 UI): Codex sandbox の上限を編集する欄を追加する。
    codexSandboxMax = result.policy.codex_sandbox_max;
    const supported = new Set(result.available_adapters);
    for (const id of ['roots', 'adapters', 'mcp', 'logins']) byId(id).replaceChildren();
    for (const root of roots) addText(byId('roots'), '絶対パス', root, { required: true, mono: true });
    for (const name of logins) addLogin(name);
    for (const name of new Set([...supported, ...adapters])) {
      byId('adapters').append(adapterRow(name, adapters.includes(name), supported.has(name)));
    }
    for (const [name, entry] of Object.entries(mcp)) addMcp(name, entry || undefined);
    revision = result.revision;
    policyDirty = false;
    message('policy-load-error', result.error, Boolean(result.error));
    message('policy-warnings', result.warnings.join('\n'));
  });
}

function readPolicy() {
  const mcp = Object.create(null);
  for (const card of byId('mcp').querySelectorAll('.mcp-entry')) {
    const [name, entry] = card.readEntry();
    if (Object.hasOwn(mcp, name)) throw new Error('MCP の名前が重複しています。');
    mcp[name] = entry;
  }
  const values = (selector) => Array.from(document.querySelectorAll(selector), (input) => input.value);
  return {
    workspace_roots: values('#roots input'),
    adapters: values('#adapters input:checked'),
    logins: values('#logins input').map((value) => value.trim()),
    codex_sandbox_max: codexSandboxMax,
    mcp,
  };
}

async function loadSettings() {
  await editIdle(async () => {
    const settings = await api('settings');
    if (closed) return;
    settingsRevision = settings.revision;
    byId('idle').value = settings.runner_idle_seconds ?? 600;
    message('idle-message', settings.settings_error, Boolean(settings.settings_error));
    byId('autostart-form').hidden = settings.autostart === null && !settings.autostart_error;
    byId('autostart').disabled = settings.autostart === null;
    byId('autostart').checked = settings.autostart === true;
    byId('open-logs').hidden = !settings.can_open_logs;
    message('autostart-message', settings.autostart_error, Boolean(settings.autostart_error));
  });
}

async function editIdle(task) {
  if (idleBusy) return;
  idleBusy = true;
  byId('idle-inputs').disabled = true;
  try {
    await task();
  } finally {
    idleBusy = false;
    if (!closed) byId('idle-inputs').disabled = !settingsRevision;
  }
}

async function loadLogs() {
  const logs = await api('logs');
  show('logs', logs.length ? logs.join('\n') : null);
  show('logs-empty', logs.length ? null : 'ログはまだありません。');
}

function showMenu(open) {
  byId('sidebar').classList.toggle('is-menu-open', open);
  byId('menu').setAttribute('aria-expanded', String(open));
}

const tabs = [...document.querySelectorAll('nav button')];
function selectPage(tab) {
  if (closed) return;
  const page = tab.dataset.page;
  document.querySelectorAll('.page').forEach((section) => { section.hidden = section.id !== page; });
  for (const item of tabs) {
    if (item === tab) item.setAttribute('aria-current', 'page');
    else item.removeAttribute('aria-current');
  }
  showMenu(false);
  if (page === 'status') operate('status-message', null, refreshStatus);
  if (page === 'policy' && !revision) operate('policy-message', null, loadPolicy);
  if (page === 'settings') {
    operate('idle-message', null, loadSettings);
    operate('action-message', null, refreshStatus);
  }
}

for (const tab of tabs) tab.addEventListener('click', () => selectPage(tab));
byId('menu').onclick = () => showMenu(byId('menu').getAttribute('aria-expanded') !== 'true');
byId('log-panel').addEventListener('toggle', (event) => {
  if (event.currentTarget.open && !closed) operate('logs-message', null, loadLogs);
});

byId('refresh-status').onclick = (event) => operate('status-message', event.currentTarget, refreshStatus);
byId('refresh-logs').onclick = (event) => operate('logs-message', event.currentTarget, loadLogs);
byId('open-logs').onclick = (event) => operate('logs-message', event.currentTarget, () => api('open-logs', {}));
byId('reload-policy').onclick = () => {
  if (!policyDirty || window.confirm('未保存の変更を破棄して読み込み直しますか？')) {
    operate('policy-message', null, loadPolicy);
  }
};

byId('policy-form').oninput = () => { policyDirty = true; };
byId('policy-form').addEventListener('invalid', (event) => {
  for (let parent = event.target.parentElement; parent; parent = parent.parentElement) {
    if (parent.tagName === 'DETAILS') parent.open = true;
  }
}, true);
byId('add-root').onclick = () => {
  addText(byId('roots'), '絶対パス', '', { required: true, mono: true }).focus();
  policyDirty = true;
};
byId('add-login').onclick = () => {
  addLogin().focus();
  policyDirty = true;
};
byId('add-mcp').onclick = () => {
  addMcp().focus();
  policyDirty = true;
};

byId('enroll-form').onsubmit = (event) => {
  event.preventDefault();
  operate('enroll-message', event.submitter, async () => {
    const interrupt = await confirmInterruption();
    if (interrupt === null) return;
    const code = byId('enroll-code');
    message('enroll-message', '登録を処理中です。');
    try {
      const result = await api('enroll', { code: code.value, name: byId('child-name').value, interrupt });
      message('enroll-message', result.message);
    } finally {
      code.value = '';
    }
  });
};
byId('policy-form').onsubmit = (event) => {
  event.preventDefault();
  operate('policy-message', null, () => editPolicy(async () => {
    const result = await api('policy', { revision, policy: readPolicy() });
    revision = result.revision;
    policyDirty = false;
    message('policy-load-error');
    message('policy-warnings', result.warnings.join('\n'));
    message('policy-message', '方針を保存しました。実行中の仕事が終わると host に再接続します。');
  }));
};
byId('idle-form').onsubmit = (event) => {
  event.preventDefault();
  operate('idle-message', null, () => editIdle(async () => {
    const result = await api('settings', {
      revision: settingsRevision,
      runner_idle_seconds: byId('idle').valueAsNumber,
    });
    settingsRevision = result.revision;
    message('idle-message', '待機時間を保存しました。次の Runner から適用します。');
  }));
};
byId('autostart').onchange = (event) => {
  const checkbox = event.currentTarget;
  const enabled = checkbox.checked;
  operate('autostart-message', checkbox, async () => {
    try {
      message('autostart-message', (await api('autostart', { enabled })).message);
    } catch (error) {
      checkbox.checked = !enabled;
      throw error;
    }
  });
};

for (const id of ['restart', 'stop']) {
  byId(id).onclick = (event) => operate('action-message', event.currentTarget, async () => {
    const interrupt = await confirmInterruption();
    if (interrupt === null) return;
    const result = await api('action', { restart: id === 'restart', interrupt });
    message('action-message', result.message);
    closeSession();
  });
}

const sessionReady = openSession();
document.addEventListener('visibilitychange', updateHeartbeat);
sessionReady.then(() => {
  if (initialPage === 'enrollment') selectPage(tabs.find((tab) => tab.dataset.page === 'enrollment'));
  updateHeartbeat();
});
