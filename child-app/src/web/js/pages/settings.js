import { text } from '../text.js';
import { confirmAction, byId, message, show } from '../view.js';
import { api, closeSession, closed, operate, request } from '../session.js';
import { activePage } from '../nav.js';
import { refreshStatus } from '../status.js';
import { confirmInterruption } from './connection.js';
import { isPolicyDirty } from './workspace.js';
import { renderOverviewUpdate } from './overview.js';

let settingsRevision;
let idleBusy = false;

let appUpdateRequestPending = false;
let appUpdateView;
let appUpdateStream;
let appUpdateSupported;
let appUpdateWork = 0;
let appRestartNeeded = false;
let appActionPending = false;

function restartAvailable() {
  const phase = appUpdateView?.phase;
  return !updating(phase) && (appRestartNeeded || phase === 'deferred');
}

function updating(phase) {
  return ['requested', 'downloading', 'verifying', 'waiting', 'installing'].includes(phase);
}

function renderUpdate(update) {
  const { offer, phase, received, error, retry_after: retryAfter, expected_shutdown: handoff } = update ?? {};
  const newHandoff = handoff && !appUpdateView?.expected_shutdown;
  appUpdateView = update;
  byId('update-card').hidden = false;
  show('update-offer', offer ? text.updateAvailable(offer) : null);
  const canStart = !!offer && appUpdateSupported && phase === 'idle';
  byId('update-start').hidden = !canStart;
  byId('update-start').disabled = appUpdateRequestPending || !!retryAfter;
  byId('update-defer-field').hidden = !canStart;
  byId('update-interrupt').hidden = phase !== 'waiting' || !appUpdateWork;
  const progress = byId('update-progress');
  progress.hidden = !['downloading', 'verifying', 'installing'].includes(phase);
  if (phase === 'downloading' && offer) {
    progress.max = offer.size;
    progress.value = received;
  } else {
    progress.removeAttribute('value');
  }
  const handoffMessage = handoff ? text.updateHandoff(offer.version) : null;
  const next = {
    requested: text.loading,
    downloading: offer && text.updateDownloading(received, offer.size),
    verifying: text.updateVerifying,
    waiting: text.updateWaiting(appUpdateWork),
    deferred: text.updateDeferred,
    installing: handoffMessage ?? text.updateInstalling(offer?.version ?? ''),
  };
  const updateStatus = next[phase] ?? (offer || error ? null : text.noUpdate);
  show('update-state', appUpdateSupported === false ? text.updateManual :
    (canStart && retryAfter ? text.updateRetry(retryAfter) : updateStatus));
  show('update-handoff', activePage === 'settings/updates' ? null : handoffMessage);
  message('update-error', text.updateError(error), !!error);
  const restart = byId('menu-restart-update');
  const canRestart = restartAvailable();
  if (!canRestart && document.activeElement === restart) byId('account-button').focus();
  restart.hidden = !canRestart;
  renderOverviewUpdate(update, { work: appUpdateWork, canRestart, availableOffer: canStart ? offer : null });
  if (newHandoff) void api('update', { action: 'acknowledge' }).catch(() => {});
}

function watchUpdate(download) {
  appUpdateStream ??= operate('update-message', null, async () => {
    const response = await request('update', download, true);
    const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
    let pending = '';
    while (!closed) {
      const { value, done } = await reader.read();
      if (done || closed) break;
      const lines = (pending + value).split('\n');
      pending = lines.pop();
      for (const line of lines) renderUpdate(JSON.parse(line));
    }
  }).finally(() => { appUpdateStream = undefined; });
  return appUpdateStream;
}

export function isExpectedShutdown() {
  return Boolean(appUpdateView?.expected_shutdown);
}

export function renderHandoff() {
  show('update-handoff', activePage !== 'settings/updates' && isExpectedShutdown()
    ? text.updateHandoff(appUpdateView.offer.version) : null);
}

export function renderAppUpdate(update, canUpdate, work, restartNeeded) {
  appRestartNeeded = restartNeeded && update?.phase !== 'deferred';
  appUpdateSupported = canUpdate;
  appUpdateWork = work;
  if (appUpdateStream || (isExpectedShutdown() && !update?.error)) {
    renderUpdate(appUpdateView);
  } else {
    renderUpdate(update);
    if (updating(update?.phase) && !update.expected_shutdown) watchUpdate();
  }
  return updating(appUpdateView?.phase);
}

export async function loadSettings() {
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
    byId('repair-log-hint').hidden = !settings.can_open_logs;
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

export function enterLogs() {
  byId('log-panel').open = true;
  return operate('logs-message', null, () => Promise.all([loadLogs(), loadSettings()]));
}

byId('refresh-logs').onclick = (event) => operate('logs-message', event.currentTarget, loadLogs);
byId('open-logs').onclick = (event) => operate('logs-message', event.currentTarget, () => api('open-logs', {}));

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

byId('update-start').onclick = async (event) => {
  const { offer, retry_after } = appUpdateView ?? {};
  if (!offer || appUpdateRequestPending || retry_after) return;
  const button = event.currentTarget;
  button.disabled = true;
  appUpdateRequestPending = true;
  try {
    await watchUpdate({ action: 'download', sha256: offer.sha256, defer: byId('update-defer').checked });
  } finally {
    appUpdateRequestPending = false;
    if (!closed) button.disabled = !!appUpdateView?.retry_after;
  }
};

byId('update-interrupt').onclick = (event) => operate('update-message', event.currentTarget, async () => {
  const link = await refreshStatus();
  if (!link.work || !(await confirmAction(text.exitInterrupt(link.work)))) return;
  await api('update', { action: 'interrupt' });
});

function appAction(restart, button) {
  if (closed || appActionPending) return;
  appActionPending = true;
  return operate('action-message', button, async () => {
    if (isPolicyDirty() && !await confirmAction(text.discardPolicyBeforeExit)) return;
    const link = await refreshStatus();
    if (restart && !restartAvailable()) return;
    const appliesUpdate = restart && appUpdateView?.phase === 'deferred';
    const interrupt = await confirmInterruption(link);
    if (interrupt === null) return;
    const result = await api('action', { restart, interrupt });
    message('action-message', result.message);
    if (appliesUpdate) watchUpdate();
    else closeSession();
  }).finally(() => { appActionPending = false; });
}

export const restartToUpdate = (button) => appAction(true, button);

byId('menu-restart-update').onclick = (event) => restartToUpdate(event.currentTarget);
byId('menu-stop').onclick = (event) => appAction(false, event.currentTarget);
