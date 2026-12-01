import { text } from '../text.js';
import { confirmAction, byId, message, show } from '../view.js';
import { api, closeSession, closed, operate, request } from '../session.js';
import { activePage } from '../nav.js';
import { refreshStatus } from '../status.js';
import { confirmInterruption } from './connection.js';

let settingsRevision;
let idleBusy = false;

let appUpdateRequestPending = false;
let appUpdateView;
let appUpdateStream;
let appUpdateSupported;
let appRestartNeeded;
let appUpdateWork = 0;

function updating(phase) {
  return ['requested', 'downloading', 'verifying', 'waiting', 'installing'].includes(phase);
}

function renderUpdate(update) {
  const { offer, phase, received, error, retry_after: retryAfter, expected_shutdown: handoff } = update ?? {};
  const newHandoff = handoff && !appUpdateView?.expected_shutdown;
  appUpdateView = update;
  byId('update-card').hidden = appUpdateSupported !== false && !offer && !error && !updating(phase);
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
  show('update-state', appUpdateSupported === false ? text.updateManual :
    (canStart && retryAfter ? text.updateRetry(retryAfter) : (next[phase] ?? null)));
  show('update-handoff', activePage === 'settings' ? null : handoffMessage);
  message('update-error', text.updateError(error), !!error);
  const restart = byId('restart');
  const restartNeeded = phase === 'deferred' || (!updating(phase) && appRestartNeeded);
  if (restartNeeded && restart.hidden) byId('app-controls').open = true;
  restart.hidden = !restartNeeded;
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
  show('update-handoff', activePage !== 'settings' && isExpectedShutdown()
    ? text.updateHandoff(appUpdateView.offer.version) : null);
}

export function renderAppUpdate(update, canUpdate, restartNeeded, work) {
  appUpdateSupported = canUpdate;
  appRestartNeeded = restartNeeded && update?.phase !== 'deferred';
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

byId('log-panel').addEventListener('toggle', (event) => {
  if (event.currentTarget.open && !closed) operate('logs-message', null, loadLogs);
});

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

for (const id of ['restart', 'stop']) {
  byId(id).onclick = (event) => operate('action-message', event.currentTarget, async () => {
    const interrupt = await confirmInterruption();
    if (interrupt === null) return;
    const appliesUpdate = id === 'restart' && appUpdateView?.phase === 'deferred';
    const result = await api('action', { restart: id === 'restart', interrupt });
    message('action-message', result.message);
    if (appliesUpdate) watchUpdate();
    else closeSession();
  });
}

