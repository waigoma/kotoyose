import { text } from './text.js';
import { byId } from './view.js';
import { closed, operate, startSession } from './session.js';
import { stopHeartbeat, updateHeartbeat } from './status.js';
import { loadHostMcp, loadPolicy, observePolicy, policyDirty } from './pages/workspace.js';
import { isExpectedShutdown, loadSettings, renderHandoff } from './pages/settings.js';
import { enterProviders, updateProviderPolicyControls } from '../providers.js';

for (const element of document.querySelectorAll('[data-text]')) element.textContent = text[element.dataset.text];
for (const element of document.querySelectorAll('[data-aria]')) element.setAttribute('aria-label', text[element.dataset.aria]);

export let activePage = 'connection';
function showMenu(open) {
  byId('sidebar').classList.toggle('is-menu-open', open);
  byId('menu').setAttribute('aria-expanded', String(open));
}

const tabs = [...document.querySelectorAll('button[data-page]')];
export function selectPage(page) {
  if (closed) return;
  const changed = page !== activePage;
  activePage = page;
  document.querySelectorAll('.page').forEach((section) => { section.hidden = section.id !== page; });
  for (const item of tabs) {
    if (item.dataset.page === page) item.setAttribute('aria-current', 'page');
    else item.removeAttribute('aria-current');
  }
  showMenu(false);
  renderHandoff();
  updateHeartbeat();
  if (page === 'workspace') {
    if (!policyDirty) operate('policy-message', null, loadPolicy);
    operate('host-mcp-message', null, loadHostMcp);
  }
  if (page === 'providers' && changed) enterProviders();
  if (page === 'settings') {
    operate('idle-message', null, loadSettings);
  }
}

for (const tab of tabs) tab.addEventListener('click', () => selectPage(tab.dataset.page));
byId('menu').onclick = () => showMenu(byId('menu').getAttribute('aria-expanded') !== 'true');

observePolicy(updateProviderPolicyControls);
document.addEventListener('child-session-closed', stopHeartbeat);
document.addEventListener('visibilitychange', updateHeartbeat);
startSession(isExpectedShutdown).then(updateHeartbeat);
