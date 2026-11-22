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
let activePage = 'status';
let revision;
let settingsRevision;
let policyDirty = false;
let policyBusy = false;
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
    ({ token } = await request('session', { code }));
  } catch (error) {
    disconnected();
    message('status-message', error.message, true);
  }
}

async function api(path, data) {
  await sessionReady;
  if (!token) throw new Error('タスクトレイから設定画面を開き直してください。');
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

function renderStatus(result) {
  const link = result.link;
  const display = {
    connection: connectionLabels[link.connection] + (link.applying_policy ? ' (方針を適用中)' : ''),
    host: link.host,
    version: result.version,
    'host-version': link.host_version,
    'last-error': link.error,
    runner: link.runner ? '起動中' : '停止中',
    memory: result.runner_bytes === null ? '取得できません' : `${(result.runner_bytes / 1048576).toFixed(1)} MiB`,
    work: `${link.work} 件`,
  };
  for (const [key, value] of Object.entries(display)) byId(key).textContent = value || '—';
  message('hint', link.runner
    ? '温存中の session では初期化の待ち時間が短くなります。'
    : '次の仕事を受けると Runner を起動します。初回の処理は初期化に時間がかかります。');
  message('interrupt-hint', link.work
    ? `再起動や停止を行うと、実行中・起動待ちの仕事 ${link.work} 件が中断されます。`
    : '中断される仕事はありません。');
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

function field(text, value = '', { password = false, required = false } = {}) {
  const label = document.createElement('label');
  const input = document.createElement('input');
  label.textContent = text;
  if (password) input.type = 'password';
  input.value = value;
  input.required = required;
  input.spellcheck = false;
  label.append(input);
  return { label, input };
}

function button(text, handler) {
  const element = document.createElement('button');
  element.type = 'button';
  element.textContent = text;
  element.addEventListener('click', handler);
  return element;
}

function listRow(container, fields, className = 'row') {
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
  const key = field('変数名', name, { required: true });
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
  card.className = 'card stack mcp-entry';
  const legend = document.createElement('legend');
  legend.textContent = 'MCP';
  const nameField = field('名前', name, { required: true });
  nameField.input.pattern = String.raw`[A-Za-z0-9_.\-]{1,64}`;
  nameField.input.title = '半角英数字、_、.、- を使って 1〜64 文字で入力してください。';
  const command = field('コマンド', entry.command, { required: true });
  const description = field('説明', entry.description || '');
  const args = document.createElement('div');
  const env = document.createElement('div');
  args.className = env.className = 'stack';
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
  card.append(legend, nameField.label, description.label, command.label, args, addArg, env, addEnv);
  listRow(byId('mcp'), [card], 'stack');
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
    const supported = new Set(result.available_adapters);
    for (const id of ['roots', 'adapters', 'mcp', 'logins']) byId(id).replaceChildren();
    for (const root of roots) addText(byId('roots'), '絶対パス', root, { required: true });
    for (const name of logins) addText(byId('logins'), 'provider 名', name, { required: true });
    for (const name of new Set([...supported, ...adapters])) {
      const label = document.createElement('label');
      const checkbox = document.createElement('input');
      checkbox.type = 'checkbox';
      checkbox.value = name;
      checkbox.checked = adapters.includes(name);
      label.className = 'check';
      label.append(checkbox, supported.has(name) ? name : `${name} (現在の環境では未検出)`);
      byId('adapters').append(label);
    }
    if (!byId('adapters').childElementCount) message('adapters', '利用できる adapter が見つかりません。');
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
  message('logs', (await api('logs')).join('\n') || 'ログはまだありません。');
}

for (const tab of document.querySelectorAll('nav button')) {
  tab.addEventListener('click', () => {
    if (closed) return;
    activePage = tab.dataset.page;
    document.querySelectorAll('.page').forEach((section) => { section.hidden = section.id !== activePage; });
    document.querySelectorAll('nav button').forEach((item) => {
      if (item === tab) item.setAttribute('aria-current', 'page');
      else item.removeAttribute('aria-current');
    });
    if (activePage === 'status') operate('status-message', null, refreshStatus);
    if (activePage === 'policy' && !revision) operate('policy-message', null, loadPolicy);
    if (activePage === 'settings') {
      operate('idle-message', null, loadSettings);
      operate('logs-message', null, loadLogs);
      operate('action-message', null, refreshStatus);
    }
  });
}

byId('refresh-status').onclick = (event) => operate('status-message', event.currentTarget, refreshStatus);
byId('refresh-logs').onclick = (event) => operate('logs-message', event.currentTarget, loadLogs);
byId('open-logs').onclick = (event) => operate('logs-message', event.currentTarget, () => api('open-logs', {}));
byId('reload-policy').onclick = () => {
  if (!policyDirty || window.confirm('未保存の変更を破棄して読み込み直しますか？')) {
    operate('policy-message', null, loadPolicy);
  }
};

byId('policy-form').oninput = () => { policyDirty = true; };
byId('add-root').onclick = () => {
  addText(byId('roots'), '絶対パス', '', { required: true }).focus();
  policyDirty = true;
};
byId('add-login').onclick = () => {
  addText(byId('logins'), 'provider 名', '', { required: true }).focus();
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
sessionReady.then(updateHeartbeat);
