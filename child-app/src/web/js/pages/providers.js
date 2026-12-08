import { text } from '../text.js';
import { byId, checkBox, element, message } from '../view.js';
import { api, closed, operate } from '../session.js';
import { activePage } from '../nav.js';
import {
  availableAdapters, editPolicy, loadPolicy, policyBusy, isPolicyDirty, policyError,
  revision, savedPolicy, savePolicy, setAvailableAdapters,
} from './workspace.js';

import { renderDeclarationCard } from '../providers/declaration-card.js';
import { createLoginControls } from '../providers/login.js';

import {
  checkProviderLogin, components, declarations, loadDeclarations, loadingProviders,
  matchesLogin, observeProviders, providers, selectedProvider,
} from '../providers/store.js';

const providerCards = new Map();
export const declarationCards = new Map();
const login = createLoginControls(() => [...providerCards.values(), ...declarationCards.values()], () => loadingProviders);
const reloadDeclaration = {
  current: (id) => declarationCards.get(id),
  async load(id, view) {
    try {
      await loadDeclarations(view);
    } catch (error) {
      if (!closed) message('declaration-message', error.message || text.declarationLoadFailed, true);
      return;
    }
    if (closed) return;
    message('declaration-message');
    if (declarationCards.size && revision) {
      await operate('provider-policy-message', null, async () => {
        const policy = await api('policy');
        if (closed) return;
        setAvailableAdapters(policy.available_adapters);
        updateProviderPolicyControls();
      });
    }
    const current = declarationCards.get(id);
    if (current?.provider.local_login) checkProviderLogin(current.provider.id);
  },
};

export function updateProviderPolicyControls() {
  const readonly = closed || !revision || policyBusy || Boolean(policyError);
  for (const { provider, adapter, quota, unavailable } of providerCards.values()) {
    adapter.checked = savedPolicy?.adapters.includes(provider.driver) ?? false;
    quota.checked = savedPolicy?.logins.some((name) => matchesLogin(provider, name)) ?? false;
    const canUse = availableAdapters.includes(provider.driver);
    adapter.disabled = readonly || (!adapter.checked && !canUse);
    quota.disabled = readonly;
    unavailable.hidden = provider.packages.length > 0 && (!revision || canUse);
  }
  for (const { provider, offer, adapter, quota, refreshPrimary } of declarationCards.values()) {
    refreshPrimary();
    adapter.checked = savedPolicy?.adapters.includes(provider.driver) ?? false;
    const nativeReady = offer.is_native === true && offer.installed === true;
    const declarationReady = offer.status === 'approved' && offer.installed;
    adapter.disabled = readonly || (!adapter.checked && !nativeReady
      && !(declarationReady && availableAdapters.includes(provider.driver)));
    if (quota) {
      quota.checked = savedPolicy?.logins.some((name) => matchesLogin(provider, name)) ?? false;
      quota.disabled = readonly || (!quota.checked && !nativeReady && !declarationReady);
    }
  }
}

function changeProviderPolicy(provider, key, enable) {
  if (closed || !savedPolicy || policyError || policyBusy) return;
  const adapter = key === 'adapters';
  const matches = (name) => adapter ? name === provider.driver : matchesLogin(provider, name);
  const entries = savedPolicy[key].filter((name) => !matches(name));
  if (enable) entries.push(adapter ? provider.driver : (provider.provider ?? provider.id));
  operate('provider-policy-message', null, () => editPolicy(async () => {
    await savePolicy({ ...savedPolicy, [key]: entries });
    message('provider-policy-message', text.policySaved);
  }));
}

function renderManagedCli(provider, installed) {
  const details = element('details');
  details.append(element('summary', '', text.managedCli));
  if (!installed?.managed_available) {
    details.append(element('p', 'hint', text.cliPlatformUnavailable));
    return details;
  }
  details.append(element('p', 'hint', provider.managed.version));
  return details;
}

function unavailableGroup(providers) {
  const group = element('details', 'unavailable-providers');
  group.open = false;
  group.append(element('summary', '', text.notAvailableOnChild));
  const list = element('ul', 'component-details');
  for (const provider of providers) {
    const reason = provider.reason || (provider.packages?.length ? text.childTurnsUnavailable : text.cliPlatformUnavailable);
    list.append(element('li', '', `${provider.name} — ${reason}`));
  }
  group.append(list);
  return group;
}

