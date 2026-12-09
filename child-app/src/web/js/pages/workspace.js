import { text } from '../text.js';
import { byId, button, confirmAction, element, field, message } from '../view.js';
import { childFolderLoader } from '../folders.js';
import { api, closed, operate } from '../session.js';
import { activePage, selectPage } from '../nav.js';
import { card } from '../console/components/card.js';
import { openFolderDialog } from '../console/components/folder-dialog.js';
import { kvEditor } from '../console/components/kv-editor.js';
import { listEditor } from '../console/components/list-editor.js';
import { emptyState } from '../console/components/states.js';

let onPolicyChange;
export function observePolicy(callback) {
  onPolicyChange = callback;
}

export function setAvailableAdapters(adapters) {
  availableAdapters = adapters;
}

export let revision;
const policyEdits = (() => {
  let dirty = false;
  return {
    isDirty: () => dirty,
    markDirty: () => { dirty = true; renderPolicyActions(); },
    markClean: () => { dirty = false; renderPolicyActions(); },
  };
})();
export const isPolicyDirty = policyEdits.isDirty;
let roots;

function policyList(value, itemLabel, addLabel, { required = false, mono = true, emptyText = '', renderInput } = {}) {
  return listEditor({
    value, itemLabel, addLabel, required, mono, keepEmpty: true,
    placeholder: itemLabel, emptyText, removeLabel: text.remove, renderInput,
  });
}

function workspacePathInput(input) {
  const browse = button(text.browse, async () => {
    if (closed || browse.getAttribute('aria-expanded') === 'true') return;
    const typed = input.value.trim();
    const initialPath = /^(?:\/(?!\/)|[A-Za-z]:[\\/])/.test(typed) ? typed : undefined;
    browse.focus();
    browse.setAttribute('aria-expanded', 'true');
    try {
      const path = await openFolderDialog({
        where: text.browseThisMachine, loader: childFolderLoader(), initialPath, startLabel: text.folderHome,
      });
      if (path === null || closed || !input.isConnected) return;
      input.value = path;
      input.dispatchEvent(new Event('input', { bubbles: true }));
      input.dispatchEvent(new Event('change', { bubbles: true }));
    } finally {
      browse.setAttribute('aria-expanded', 'false');
    }
  });
  browse.setAttribute('aria-haspopup', 'dialog');
  browse.setAttribute('aria-expanded', 'false');
  const wrapper = element('div', 'path-picker');
  const row = element('div', 'inline-form');
  row.append(input, browse);
  wrapper.append(row);
  return wrapper;
}

async function confirmPolicyDiscard() {
  if (policyBusy) return false;
  return await confirmAction(text.confirmReload) && !policyBusy && !closed;
}

export async function discardPolicyEdits() {
  if (!await confirmPolicyDiscard()) return false;
  renderPolicy(savedPolicy);
  return true;
}
export let policyBusy = false;
export let savedPolicy;
export let policyError;
export let availableAdapters = [];

function renderPolicyActions() {
  byId('policy-unsaved').hidden = !isPolicyDirty();
  byId('save-policy').disabled = closed || policyBusy || !revision || (!isPolicyDirty() && !policyError);
}

function listRow(container, fields, className = 'input-row') {
  const row = document.createElement('div');
  row.className = className;
  row.append(...fields, button(text.remove, () => {
    row.remove();
    policyEdits.markDirty();
  }));
  container.append(row);
  return row;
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
  const args = policyList(entry.args, text.argument, text.addArgument, { mono: false });
  const env = kvEditor({
    value: entry.env, keyLabel: text.variableName, addLabel: text.addVariable,
    raw: {
      valueLabel: text.value, showLabel: text.show, hideLabel: text.hide,
      removeLabel: text.remove, duplicateError: text.duplicateMcpVariable,
    },
  });
  card.append(legend, nameField.label, description.label, command.label, args.node, env.node);
  listRow(byId('mcp'), [card], 'mcp-item');
  card.readEntry = () => [nameField.input.value, {
    ...entry,
    command: command.input.value,
    description: description.input.value || null,
    args: args.read(),
    env: env.read(),
  }];
  return nameField.input;
}

