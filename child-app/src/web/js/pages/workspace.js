import { text } from '../text.js';
import { byId, button, confirmAction, field, message } from '../view.js';
import { el } from '../console/core/dom.js';
import { childFolderLoader } from '../folders.js';
import { api, closed, operate } from '../session.js';
import { activePage, selectPage } from '../nav.js';
import { card } from '../console/components/card.js';
import { folderDialogButton } from '../console/components/folder-dialog.js';
import { kvEditor } from '../console/components/kv-editor.js';
import { listEditor } from '../console/components/list-editor.js';
import { emptyState } from '../console/components/states.js';
import { propertyRows } from '../console/components/settings-parts.js';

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

function workspacePathInput(input, position) {
  const browse = folderDialogButton(input, {
    where: text.browseThisMachine, loader: childFolderLoader(), startLabel: text.folderHome,
    buttonLabel: text.browse, accessibleLabel: text.browseWorkspaceFolder(position),
  });
  return {
    node: browse.node,
    setPosition: (number) => browse.button.setAttribute('aria-label', text.browseWorkspaceFolder(number)),
  };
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

// Local entries are editor fieldsets in the policy form; hidden ones still read. Host offers are read-only and
// approved from their own editor. The list selects one entry at a time: a local editor or a host offer's name.
let mcpEditors = [];
let hostMcp = { enabled: false, catalog: null, approved: {} };
let selectedMcp = null;

const mcpLabel = (name) => name || text.mcp;
const hostOffers = () => (hostMcp.enabled ? hostMcp.catalog.offers : []);
const hostApproved = (offer) => Object.hasOwn(hostMcp.approved, offer.name) && hostMcp.approved[offer.name] === offer.version;

function mcpListButton(label, key, aside = null) {
  const node = el('button', {
    type: 'button', class: 'mcp-list-button', 'aria-current': selectedMcp === key ? 'true' : null,
    onclick: () => selectMcp(key),
  }, el('span', { class: 'mcp-list-name' }, label), aside);
  node.mcpKey = key;
  return node;
}

function mcpGroup(heading, items, emptyLine) {
  const group = el('section', { class: 'mcp-list-group' }, el('h3', { class: 'mcp-list-heading' }, heading));
  if (items.length) group.append(...items);
  else if (emptyLine) group.append(emptyState(emptyLine));
  return group;
}

function renderMcpList() {
  const query = byId('mcp-search').value.trim().toLowerCase();
  const shown = (name) => name.toLowerCase().includes(query);
  // Rebuilding replaces the rows, so the row that had focus is focused again by its key.
  const active = document.activeElement;
  const refocus = active && Object.hasOwn(active, 'mcpKey') ? active.mcpKey : undefined;
  const buttons = [];
  const row = (label, key, aside) => {
    const node = mcpListButton(label, key, aside);
    buttons.push(node);
    return node;
  };
  const local = mcpEditors
    .map((editor) => [editor, mcpLabel(editor.nameInput.value)])
    .filter(([, label]) => shown(label))
    .map(([editor, label]) => row(label, editor));
  const groups = [mcpGroup(text.mcpOnChild, local, mcpEditors.length ? null : text.noMcp)];
  if (hostMcp.enabled) {
    const offers = hostOffers().filter((offer) => shown(offer.name)).map((offer) => row(
      offer.name, offer.name,
      el('span', { class: 'hint' }, hostApproved(offer) ? text.hostMcpApprovedStatus : text.hostMcpNeedsApproval),
    ));
    groups.push(mcpGroup(text.mcpFromHost, offers, hostOffers().length ? null : text.hostMcpEmpty));
  }
  byId('mcp-groups').replaceChildren(...groups);
  if (refocus !== undefined) buttons.find((node) => node.mcpKey === refocus)?.focus({ preventScroll: true });
}

// The right pane shows a hint (and a create action when nothing exists) while no entry is selected.
function renderMcpPlaceholder() {
  const empty = !mcpEditors.length && !hostOffers().length;
  byId('mcp-placeholder').hidden = selectedMcp !== null;
  // mcpSelect is defensive: ensureMcpSelection normally selects an entry whenever one exists.
  byId('mcp-placeholder-text').textContent = empty ? text.mcpNone : text.mcpSelect;
  byId('add-mcp-empty').hidden = !empty;
}

function selectMcp(key) {
  selectedMcp = key;
  for (const editor of mcpEditors) editor.hidden = editor !== key;
  renderHostOffer(typeof key === 'string' ? hostOffers().find(({ name }) => name === key) : undefined);
  renderMcpList();
  renderMcpPlaceholder();
}

// Keep the current selection when it still exists; otherwise take the first local entry, then the first offer.
function ensureMcpSelection() {
  const names = hostOffers().map(({ name }) => name);
  const kept = mcpEditors.includes(selectedMcp) || names.includes(selectedMcp);
  selectMcp(kept ? selectedMcp : (mcpEditors[0] ?? names[0] ?? null));
}

function renderHostOffer(offer) {
  const panel = byId('host-mcp-offers');
  panel.hidden = !offer;
  panel.replaceChildren();
  if (!offer) return;
  const { fingerprint } = hostMcp.catalog;
  const approved = hostApproved(offer);
  const versionChanged = Object.hasOwn(hostMcp.approved, offer.name) && !approved;
  const runLines = [
    offer.command ? text.hostMcpCommand(offer.command) : '',
    offer.args?.length ? text.hostMcpArgs(offer.args) : '',
    offer.cwd ? text.hostMcpCwd(offer.cwd) : '',
  ].filter(Boolean);
  const runs = el('div', { class: 'host-mcp-runs' }, runLines.map((line) => el('p', { class: 'hint' }, line)));
  const envNames = offer.env_names?.length ? text.hostMcpEnvNames(offer.env_names) : '';
  const envControl = el('span', { class: 'mono' }, envNames);
  let tools = text.hostMcpToolsUpstream;
  if (offer.name === 'kotoyose') tools = text.hostMcpDelegates(offer.tools);
  else if (offer.all_tools) tools = text.hostMcpAllTools;
  else if (offer.tools.length) tools = text.hostMcpTools(offer.tools);
  const action = button(approved ? text.hostMcpRevoke : text.hostMcpApprove, () => operate('host-mcp-message', action, async () => {
    await api('host-mcp', { fingerprint, name: offer.name, version: offer.version, approve: !approved });
    await loadHostMcp();
    message('host-mcp-message', approved ? text.hostMcpRevoked : text.hostMcpApproved);
  }));
  const status = el('div', { class: 'host-mcp-status' },
    el('span', {}, approved ? text.hostMcpApprovedStatus : text.hostMcpNeedsApproval),
    versionChanged ? el('span', { class: 'hint' }, text.hostMcpVersionChanged) : null,
    action);
  const rows = propertyRows([
    { label: text.hostMcpOfferedBy, control: el('span', { class: 'mono' }, fingerprint) },
    { label: text.version, control: el('span', { class: 'mono' }, offer.version) },
    { label: text.runs, control: runs },
    { label: text.tools, control: el('span', {}, tools) },
    { label: text.environment, control: envControl },
    { label: text.status, control: status },
  ]);
  rows.setRowHidden(runs, runLines.length === 0);
  rows.setRowHidden(envControl, !envNames);
  // Native append() would render a null child as the text "null".
  panel.append(
    el('h2', { class: 'card-title' }, offer.name),
    el('p', { class: 'hint' }, text.hostMcpScope),
    ...(offer.description ? [el('p', { class: 'hint' }, offer.description)] : []),
    rows,
  );
}

function removeMcp(editor) {
  const index = mcpEditors.indexOf(editor);
  mcpEditors.splice(index, 1);
  editor.remove();
  if (selectedMcp === editor) selectedMcp = mcpEditors[index] ?? mcpEditors[index - 1];
  ensureMcpSelection();
  policyEdits.markDirty();
}

function addMcp(name = '', entry = { args: [] }) {
  const editor = document.createElement('fieldset');
  editor.className = 'mcp-entry';
  editor.hidden = true;
  const heading = el('h2', { class: 'card-title' }, mcpLabel(name));
  const nameField = field(text.name, name, { required: true });
  nameField.input.setAttribute('aria-label', text.name);
  nameField.input.pattern = String.raw`[A-Za-z0-9_.\-]{1,64}`;
  nameField.input.title = text.mcpNameHint;
  nameField.input.addEventListener('input', () => {
    heading.textContent = mcpLabel(nameField.input.value);
    renderMcpList();
  });
  const description = field(text.description, entry.description || '');
  description.input.setAttribute('aria-label', text.description);
  const command = field(text.command, entry.command, { required: true, mono: true });
  command.input.setAttribute('aria-label', text.command);
  const args = policyList(entry.args, text.argument, text.addArgument, { mono: false });
  const env = kvEditor({
    value: entry.env, keyLabel: text.variableName, addLabel: text.addVariable,
    raw: {
      valueLabel: text.value, showLabel: text.show, hideLabel: text.hide,
      removeLabel: text.remove, duplicateError: text.duplicateMcpVariable,
    },
  });
  editor.append(heading, propertyRows([
    { label: text.name, control: nameField.input },
    { label: text.description, control: description.input },
    { label: text.command, control: command.input },
    { label: text.arguments, control: args.node },
    { label: text.environment, control: env.node },
  ]), el('div', { class: 'form-actions' }, button(text.remove, () => removeMcp(editor))));
  editor.nameInput = nameField.input;
  editor.readEntry = () => [nameField.input.value, {
    ...entry,
    command: command.input.value,
    description: description.input.value || null,
    args: args.read(),
    env: env.read(),
  }];
  byId('mcp').append(editor);
  mcpEditors.push(editor);
  return editor;
}

// The policy fieldset and the MCP editors follow the policy state; the list, search and host offers do not.
function setPolicyEditable(editable) {
  byId('policy-inputs').disabled = !editable;
  byId('mcp-inputs').disabled = !editable;
  byId('add-mcp').disabled = byId('add-mcp-empty').disabled = !editable;
}

export async function editPolicy(task) {
  if (policyBusy) return;
  policyBusy = true;
  setPolicyEditable(false);
  byId('reload-policy').disabled = true;
  renderPolicyActions();
  onPolicyChange();
  try {
    await task();
  } finally {
    policyBusy = false;
    if (!closed) {
      setPolicyEditable(Boolean(revision));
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
  byId('mcp').replaceChildren();
  mcpEditors = [];
  for (const [name, entry] of Object.entries(policy.mcp)) addMcp(name, entry || undefined);
  ensureMcpSelection();
  byId('local-llm').replaceChildren();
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
  hostMcp = { enabled, catalog, approved: approved ?? {} };
  ensureMcpSelection();
}

byId('reload-policy').onclick = async () => {
  if (!isPolicyDirty() || await confirmPolicyDiscard()) {
    operate('policy-message', null, loadPolicy);
    if (activePage === 'mcp') operate('host-mcp-message', null, loadHostMcp);
  }
};

byId('policy-form').addEventListener('input', policyEdits.markDirty);
byId('policy-form').addEventListener('change', policyEdits.markDirty);
byId('mcp-search').placeholder = text.searchMcpPlaceholder;
byId('mcp-search').addEventListener('input', (event) => {
  // Searching is not a policy edit: stop the event before the policy form marks itself dirty.
  event.stopPropagation();
  renderMcpList();
});
byId('mcp-search').addEventListener('change', (event) => event.stopPropagation());
// Enter in the search is an implicit submit of #policy-form; filtering must not save the policy.
byId('mcp-search').addEventListener('keydown', (event) => {
  if (event.key === 'Enter' && !event.isComposing) event.preventDefault();
});
const createMcp = () => {
  byId('mcp-search').value = '';
  const editor = addMcp();
  selectMcp(editor);
  editor.nameInput.focus();
  policyEdits.markDirty();
};
byId('add-mcp').onclick = byId('add-mcp-empty').onclick = createMcp;
byId('add-local-llm').onclick = () => {
  addLocalLlm().focus();
  policyEdits.markDirty();
};

byId('policy-form').onsubmit = async (event) => {
  event.preventDefault();
  if (closed || policyBusy || !revision) return;
  const invalid = Array.from(byId('policy-form').elements).find((control) => control.willValidate && !control.validity.valid);
  if (invalid) {
    // A hidden MCP editor cannot show its error, so select its entry first.
    const owner = mcpEditors.find((editor) => editor.contains(invalid));
    if (owner) selectMcp(owner);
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
