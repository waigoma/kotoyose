import { text } from './text.js';
import { byId } from './view.js';
import { closed } from './session.js';

// Pages rendered in the shared #settings section: the Settings pages plus the two main-nav pages that edit policy.
const sectionPages = {
  'settings/connection': ['connection', 'connectionLead'],
  'settings/updates': ['updates', 'updatesLead'],
  'settings/startup': ['startup', 'startupLead'],
  'settings/sandbox': ['sandbox', 'sandboxLead'],
  'settings/local-llms': ['localLlms', 'localLlmsLead'],
  'settings/session-history': ['sessionHistory', 'sessionHistoryLead'],
  'settings/logs': ['logs', 'logsLead'],
  mcp: ['mcpServers', 'mcpLead'],
  folders: ['folders', 'foldersLead'],
};
const mainPages = new Set(['overview', 'providers', 'mcp', 'folders']);
// One shared policy document: switching between these pages keeps unsaved edits.
const policyPages = new Set(['mcp', 'folders', 'settings/sandbox', 'settings/local-llms', 'settings/session-history']);
// Page keys from before Folders and MCP servers moved to the main navigation.
const renamedPages = { 'settings/mcp': 'mcp', 'settings/folders': 'folders' };

const isSettingsPage = (page) => page.startsWith('settings/');
export const isPolicyPage = (page) => policyPages.has(page);

export let activePage = 'overview';
let previousMainPage = activePage;
let tabs;
let onSelect;
let beforeLeave;

function showDrawer(open) {
  byId('sidebar').classList.toggle('is-menu-open', open);
  byId('menu').setAttribute('aria-expanded', String(open));
}

function escapeAccount(event) {
  if (event.key !== 'Escape') return;
  event.preventDefault();
  event.stopPropagation();
  byId('account-button').focus();
  showAccount(false);
}

function showAccount(open) {
  byId('account-menu').hidden = !open;
  byId('account-button').setAttribute('aria-expanded', String(open));
  if (open) document.addEventListener('keydown', escapeAccount, true);
  else document.removeEventListener('keydown', escapeAccount, true);
}

function showSettings(page) {
  const settings = isSettingsPage(page);
  byId('main-nav').hidden = settings;
  byId('settings-nav').hidden = !settings;
  byId('settings-sidebar-head').hidden = !settings;
  byId('policy-panel').hidden = byId('policy-actions').hidden = !isPolicyPage(page);
  byId('policy-hint').hidden = byId('policy-message').hidden = !isPolicyPage(page);
  byId('add-mcp').hidden = page !== 'mcp';
  if (!Object.hasOwn(sectionPages, page)) return;
  const [title, lead] = sectionPages[page];
  byId('settings-title').textContent = text[title];
  byId('settings-lead').textContent = text[lead];
  document.querySelectorAll('[data-section]').forEach((section) => {
    section.hidden = section.dataset.section !== page;
  });
}

export async function selectPage(requested) {
  const page = renamedPages[requested] ?? requested;
  if (closed || !(mainPages.has(page) || Object.hasOwn(sectionPages, page))) return;
  const changed = page !== activePage;
  const pending = changed && beforeLeave(activePage, page);
  if (pending && (!(await pending) || closed)) return;

  const previousPage = activePage;
  activePage = page;
  if (!isSettingsPage(page)) previousMainPage = page;
  document.querySelectorAll('.page').forEach((section) => {
    section.hidden = section.id !== (Object.hasOwn(sectionPages, page) ? 'settings' : page);
  });
  for (const item of tabs) {
    if (item.dataset.page === page) item.setAttribute('aria-current', 'page');
    else item.removeAttribute('aria-current');
  }
  showSettings(page);
  showAccount(false);
  showDrawer(false);
  onSelect(page, changed, previousPage);
}

export function bindNavigation(handler, guard) {
  onSelect = handler;
  beforeLeave = guard;
  tabs = [...document.querySelectorAll('button[data-page]')];
  for (const tab of tabs) tab.addEventListener('click', () => selectPage(tab.dataset.page));
  byId('settings-back').addEventListener('click', () => selectPage(previousMainPage));
  byId('menu').onclick = () => {
    showAccount(false);
    showDrawer(byId('menu').getAttribute('aria-expanded') !== 'true');
  };

  const account = byId('account-controls');
  const trigger = byId('account-button');
  trigger.onclick = () => showAccount(byId('account-menu').hidden);
  document.addEventListener('click', (event) => {
    if (!account.contains(event.target)) showAccount(false);
  });
  account.addEventListener('focusout', (event) => {
    if (!account.contains(event.relatedTarget)) showAccount(false);
  });
  const closeAccount = () => {
    trigger.focus();
    showAccount(false);
  };
  byId('menu-settings').addEventListener('click', () => {
    closeAccount();
    return selectPage('settings/connection');
  });
  byId('menu-restart-update').addEventListener('click', closeAccount);
  byId('menu-stop').addEventListener('click', closeAccount);
  document.addEventListener('child-session-closed', () => {
    showAccount(false);
    showDrawer(false);
  });
}
