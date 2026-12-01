import { text } from './text.js';
import { byId, message, show } from './view.js';
import { api, closed, hasSession, operate } from './session.js';
import { activePage, selectPage } from './main.js';
import { renderAppUpdate } from './pages/settings.js';
import { dot, statusChip } from './console/components/badge.js';
import { errorState, notice } from './console/components/states.js';

export let enrollmentNeeded;
let heartbeatTimer;

export function stopHeartbeat() {
  clearInterval(heartbeatTimer);
  heartbeatTimer = undefined;
}

function renderStatus({ link, enrolled, version, runner_bytes: bytes, update, can_update, restart_needed }) {
  if (closed) return link;
  const needsEnrollment = !enrolled || ['unregistered', 'stopped'].includes(link.connection);
  let state = text.notEnrolled;
  let tone = '';
  if (enrolled) {
    if (link.connection === 'connected') {
      state = text.connected;
      tone = 'positive';
    } else if (needsEnrollment) {
      state = text.notConnected;
      tone = 'negative';
    } else {
      state = text.reconnecting;
      tone = 'warning';
    }
  }
  message('connection-state', state);
  show('connection-address', link.host);
  byId('connection-dot').className = byId('details-dot').className = dot(tone).className.trim();

  const form = byId('enroll-form');
  const enrollment = byId(needsEnrollment ? 'connection-enrollment' : 'settings-enrollment');
  if (form.parentElement !== enrollment) enrollment.append(form);
  byId('connection-enrollment').hidden = !needsEnrollment;
  byId('re-enroll').hidden = !enrolled || needsEnrollment;
  message('enroll-submit', enrolled ? text.enrollAgain : text.enroll);
  byId('connection-card').hidden = !enrolled;
  byId('refresh-status').hidden = needsEnrollment;

  message('connection-summary', text.connectionSummary(state, link.host));
  message('versions', text.versionLine(version, link.host_version));
  show('last-error', needsEnrollment ? null : link.error);
  const applying = byId('applying-policy');
  applying.hidden = !link.applying_policy;
  if (!applying.hidden && !applying.children.length) {
    applying.append(notice(text.applyingPolicy, { tone: 'info' }));
  }
  const reason = byId('enrollment-reason');
  reason.hidden = link.error == null;
  if (reason.textContent !== (link.error ?? '')) {
    reason.replaceChildren(...(link.error ? [errorState(link.error)] : []));
  }
  const runnerLabel = link.runner ? text.running : text.idle;
  const runner = byId('runner');
  if (runner.textContent !== runnerLabel) {
    runner.replaceChildren(statusChip({ tone: link.runner ? 'positive' : '', label: runnerLabel }));
  }
  show('memory', link.runner ? (bytes == null ? text.noMemory : text.memoryMiB(bytes)) : null);
  message('interrupt-hint', link.work ? text.exitInterrupt(link.work) : '');
  const updateInProgress = renderAppUpdate(update, can_update, restart_needed, link.work);
  const navigate = !updateInProgress &&
    (enrollmentNeeded === undefined || (needsEnrollment && !enrollmentNeeded));
  enrollmentNeeded = needsEnrollment;
  if (navigate) {
    selectPage(needsEnrollment ? 'connection' : 'providers');
  }
  return link;
}

export let statusRequest;
export function refreshStatus() {
  statusRequest ??= api('status').then(renderStatus).finally(() => { statusRequest = undefined; });
  return statusRequest;
}

export function updateHeartbeat() {
  stopHeartbeat();
  if (closed || !hasSession() || document.visibilityState !== 'visible') return;
  const heartbeat = () => operate('status-message', null, refreshStatus);
  heartbeatTimer = setInterval(heartbeat, { connection: 5_000, settings: 1_000 }[activePage] ?? 60_000);
  heartbeat();
}
