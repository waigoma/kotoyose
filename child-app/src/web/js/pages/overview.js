import { text } from '../text.js';
import { button, byId, element, message, show } from '../view.js';
import { closed, hasSession } from '../session.js';
import { selectPage } from '../nav.js';
import { dot, statusChip } from '../console/components/badge.js';
import {
  loadingProviders, loginStates, matchesLogin, observeProviders, providers, providersWithLoginProblems, selectProvider,
} from '../providers/store.js';
import { loginBadges, needsAttention, providerBadge } from '../providers/status.js';
import { savedPolicy } from './workspace.js';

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
  const [tone, label] = providerBadge(row, loginStates.get(provider.id)?.state);
  const entry = unavailable ? element('div') : button('', () => openProvider(provider.id));
  entry.className = 'overview-provider-row';
  const state = element('span', 'row-status');
  state.append(dot(tone), element('span', '', label));
  const name = element('span', '', row.name.product);
  if (row.name.vendor) name.append(element('small', 'hint provider-vendor', row.name.vendor));
  entry.append(name, state, element('span', 'hint', providerUse(row)));
  const item = element('li');
  item.append(entry);
  return item;
}

function loginCard({ provider, name }) {
  const view = loginStates.get(provider.id);
  const [tone, label] = loginBadges[view.state];
  const card = element('article', 'card overview-attention-card');
  const copy = element('div');
  copy.append(
    element('h3', 'card-title', text.overviewLoginProblem(name.product, label)),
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
  const attention = providers.filter((row) => needsAttention(row, loginStates.get(row.provider.id)?.state)).length;
  count.textContent = attention ? String(attention) : '';
  count.hidden = !attention;
  updateAttentionVisibility();
}

export function renderOverviewStatus({ link, version, bytes, enrolled, needsEnrollment }) {
  const disconnected = enrolled && link.connection !== 'connected';
  byId('overview-enrollment').hidden = !needsEnrollment && !disconnected;
  message('overview-enrollment-title', enrolled ? text.notConnected : text.notEnrolled);
  message('overview-enrollment-detail', needsEnrollment ? text.overviewEnrollDetail : text.overviewConnectionDetail);
  const action = byId('overview-connection');
  action.textContent = needsEnrollment ? text.enroll : text.connection;
  action.onclick = needsEnrollment ? () => {
    const field = byId('child-name');
    field.scrollIntoView?.({ block: 'center' });
    field.focus({ preventScroll: true });
  } : () => selectPage('settings/connection');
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

export function renderOverviewUpdate(update, { work, canRestart, availableOffer }) {
  const deferred = update?.phase === 'deferred';
  const action = byId('overview-restart');
  byId('overview-update').hidden = !canRestart && !availableOffer;
  if (canRestart) {
    message('overview-update-title', text.overviewUpdateReady(deferred ? update?.offer?.version : undefined));
    message('overview-update-detail', deferred
      ? (work ? text.overviewUpdateBusy : text.overviewUpdateIdle)
      : text.overviewInstalledUpdate);
    action.textContent = text.restartToUpdate;
    action.value = 'restart';
  } else if (availableOffer) {
    message('overview-update-title', text.overviewUpdateAvailable(availableOffer));
    message('overview-update-detail', text.overviewUpdateAvailableDetail);
    action.textContent = text.openUpdates;
    action.value = 'open-updates';
  }
  updateAttentionVisibility();
}

export function bindOverview(refresh, restart) {
  byId('overview-check-all').onclick = () => refresh({ messageId: 'overview-provider-message', endpoint: 'components/check' });
  byId('overview-restart').onclick = (event) => event.currentTarget.value === 'open-updates'
    ? selectPage('settings/updates')
    : restart(event.currentTarget);
  observeProviders((change) => {
    if (change !== 'selection') renderOverviewProviders();
  });
}
