import { text } from '../text.js';
import { byId, button, field, message } from '../view.js';
import { api, closed, operate } from '../session.js';
import { card } from '../console/components/card.js';
import { emptyState } from '../console/components/states.js';

let onPolicyChange;
export function observePolicy(callback) {
  onPolicyChange = callback;
}

export function setAvailableAdapters(adapters) {
  availableAdapters = adapters;
}

export let revision;
export let policyDirty = false;
export let policyBusy = false;
export let savedPolicy;
export let policyError;
export let availableAdapters = [];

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

export async function editPolicy(task) {
  if (policyBusy) return;
  policyBusy = true;
  byId('policy-inputs').disabled = true;
  byId('reload-policy').disabled = true;
  onPolicyChange();
  try {
    await task();
  } finally {
    policyBusy = false;
    if (!closed) {
      byId('policy-inputs').disabled = !revision;
      byId('reload-policy').disabled = false;
      onPolicyChange();
    }
  }
}

function addLocalLlm(name = '', entry = { url: '', models: [''] }) {
  const id = field(text.localLlmId, name, { required: true, mono: true });
  id.input.pattern = String.raw`[A-Za-z0-9_.\-]{1,64}`;
  const url = field(text.localLlmUrl, entry.url, { required: true, mono: true });
  url.input.placeholder = 'http://127.0.0.1:11434/v1';
  const models = document.createElement('div');
  models.className = 'form';
  const addModel = (model) => addText(models, text.localLlmModel, model, { required: true, mono: true });
  for (const model of entry.models) addModel(model);
  const add = button(text.addLocalLlmModel, () => {
    addModel('').focus();
    policyDirty = true;
  });
  const entryCard = card({ className: 'card-body', flush: true, body: [id.label, url.label, models, add] });
  listRow(byId('local-llm'), [entryCard], 'mcp-item');
  entryCard.readEntry = () => [id.input.value, {
    url: url.input.value,
    models: Array.from(models.querySelectorAll('input'), (input) => input.value),
  }];
  return id.input;
}

const sessionImportSourceList = [
  ['claude', 'Claude Code'],
  ['codex', 'Codex'],
  ['antigravity', 'Antigravity'],
  ['cursor', 'Cursor'],
  ['grok', 'Grok'],
];

function renderSessionImportSources(selected) {
  const container = byId('session-import-sources');
  container.replaceChildren();
  const allowed = new Set(selected ?? []);
  const allowAll = allowed.has('all');
  for (const [id, labelText] of sessionImportSourceList) {
    const label = document.createElement('label');
    label.className = 'check';
    const box = document.createElement('input');
    box.type = 'checkbox';
    box.value = id;
    box.checked = allowAll || allowed.has(id);
    const span = document.createElement('span');
    span.textContent = labelText;
    label.append(box, span);
    container.append(label);
  }
}

