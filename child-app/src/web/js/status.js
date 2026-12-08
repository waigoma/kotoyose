import { text } from './text.js';
import { byId, message, show } from './view.js';
import { api, closed, hasSession, operate } from './session.js';
import { activePage, selectPage } from './nav.js';
import { renderAppUpdate } from './pages/settings.js';
import { dot, statusChip } from './console/components/badge.js';
import { errorState, notice } from './console/components/states.js';

let enrollmentNeeded;
let heartbeatTimer;

export function stopHeartbeat() {
  clearInterval(heartbeatTimer);
  heartbeatTimer = undefined;
}

function renderStatus({ link, enrolled, name, version, runner_bytes: bytes, update, can_update, restart_needed }) {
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
  const childName = (enrolled && name) || text.notEnrolled;
  message('account-name', childName);
  message('account-menu-name', childName);
  message('account-tile', Array.from(childName)[0].toUpperCase());
  message('account-version', text.accountVersion(version, link.host));
  const accountStatus = link.host && state === text.connected ? text.connectedTo(link.host) : state;
  message('connection-state', accountStatus);
  byId('connection-state').setAttribute('title', accountStatus);
  byId('connection-dot').className = byId('details-dot').className = dot(tone).className.trim();

  const form = byId('enroll-form');
  const enrollment = byId(needsEnrollment ? 'connection-enrollment' : 'settings-enrollment');
  if (form.parentElement !== enrollment) enrollment.append(form);
  byId('connection-enrollment').hidden = !needsEnrollment;
  byId('re-enroll').hidden = !enrolled || needsEnrollment;
  message('enroll-submit', enrolled ? text.enrollAgain : text.enroll);
  byId('connection-card').hidden = !enrolled;
  byId('refresh-status').hidden = needsEnrollment;

  byId('settings-connection-card').hidden = !enrolled;
  byId('settings-enrollment-hint').hidden = !needsEnrollment;
  const summary = text.connectionSummary(state, link.host);
  const versions = text.versionLine(version, link.host_version);
  for (const id of ['connection-summary', 'settings-connection-summary']) message(id, summary);
  for (const id of ['versions', 'settings-versions']) message(id, versions);
  show('last-error', needsEnrollment ? null : link.error);
  show('settings-connection-error', link.error);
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
  const updateInProgress = renderAppUpdate(update, can_update, link.work, restart_needed);
  const navigate = !updateInProgress && needsEnrollment && enrollmentNeeded === false;
  enrollmentNeeded = needsEnrollment;
  if (navigate) {
    selectPage('overview');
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
  heartbeatTimer = setInterval(heartbeat, { overview: 5_000, 'settings/connection': 5_000, 'settings/updates': 1_000 }[activePage] ?? 60_000);
  heartbeat();
}
