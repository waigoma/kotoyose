import { text } from './text.js';
import { bindNavigation, isPolicyPage } from './nav.js';
import { operate, startSession } from './session.js';
import { stopHeartbeat, updateHeartbeat } from './status.js';
import { loadHostMcp, loadPolicy, observePolicy, isPolicyDirty, discardPolicyEdits } from './pages/workspace.js';
import { enterLogs, isExpectedShutdown, loadSettings, renderHandoff } from './pages/settings.js';
import { bindProviders, enterProviders, updateProviderPolicyControls } from './pages/providers.js';

for (const element of document.querySelectorAll('[data-text]')) element.textContent = text[element.dataset.text];
for (const element of document.querySelectorAll('[data-aria]')) element.setAttribute('aria-label', text[element.dataset.aria]);

bindNavigation((page, changed, previousPage) => {
  renderHandoff();
  updateHeartbeat();
  if (isPolicyPage(page) && !isPolicyPage(previousPage)) operate('policy-message', null, loadPolicy);
  if (page === 'settings/mcp' && changed) operate('host-mcp-message', null, loadHostMcp);
  if (page === 'providers' && changed) enterProviders();
  if (changed && page === 'settings/logs') enterLogs();
  if (changed && (page === 'settings/startup' || page === 'settings/logs')) {
    operate(page === 'settings/logs' ? 'logs-message' : 'idle-message', null, loadSettings);
  }
}, (page, nextPage) => isPolicyPage(page) && !isPolicyPage(nextPage) && isPolicyDirty() && discardPolicyEdits());
bindProviders();

observePolicy(updateProviderPolicyControls);
document.addEventListener('child-session-closed', stopHeartbeat);
document.addEventListener('visibilitychange', updateHeartbeat);
startSession(isExpectedShutdown).then(updateHeartbeat);
