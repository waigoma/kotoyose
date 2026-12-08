import { text } from './text.js';
import { byId } from './view.js';
import { closed } from './session.js';

const settingsPages = {
  'settings/connection': ['connection', 'connectionLead'],
  'settings/updates': ['updates', 'updatesLead'],
  'settings/startup': ['startup', 'startupLead'],
  'settings/sandbox': ['sandbox', 'sandboxLead', 'policy'],
  'settings/folders': ['folders', 'foldersLead', 'policy'],
  'settings/local-llms': ['localLlms', 'localLlmsLead', 'policy'],
  'settings/mcp': ['mcpServers', 'mcpLead', 'policy'],
  'settings/session-history': ['sessionHistory', 'sessionHistoryLead', 'policy'],
  'settings/logs': ['logs', 'logsLead'],
};

export const isPolicyPage = (page) => settingsPages[page]?.[2] === 'policy';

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
  const settings = Object.hasOwn(settingsPages, page);
  byId('main-nav').hidden = settings;
  byId('settings-nav').hidden = !settings;
  byId('settings-sidebar-head').hidden = !settings;
  byId('policy-panel').hidden = byId('policy-actions').hidden = !isPolicyPage(page);
  if (!settings) return;
  const [title, lead] = settingsPages[page];
  byId('settings-title').textContent = text[title];
  byId('settings-lead').textContent = text[lead];
  document.querySelectorAll('[data-section]').forEach((section) => {
    section.hidden = section.dataset.section !== page;
  });
}

export async function selectPage(page) {
  const settings = Object.hasOwn(settingsPages, page);
  if (closed || (!settings && page !== 'overview' && page !== 'providers')) return;
  const changed = page !== activePage;
  const pending = changed && beforeLeave(activePage, page);
  if (pending && (!(await pending) || closed)) return;

  const previousPage = activePage;
  activePage = page;
  if (!settings) previousMainPage = page;
  document.querySelectorAll('.page').forEach((section) => {
    section.hidden = section.id !== (settings ? 'settings' : page);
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