function renderProviderPage() {
  const container = byId('component-rows');
  const previousDeclarations = new Map(declarationCards);
  const active = document.activeElement;
  selectionPending ||= [...providerCards.values(), ...declarationCards.values()].some(({ row }) => row === active);
  const editingPath = active && [...previousDeclarations].find(([, entry]) => entry.pathInput === active);
  const selection = editingPath && [active.selectionStart, active.selectionEnd, active.selectionDirection];
  container.replaceChildren();
  providerCards.clear();
  declarationCards.clear();
  message('components-warning', components.error);
  const unavailable = [];

  for (const { provider, offer, probe, cliAvailable, unavailable: unsupported } of providers) {
    if (unsupported) {
      if (offer) {
        unavailable.push({ name: provider.name, reason: text.declarationPlatformUnavailable(offer.platform || '') });
      } else if (!declarations.offers.some((item) => item.display_name?.trim().toLowerCase() === provider.name.trim().toLowerCase())) {
        unavailable.push(provider);
      }
      continue;
    }
    if (offer) {
      const previous = previousDeclarations.get(offer.id);
      const matching = previous?.offer.sha256 === offer.sha256 ? previous : undefined;
      const { card, entry } = renderDeclarationCard(offer, declarations, matching, provider, { login, changeProviderPolicy, reloadDeclaration });
      container.append(card);
      entry.row = card;
      declarationCards.set(offer.id, entry);
      continue;
    }
    const row = element('article', 'card provider-card');
    const mark = element('span', `provider-mark is-${provider.tone}`, provider.initial);
    mark.setAttribute('aria-hidden', 'true');
    const title = element('div', 'provider-title');
    title.append(element('h2', 'card-title', provider.name), element('span', 'row-sub mono', provider.driver));
    const heading = element('div', 'provider-heading');
    heading.append(mark, title);
    const header = element('div', 'card-head');
    header.append(heading);

    const loginPanel = element('div', 'form');
    const sdk = provider.packages.length > 0;
    const checks = element('div', 'checks');
    const adapter = checkBox(text.useOnChild, (enabled) => changeProviderPolicy(provider, 'adapters', enabled));
    adapter.wrapper.title = text.adapterHint;
    const quota = checkBox(text.showQuota, (enabled) => changeProviderPolicy(provider, 'logins', enabled));
    quota.wrapper.title = text.quotaHint;
    if (sdk) checks.append(adapter.wrapper);
    if (provider.quota) checks.append(quota.wrapper);
    const availability = element('p', 'hint', text.childTurnsUnavailable);
    const runtime = element('fieldset', 'form');
    const status = element('div', 'status-row');
    status.append(element('span', 'row-status', cliAvailable
      ? [text.cliFound, probe.system_version].filter(Boolean).join(' · ')
      : text.cliNotInstalled));
    runtime.append(status);
    if (!cliAvailable && sdk) runtime.append(element('p', 'hint', text.nativeCliMissing));
    if (!sdk) runtime.append(renderManagedCli(provider, probe));

    const body = element('div', 'card-body form');
    body.append(loginPanel, checks, availability, runtime);
    row.append(header, body);
    container.append(row);
    const card = {
      row, provider, login: loginPanel, runtime, cliAvailable,
      adapter: adapter.input, quota: quota.input, unavailable: availability,
    };
    providerCards.set(provider.id, card);
    login.renderLogin(card);
  }
  if (unavailable.length) container.append(unavailableGroup(unavailable));
  updateProviderPolicyControls();
  updateProviderRuntimeControls();
  revealSelectedProvider();
  const path = editingPath && declarationCards.get(editingPath[0])?.pathInput;
  if (path && selection) {
    path.focus({ preventScroll: true });
    path.setSelectionRange(...selection);
  }
}

function renderHostDeclarations() {
  const host = byId('host-declarations');
  host.replaceChildren();
  if (closed) return;
  if (declarations.error) {
    const note = element('p', 'hint', declarations.error);
    note.setAttribute('role', 'status');
    note.setAttribute('data-error', '');
    host.append(note);
  } else if (!declarations.offers.length) {
    host.append(element('p', 'hint', text.noDeclarations));
  }
}

let selectionPending = false;

function revealSelectedProvider() {
  for (const { row, provider } of [...providerCards.values(), ...declarationCards.values()]) {
    if (selectedProvider !== provider.id) {
      row.removeAttribute('aria-current');
      continue;
    }
    row.setAttribute('aria-current', 'true');
    if (selectionPending && activePage === 'providers') {
      row.tabIndex = -1;
      row.focus({ preventScroll: true });
      row.scrollIntoView?.({ block: 'nearest' });
      selectionPending = false;
    }
  }
}

let visited = false;

export function enterProviders(refresh) {
  if ((visited || !revision) && !isPolicyDirty()) operate('provider-policy-message', null, loadPolicy);
  if (visited) refresh({ messageId: 'components-message' });
  visited = true;
  revealSelectedProvider();
}

function updateProviderRuntimeControls() {
  login.updateControls();
  byId('refresh-components').disabled = closed || Boolean(loadingProviders);
}

export function bindProviders(refresh) {
  observeProviders((change, detail) => {
    if (change === 'catalog') {
      renderHostDeclarations();
      renderProviderPage();
    } else if (change === 'loading') {
      updateProviderRuntimeControls();
    } else if (change === 'check-error') {
      message('components-message', detail, true);
    } else if (change === 'selection') {
      selectionPending = true;
      revealSelectedProvider();
    }
  });
  byId('refresh-components').onclick = () => refresh({ messageId: 'components-message', endpoint: 'components/check' });
}
