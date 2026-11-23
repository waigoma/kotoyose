'use strict';

const text = {
  appName: "Kotoyose Child",
  menu: "Menu",
  settingsNavigation: "Settings navigation",
  status: "Status",
  enrollment: "Enrollment",
  policy: "Policy",
  settings: "Settings",
  sessionClosed: "The Settings session ended. Open Settings again from the tray.",
  refresh: "Refresh",
  hostConnection: "Host connection",
  loading: "Loading…",
  applyingPolicy: "Applying policy",
  runner: "Runner",
  versions: "Versions",
  child: "Child",
  host: "Host",
  missing: "—",
  enrollmentHint: "Use an enrollment code issued in the host console.",
  childName: "Child name",
  enrollmentCode: "Enrollment code",
  enroll: "Enroll",
  reload: "Reload",
  workspaceFolders: "Workspace folders",
  noWorkspaceFolders: "No workspace folders added.",
  addWorkspaceFolder: "Add workspace folder",
  adapters: "Adapters",
  noAdapters: "No adapters detected.",
  loginAndUsage: "Login and usage",
  loginHint: "On Windows, sign in with the official CLI. The host can check usage for the providers you allow here.",
  noLoginProviders: "No providers allowed.",
  addProvider: "Add provider",
  mcp: "MCP",
  noMcp: "No MCP servers configured.",
  addMcp: "Add MCP server",
  savePolicy: "Save policy",
  policyHint: "Changes apply when active work finishes and the child reconnects.",
  runnerIdle: "Runner idle timeout",
  idleSeconds: "Idle timeout (seconds)",
  idleHint: "Default: 600 seconds. Set to 0 to stop the runner as soon as it finishes cleaning up.",
  saveIdle: "Save idle timeout",
  autostart: "Autostart",
  startAtSignIn: "Start at Windows sign-in",
  autostartHint: "Turning this on removes the old KotoyoseChild scheduled task if it exists.",
  appControls: "App controls",
  restart: "Restart",
  stop: "Stop",
  recentLogs: "Recent logs",
  openLogFolder: "Open log folder",
  connected: "Connected",
  trying: "Connecting",
  waiting: "Waiting to reconnect",
  unregistered: "Enrollment required",
  stopped: "Disconnected",
  connectionLost: "The Settings connection was lost.",
  reopenSettings: "Open Settings again from the tray.",
  running: "Running",
  idle: "Idle",
  noMemory: "Memory usage unavailable",
  remove: "Remove",
  variableName: "Variable name",
  value: "Value",
  show: "Show",
  hide: "Hide",
  name: "Name",
  mcpNameHint: "Use 1 to 64 ASCII letters, digits, '_', '.', or '-'.",
  command: "Command",
  description: "Description",
  argument: "Argument",
  addArgument: "Add argument",
  addVariable: "Add environment variable",
  duplicateMcpVariable: "MCP environment variable names must be unique.",
  providerName: "Provider name",
  notDetected: "Not detected on this machine",
  absolutePath: "Absolute path",
  duplicateMcp: "MCP names must be unique.",
  noLogs: "No logs yet.",
  confirmReload: "Discard unsaved changes and reload the policy?",
  enrolling: "Enrolling…",
  policySaved: "Policy saved. The child will reconnect when active work finishes.",
  idleSaved: "Idle timeout saved. It takes effect the next time the runner starts.",
  components: "Components",
  componentsHint: "Manage the official provider packages in the bundled Python runtime.",
  packageUnavailable: "Install or repair the bundled Python runtime to manage packages.",
  install: "Install",
  update: "Update",
  repair: "Repair",
  check: "Check",
  needsReinstall: "Needs reinstall",
  useInstalledCli: "Use the installed CLI",
  checkingComponents: "Checking components…",
  applyingComponent: "Applying change…",
  notInstalled: "Not installed",
  turnsAvailable: "Child turns supported",
  turnsComing: "Child turns are not available",
  cliFound: "System CLI",
  noSystemCli: "System CLI not found",
  bundledCli: "Bundled CLI",
  bundledMissing: "Bundled CLI unavailable",
  sdkUnavailable: "SDK could not be imported",
  progressEnded: "The progress stream ended before a result was received. Refresh to check the installed packages.",
  providerBrands: {
    claude: ['Anthropic', 'claude'],
    codex: ['OpenAI', 'openai'],
    antigravity: ['Google', 'google'],
    cursor: ['Cursor', 'cursor'],
    grok: ['xAI', 'xai'],
  },
  unknownProvider: "?",
  workOne: "job",
  workOther: "jobs",
  httpError: (status) => `The request failed (HTTP ${status}).`,
  exitInterrupt: (count) => `Restarting or stopping will interrupt ${count} active or queued ${count === 1 ? text.workOne : text.workOther}.`,
  confirmInterrupt: (count) => `Interrupt ${count} active or queued ${count === 1 ? text.workOne : text.workOther} and continue?`,
  memoryMiB: (bytes) => `${(bytes / 1048576).toFixed(1)} MiB`,
};