export async function editPolicy(task) {
  if (policyBusy) return;
  policyBusy = true;
  byId('policy-inputs').disabled = true;
  byId('reload-policy').disabled = true;
  renderPolicyActions();
  onPolicyChange();
  try {
    await task();
  } finally {
    policyBusy = false;
    if (!closed) {
      byId('policy-inputs').disabled = !revision;
      byId('reload-policy').disabled = false;
      renderPolicyActions();
      onPolicyChange();
    }
  }
}

function addLocalLlm(name = '', entry = { url: '', models: [''] }) {
  const id = field(text.localLlmId, name, { required: true, mono: true });
  id.input.pattern = String.raw`[A-Za-z0-9_.\-]{1,64}`;
  const url = field(text.localLlmUrl, entry.url, { required: true, mono: true });
  url.input.placeholder = 'http://127.0.0.1:11434/v1';
  const models = policyList(entry.models, text.localLlmModel, text.addLocalLlmModel, { required: true });
  const entryCard = card({ className: 'card-body', flush: true, body: [id.label, url.label, models.node] });
  listRow(byId('local-llm'), [entryCard], 'mcp-item');
  entryCard.readEntry = () => [id.input.value, {
    url: url.input.value,
    models: models.read(),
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
    if (closed) return;
    savedPolicy = result.policy;
    availableAdapters = result.available_adapters;
    renderPolicy(savedPolicy);
    revision = result.revision;
    policyError = result.error;
    message('policy-load-error', policyError, Boolean(policyError));
    message('provider-policy-error', policyError && text.repairPolicy, Boolean(policyError));
    message('policy-warnings', result.warnings.join('\n'));
  });
}

function renderPolicy(policy) {
  roots = policyList(policy.workspace_roots, text.absolutePath, text.addWorkspaceFolder, {
    required: true, emptyText: text.noWorkspaceFolders, renderInput: workspacePathInput,
  });
  byId('roots').replaceChildren(roots.node);
  for (const id of ['mcp', 'local-llm']) byId(id).replaceChildren();
  for (const [name, entry] of Object.entries(policy.mcp)) addMcp(name, entry || undefined);
  for (const [name, entry] of Object.entries(policy.local_llm ?? {})) addLocalLlm(name, entry);
  byId('codex-sandbox').value = policy.codex_sandbox_max ?? 'workspace-write';
  renderSessionImportSources(policy.session_import_sources);
  byId('session-import-origin-hint').value = policy.session_import_origin_hint ?? '';
  policyEdits.markClean();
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
    workspace_roots: roots.read(),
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
  if (closed) return;
  byId('host-mcp-card').hidden = !enabled;
  if (!enabled) return;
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

byId('reload-policy').onclick = async () => {
  if (!isPolicyDirty() || await confirmPolicyDiscard()) {
    operate('policy-message', null, loadPolicy);
    if (activePage === 'mcp') operate('host-mcp-message', null, loadHostMcp);
  }
};

byId('policy-form').addEventListener('input', policyEdits.markDirty);
byId('policy-form').addEventListener('change', policyEdits.markDirty);
byId('add-mcp').onclick = () => {
  addMcp().focus();
  policyEdits.markDirty();
};
byId('add-local-llm').onclick = () => {
  addLocalLlm().focus();
  policyEdits.markDirty();
};

byId('policy-form').onsubmit = async (event) => {
  event.preventDefault();
  if (closed || policyBusy || !revision) return;
  const invalid = Array.from(byId('policy-form').elements).find((control) => control.willValidate && !control.validity.valid);
  if (invalid) {
    // Controls in other sections still belong to this form. Reveal the first error before focusing it.
    await selectPage(invalid.closest('[data-section]').dataset.section);
    if (!closed) invalid.reportValidity();
    return;
  }
  return operate('policy-message', null, () => editPolicy(async () => {
    await savePolicy(readPolicy());
    policyEdits.markClean();
    message('policy-message', text.policySaved);
  }));
};
