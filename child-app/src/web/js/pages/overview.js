import { text } from '../text.js';
import { button, byId, element, message, show } from '../view.js';
import { closed, hasSession } from '../session.js';
import { selectPage } from '../nav.js';
import { dot, statusChip } from '../console/components/badge.js';
import {
  loadingProviders, loginStates, matchesLogin, observeProviders, providers, providersWithLoginProblems, selectProvider,
} from '../providers/store.js';
import { savedPolicy } from './workspace.js';

const loginBadges = {
  logged_in: ['positive', text.loggedIn],
  logged_out: ['warning', text.loggedOut],
  login_required: ['warning', text.loginExpired],
  failed: ['negative', text.overviewLoginFailed],
  running: ['positive', text.loginStarting],
  cancelled: ['', text.loginCancelled],
  unknown: ['', text.loginUnknown],
};

function providerBadge({ provider, offer, unavailable, cliAvailable, checkLogin }) {
  if (unavailable) return ['', text.providerNotAvailable];
  if (offer && !offer.is_native && offer.status !== 'approved') return ['warning', text.providerApproval];
  const state = loginStates.get(provider.id)?.state;
  if (Object.hasOwn(loginBadges, state)) return loginBadges[state];
  if (state === 'checking') return ['', text.checkingLogin];
  if (!cliAvailable) return ['', text.providerNotInstalled];
  if (checkLogin && !state) return ['', text.checkingLogin];
  return ['', checkLogin ? text.loginUnknown : text.providerReady];
}

function providerUse({ provider, offer }) {
  return [
    savedPolicy?.adapters.includes(provider.driver) && text.providerUsedHere,
    savedPolicy?.logins.some((name) => matchesLogin(provider, name)) && text.providerSharesQuota,
  ].filter(Boolean).join(' · ') || (offer ? text.providerOffered : '');
}

async function openProvider(id) {
  await selectPage('providers');
  selectProvider(id);
}

function providerRow(row) {
  const { provider, unavailable } = row;
  const [tone, label] = providerBadge(row);
  const entry = unavailable ? element('div') : button('', () => openProvider(provider.id));
  entry.className = 'overview-provider-row';
  const state = element('span', 'row-status');
  state.append(dot(tone), element('span', '', label));
  entry.append(element('span', '', provider.name), state, element('span', 'hint', providerUse(row)));
  const item = element('li');
  item.append(entry);
  return item;
}

function loginCard({ provider }) {
  const view = loginStates.get(provider.id);
  const [tone, label] = loginBadges[view.state];
  const card = element('article', 'card overview-attention-card');
  const copy = element('div');
  copy.append(
    element('h3', 'card-title', text.overviewLoginProblem(provider.name, label)),
    element('p', 'hint', view.message || text.overviewLoginDetail),
  );
  const action = button(text.logIn, () => openProvider(provider.id));
  action.className += ' btn-primary';
  card.append(dot(tone), copy, action);
  return card;
}

function updateAttentionVisibility() {
  byId('overview-attention').hidden = !byId('overview-login-problems').children.length
    && byId('overview-update').hidden && byId('overview-enrollment').hidden;
}

export function renderOverviewProviders() {
  const problems = providersWithLoginProblems();
  byId('overview-login-problems').replaceChildren(...problems.map(loginCard));
  byId('overview-provider-rows').replaceChildren(...providers.map(providerRow));
  byId('overview-provider-empty').hidden = closed || Boolean(loadingProviders) || !hasSession() || providers.length > 0;
  byId('overview-check-all').disabled = closed || Boolean(loadingProviders) || !hasSession();
  const count = byId('provider-attention-count');
  count.textContent = problems.length ? String(problems.length) : '';
  count.hidden = !problems.length;
  updateAttentionVisibility();
}

export function renderOverviewStatus({ link, version, bytes, enrolled, needsEnrollment }) {
  const disconnected = enrolled && link.connection !== 'connected';
  byId('overview-enrollment').hidden = !needsEnrollment && !disconnected;
  message('overview-enrollment-title', enrolled ? text.notConnected : text.notEnrolled);
  message('overview-enrollment-detail', enrolled ? text.overviewConnectionDetail : text.overviewEnrollDetail);
  const action = byId('overview-connection');
  action.textContent = enrolled ? text.connection : text.enroll;
  action.onclick = enrolled ? () => selectPage('settings/connection') : () => {
    const field = byId('child-name');
    field.scrollIntoView?.({ block: 'center' });
    field.focus({ preventScroll: true });
  };
  updateAttentionVisibility();

  const busy = link.work > 0;
  const runnerLabel = busy ? text.runnerBusy : text.runnerStatusIdle;
  const runner = byId('runner');
  if (runner.textContent !== runnerLabel) {
    runner.replaceChildren(statusChip({ tone: busy ? 'positive' : '', label: runnerLabel }));
  }
  show('memory', link.runner ? (bytes == null ? text.noMemory : text.memoryMiB(bytes)) : null);
  message('versions', text.overviewVersions(version, link.host_version));
  byId('overview-facts').hidden = false;
}

export function renderOverviewUpdate(update, work, restartNeeded) {
  const deferred = update?.phase === 'deferred';
  byId('overview-update').hidden = !deferred && !restartNeeded;
  if (deferred || restartNeeded) {
    message('overview-update-title', text.overviewUpdateReady(deferred ? update?.offer?.version : undefined));
    message('overview-update-detail', deferred
      ? (work ? text.overviewUpdateBusy : text.overviewUpdateIdle)
      : text.overviewInstalledUpdate);
  }
  updateAttentionVisibility();
}

export function bindOverview(refresh, restart) {
  byId('overview-check-all').onclick = () => refresh({ messageId: 'overview-provider-message', endpoint: 'components/check' });
  byId('overview-restart').onclick = (event) => restart(event.currentTarget);
  observeProviders((change) => {
    if (change !== 'selection') renderOverviewProviders();
  });
}
