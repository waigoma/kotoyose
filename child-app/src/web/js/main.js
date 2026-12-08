import { text } from './text.js';
import { bindNavigation, isPolicyPage } from './nav.js';
import { closed, hasSession, operate, startSession } from './session.js';
import { stopHeartbeat, updateHeartbeat } from './status.js';
import { loadHostMcp, loadPolicy, observePolicy, isPolicyDirty, discardPolicyEdits } from './pages/workspace.js';
import { enterLogs, isExpectedShutdown, loadSettings, renderHandoff, restartToUpdate } from './pages/settings.js';
import { bindProviders, enterProviders, updateProviderPolicyControls } from './pages/providers.js';
import { bindOverview, renderOverviewProviders } from './pages/overview.js';
import { checkProviderLogins, components, declarations, loadProviders, loadingProviders, resetProviders } from './providers/store.js';
import { message } from './view.js';

for (const element of document.querySelectorAll('[data-text]')) element.textContent = text[element.dataset.text];
for (const element of document.querySelectorAll('[data-aria]')) element.setAttribute('aria-label', text[element.dataset.aria]);

async function refreshProviders({ messageId, endpoint }) {
  if (closed || loadingProviders) return;
  const otherMessage = messageId === 'components-message' ? 'overview-provider-message' : 'components-message';
  message(otherMessage);
  message('declaration-message');
  message(messageId, text.checkingProviders);
  const { componentError, declarationError } = await loadProviders(endpoint);
  if (closed) return;
  message('components-message', componentError, Boolean(componentError));
  message('declaration-message', declarationError, Boolean(declarationError));
  const overviewError = componentError || declarationError || components.error || declarations.error;
  message('overview-provider-message', overviewError, Boolean(overviewError));
  checkProviderLogins();
}

bindNavigation((page, changed, previousPage) => {
  renderHandoff();
  updateHeartbeat();
  if (isPolicyPage(page) && !isPolicyPage(previousPage)) operate('policy-message', null, loadPolicy);
  if (page === 'settings/mcp' && changed) operate('host-mcp-message', null, loadHostMcp);
  if (page === 'providers' && changed) enterProviders(refreshProviders);
  if (changed && page === 'settings/logs') enterLogs();
  if (changed && (page === 'settings/startup' || page === 'settings/logs')) {
    operate(page === 'settings/logs' ? 'logs-message' : 'idle-message', null, loadSettings);
  }
}, (page, nextPage) => isPolicyPage(page) && !isPolicyPage(nextPage) && isPolicyDirty() && discardPolicyEdits());
bindProviders(refreshProviders);
bindOverview(refreshProviders, restartToUpdate);

observePolicy(() => {
  updateProviderPolicyControls();
  renderOverviewProviders();
});
document.addEventListener('child-session-closed', stopHeartbeat);
document.addEventListener('child-session-closed', () => {
  resetProviders();
  message('overview-provider-message');
  message('components-message');
  message('declaration-message');
});
document.addEventListener('child-enrolled', async () => {
  await loadingProviders;
  refreshProviders({ messageId: 'overview-provider-message' });
});
document.addEventListener('visibilitychange', updateHeartbeat);
startSession(isExpectedShutdown).then(() => {
  updateHeartbeat();
  if (!hasSession()) return;
  operate('provider-policy-message', null, loadPolicy);
  refreshProviders({ messageId: 'overview-provider-message' });
});