for (const element of document.querySelectorAll('[data-text]')) element.textContent = text[element.dataset.text];
for (const element of document.querySelectorAll('[data-aria]')) element.setAttribute('aria-label', text[element.dataset.aria]);

let token = '';
const byId = (id) => document.getElementById(id);
const connectionTones = { connected: 'positive', trying: 'warning', waiting: 'warning', stopped: 'negative' };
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

async function request(path, data, stream = false) {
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
    throw new Error(text.connectionLost);
  }
  if (response.status === 401 && !closed) disconnected();
  if (response.ok && stream) return response;
  const result = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(result.error || text.httpError(response.status));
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
  if (!token) throw new Error(text.reopenSettings);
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
  message('connection', text[link.connection]);
  byId('connection-dot').className = `dot ${connectionTones[link.connection] || ''}`;
  show('host', link.host);
  byId('last-error').hidden = !link.error;
  message('error-text', link.error);
  byId('applying-policy').hidden = !link.applying_policy;

  message('runner', link.runner ? text.running : text.idle);
  byId('runner-dot').className = link.runner ? 'dot positive' : 'dot';
  byId('work').hidden = !link.work;
  message('work-count', link.work);
  message('work-label', link.work === 1 ? text.workOne : text.workOther);
  const memory = result.runner_bytes == null
    ? null
    : text.memoryMiB(result.runner_bytes);
  byId('memory').className = memory ? 'mono' : '';
  show('memory', link.runner ? (memory ?? text.noMemory) : null);

  message('version', result.version);
  byId('host-version-label').hidden = !link.host_version;
  show('host-version', link.host_version);
  message('interrupt-hint', link.work
    ? text.exitInterrupt(link.work)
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
  return window.confirm(text.confirmInterrupt(link.work)) ? true : null;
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
  row.append(...fields, button(text.remove, () => {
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
  const key = field(text.variableName, name, { required: true, mono: true });
  const secret = field(text.value, value, { password: true });
  const row = listRow(container, [key.label, secret.label]);
  const reveal = button(text.show, () => {
    secret.input.type = secret.input.type === 'password' ? 'text' : 'password';
    reveal.textContent = secret.input.type === 'password' ? text.show : text.hide;
  });
  row.insertBefore(reveal, row.lastElementChild);
  return key.input;
}

function addMcp(name = '', entry = { args: [] }) {
  const card = document.createElement('fieldset');
  card.className = 'card card-body mcp-entry';
  const legend = document.createElement('legend');
  legend.className = 'row-title';
  legend.textContent = name || text.mcp;
  const nameField = field(text.name, name, { required: true });
  nameField.input.addEventListener('input', () => { legend.textContent = nameField.input.value || text.mcp; });
  nameField.input.pattern = String.raw`[A-Za-z0-9_.\-]{1,64}`;
  nameField.input.title = text.mcpNameHint;
  const command = field(text.command, entry.command, { required: true, mono: true });
  const description = field(text.description, entry.description || '');
  const args = document.createElement('div');
  const env = document.createElement('div');
  args.className = env.className = 'form';
  for (const arg of entry.args || []) addText(args, text.argument, arg);
  for (const [key, value] of Object.entries(entry.env || {})) addEnvironment(env, key, value);
  const addArg = button(text.addArgument, () => {
    addText(args, text.argument).focus();
    policyDirty = true;
  });
  const addEnv = button(text.addVariable, () => {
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
      if (Object.hasOwn(variables, key.value)) throw new Error(text.duplicateMcpVariable);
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
  const [company, tone] = Object.hasOwn(text.providerBrands, provider) ? text.providerBrands[provider] : [provider, 'other'];
  mark.className = `provider-mark is-${tone}`;
  mark.textContent = company.slice(0, 1).toUpperCase() || text.unknownProvider;
  return company;
}

function addLogin(name = '') {
  const control = field(text.providerName, name, { required: true });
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
    exception.textContent = text.notDetected;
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
    for (const root of roots) addText(byId('roots'), text.absolutePath, root, { required: true, mono: true });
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
    if (Object.hasOwn(mcp, name)) throw new Error(text.duplicateMcp);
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
  show('logs-empty', logs.length ? null : text.noLogs);
}

let componentsBusy = false;

function renderComponents({ providers, installed, can_manage_packages: canManage, needs_reinstall: needsReinstall, error }) {
  const container = byId('component-rows');
  container.replaceChildren();
  message('components-warning', error || (canManage ? '' : text.packageUnavailable));

  for (const provider of providers) {
    const state = installed.find((row) => row.id === provider.id);
    const needsRepair = needsReinstall.includes(provider.id);
    const row = document.createElement('article');
    row.className = 'card card-body form';

    const heading = document.createElement('div');
    heading.className = 'component-title';
    const mark = document.createElement('span');
    mark.className = `provider-mark is-${provider.tone}`;
    mark.textContent = provider.initial;
    mark.setAttribute('aria-hidden', 'true');
    const name = document.createElement('h2');
    name.className = 'card-title';
    name.textContent = provider.name;
    const driver = document.createElement('span');
    driver.className = 'mono';
    driver.textContent = provider.driver;
    heading.append(mark, name, driver);

    const details = document.createElement('ul');
    details.className = 'component-details';
    const items = state ? [
      ...provider.packages.map((pkg) => `${pkg} · ${state.packages[pkg] ?? text.notInstalled}`),
      state.bundled_cli ? text.bundledCli : text.bundledMissing,
      state.system_cli ? [text.cliFound, state.system_version].filter(Boolean).join(' · ') : text.noSystemCli,
      state.turns_supported ? text.turnsAvailable : text.turnsComing,
    ] : [];
    if (needsRepair) items.unshift(text.needsReinstall);
    if (state?.packages[provider.packages[0]] && !state.sdk_importable) items.push(text.sdkUnavailable);
    for (const item of items) {
      const line = document.createElement('li');
      line.textContent = item;
      details.append(line);
    }

    const controls = document.createElement('div');
    controls.className = 'actions';
    const anyInstalled = provider.packages.some((pkg) => state?.packages[pkg]);
    const install = button(needsRepair ? text.repair : (anyInstalled ? text.update : text.install),
      () => changeComponent(provider.id, 'install'));
    const remove = button(text.remove, () => changeComponent(provider.id, 'remove'));
    install.disabled = !canManage || (!state && !needsRepair);
    remove.disabled = !canManage || !anyInstalled;

    const choice = document.createElement('label');
    choice.className = 'check';
    const system = document.createElement('input');
    system.type = 'checkbox';
    system.checked = state?.choice === 'system';
    system.disabled = !state || (!state.system_cli && !system.checked);
    system.onchange = () => {
      const useCli = system.checked ? 'system' : 'bundled';
      system.checked = !system.checked;
      changeComponent(provider.id, { use_cli: useCli });
    };
    choice.append(system, text.useInstalledCli);
    controls.append(install, remove, choice);

    row.append(heading, details, controls);
    container.append(row);
  }
}

async function loadComponents(endpoint = 'components') {
  renderComponents(await api(endpoint));
}

async function streamComponentChange(provider, change, interrupt) {
  const response = await request('components', { provider, change, interrupt }, true);
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  const lines = [];
  let pending = '';
  let result;
  while (true) {
    const { value, done } = await reader.read();
    if (done) break;
    pending += value;
    const events = pending.split('\n');
    pending = events.pop();
    for (const line of events) {
      const event = JSON.parse(line);
      if (event.event === 'result') result = event;
      else if (event.event === 'progress') lines.push(event.message);
    }
    if (lines.length > 100) lines.splice(0, lines.length - 100);
    const progress = byId('component-progress');
    show('component-progress', lines.length ? lines.join('\n') : null);
    progress.scrollTop = progress.scrollHeight;
  }
  if (!result) throw new Error(text.progressEnded);
  message('components-message', result.message, !result.ok);
}

function changeComponent(provider, change) {
  if (componentsBusy) return;
  componentsBusy = true;
  const refresh = byId('refresh-components');
  refresh.disabled = true;
  const controls = [...byId('component-rows').querySelectorAll('button, input')].filter((control) => !control.disabled);
  for (const control of controls) control.disabled = true;
  operate('components-message', null, async () => {
    try {
      const interrupt = await confirmInterruption();
      if (interrupt === null) return;
      message('components-message', text.applyingComponent);
      show('component-progress', null);
      await streamComponentChange(provider, change, interrupt);
      await loadComponents();
    } finally {
      componentsBusy = false;
      if (!closed) {
        refresh.disabled = false;
        for (const control of controls) control.disabled = false;
      }
    }
  });
}

function refreshComponents(endpoint) {
  if (!componentsBusy) {
    operate('components-message', byId('refresh-components'), async () => {
      message('components-message', text.checkingComponents);
      await loadComponents(endpoint);
      message('components-message');
    });
  }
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
  if (page === 'policy' && !policyDirty) operate('policy-message', null, loadPolicy);
  if (page === 'components') refreshComponents();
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

byId('refresh-components').onclick = () => refreshComponents('components/check');
byId('refresh-status').onclick = (event) => operate('status-message', event.currentTarget, refreshStatus);
byId('refresh-logs').onclick = (event) => operate('logs-message', event.currentTarget, loadLogs);
byId('open-logs').onclick = (event) => operate('logs-message', event.currentTarget, () => api('open-logs', {}));
byId('reload-policy').onclick = () => {
  if (!policyDirty || window.confirm(text.confirmReload)) {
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
  addText(byId('roots'), text.absolutePath, '', { required: true, mono: true }).focus();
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
    message('enroll-message', text.enrolling);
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
    message('policy-message', text.policySaved);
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
    message('idle-message', text.idleSaved);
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
