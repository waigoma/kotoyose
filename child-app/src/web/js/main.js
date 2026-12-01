import { text } from './text.js';
import { bindNavigation } from './nav.js';
import { operate, startSession } from './session.js';
import { stopHeartbeat, updateHeartbeat } from './status.js';
import { loadHostMcp, loadPolicy, observePolicy, policyDirty } from './pages/workspace.js';
import { isExpectedShutdown, loadSettings, renderHandoff } from './pages/settings.js';
import { bindProviders, enterProviders, updateProviderPolicyControls } from './pages/providers.js';

for (const element of document.querySelectorAll('[data-text]')) element.textContent = text[element.dataset.text];
for (const element of document.querySelectorAll('[data-aria]')) element.setAttribute('aria-label', text[element.dataset.aria]);

bindNavigation((page, changed) => {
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
});
bindProviders();

observePolicy(updateProviderPolicyControls);
document.addEventListener('child-session-closed', stopHeartbeat);
document.addEventListener('visibilitychange', updateHeartbeat);
startSession(isExpectedShutdown).then(updateHeartbeat);