export async function loadPolicy() {
  await editPolicy(async () => {
    const result = await api('policy');
    savedPolicy = result.policy;
    availableAdapters = result.available_adapters;
    for (const id of ['roots', 'mcp', 'local-llm']) byId(id).replaceChildren();
    for (const root of savedPolicy.workspace_roots) {
      addText(byId('roots'), text.absolutePath, root, { required: true, mono: true });
    }
    for (const [name, entry] of Object.entries(savedPolicy.mcp)) addMcp(name, entry || undefined);
    for (const [name, entry] of Object.entries(savedPolicy.local_llm ?? {})) addLocalLlm(name, entry);
    byId('codex-sandbox').value = savedPolicy.codex_sandbox_max ?? 'workspace-write';
    renderSessionImportSources(savedPolicy.session_import_sources);
    byId('session-import-origin-hint').value = savedPolicy.session_import_origin_hint ?? '';
    revision = result.revision;
    policyDirty = false;
    policyError = result.error;
    message('policy-load-error', policyError, Boolean(policyError));
    message('provider-policy-error', policyError && text.repairPolicy, Boolean(policyError));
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
  const localLlm = Object.create(null);
  for (const row of byId('local-llm').children) {
    const [name, entry] = row.children[0].readEntry();
    if (Object.hasOwn(localLlm, name)) throw new Error(text.duplicateLocalLlm);
    localLlm[name] = entry;
  }
  const sessionImportSources = Array.from(
    byId('session-import-sources').querySelectorAll('input'),
    (box) => (box.checked ? box.value : null),
  ).filter(Boolean);
  const sessionImportOriginHint = byId('session-import-origin-hint').value || null;
  return {
    ...savedPolicy,
    workspace_roots: Array.from(byId('roots').querySelectorAll('input'), (input) => input.value),
    codex_sandbox_max: byId('codex-sandbox').value,
    mcp,
    local_llm: localLlm,
    session_import_sources: sessionImportSources,
    session_import_origin_hint: sessionImportOriginHint,
  };
}

export async function savePolicy(policy) {
  const result = await api('policy', { revision, policy });
  revision = result.revision;
  savedPolicy = policy;
  policyError = null;
  message('policy-load-error');
  message('provider-policy-error');
  message('policy-warnings', result.warnings.join('\n'));
}

export async function loadHostMcp() {
  const { enabled, catalog, approved } = await api('host-mcp');
  if (closed || !enabled) return;
  byId('host-mcp-card').hidden = false;
  const offers = byId('host-mcp-offers');
  offers.replaceChildren();
  if (catalog.offers.length === 0) {
    offers.append(emptyState(text.hostMcpEmpty));
  }
  for (const offer of catalog.offers) {
    const row = document.createElement('div');
    row.className = 'form';
    const title = document.createElement('strong');
    title.textContent = offer.name;
    const details = document.createElement('p');
    details.className = 'hint host-mcp-details';
    let tools = text.hostMcpToolsUpstream;
    if (offer.name === 'kotoyose') tools = text.hostMcpDelegates(offer.tools);
    else if (offer.all_tools) tools = text.hostMcpAllTools;
    else if (offer.tools.length) tools = text.hostMcpTools(offer.tools);
    const versionChanged = Object.hasOwn(approved, offer.name) && approved[offer.name] !== offer.version;
    details.textContent = [
      offer.description, tools, offer.command ? text.hostMcpCommand(offer.command) : "",
      offer.args && offer.args.length ? text.hostMcpArgs(offer.args) : "",
      offer.cwd ? text.hostMcpCwd(offer.cwd) : "",
      offer.env_names && offer.env_names.length ? text.hostMcpEnvNames(offer.env_names) : "",
      versionChanged ? text.hostMcpVersionChanged : "",
      text.hostMcpFingerprint(catalog.fingerprint), text.hostMcpVersion(offer.version),
    ].filter(Boolean).join(' · ');
    const isApproved = Object.hasOwn(approved, offer.name) && approved[offer.name] === offer.version;
    const label = isApproved ? text.hostMcpRevoke : text.hostMcpApprove;
    const action = button(label, () => operate('host-mcp-message', action, async () => {
      await api('host-mcp', { fingerprint: catalog.fingerprint, name: offer.name, version: offer.version, approve: !isApproved });
      await loadHostMcp();
      message('host-mcp-message', isApproved ? text.hostMcpRevoked : text.hostMcpApproved);
    }));
    row.append(title, details, action);
    offers.append(row);
  }
}

byId('reload-policy').onclick = () => {
  if (!policyDirty || window.confirm(text.confirmReload)) {
    operate('policy-message', null, loadPolicy);
    operate('host-mcp-message', null, loadHostMcp);
  }
};

byId('policy-form').oninput = () => { policyDirty = true; };
byId('policy-form').onchange = () => { policyDirty = true; };
byId('policy-form').addEventListener('invalid', (event) => {
  for (let parent = event.target.parentElement; parent; parent = parent.parentElement) {
    if (parent.tagName === 'DETAILS') parent.open = true;
  }
}, true);
byId('add-root').onclick = () => {
  addText(byId('roots'), text.absolutePath, '', { required: true, mono: true }).focus();
  policyDirty = true;
};
byId('add-mcp').onclick = () => {
  addMcp().focus();
  policyDirty = true;
};
byId('add-local-llm').onclick = () => {
  addLocalLlm().focus();
  policyDirty = true;
};

byId('policy-form').onsubmit = (event) => {
  event.preventDefault();
  operate('policy-message', null, () => editPolicy(async () => {
    await savePolicy(readPolicy());
    policyDirty = false;
    message('policy-message', text.policySaved);
  }));
};
