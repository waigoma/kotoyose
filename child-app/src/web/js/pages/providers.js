import { text } from '../text.js';
import { byId, element, message } from '../view.js';
import { api, closed, operate } from '../session.js';
import { activePage } from '../nav.js';
import {
  availableAdapters, editPolicy, loadPolicy, policyBusy, isPolicyDirty, policyError,
  revision, savedPolicy, savePolicy, setAvailableAdapters,
} from './workspace.js';

import { renderDeclarationCard } from '../providers/declaration-card.js';
import { createLoginControls } from '../providers/login.js';
import { renderCatalogDetail } from '../providers/detail.js';
import { renderProviderList, unavailableGroup } from '../providers/list.js';
import { providerGroup } from '../providers/status.js';

import {
  checkProviderLogin, components, declarations, loadDeclarations, loadingProviders,
  loginStates, matchesLogin, observeProviders, providers, selectedProvider, selectProvider,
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

let listButtons = new Map();
let unavailable;
let shownProvider;
let defaultProvider;

function renderSelection(requestedFocus) {
  const container = byId('component-rows');
  const list = byId('provider-list');
  const rows = providers.filter((row) => !row.unavailable);
  const cards = new Map([...providerCards.values(), ...declarationCards.values()]
    .map((entry) => [entry.provider.id, entry.row]));
  const active = document.activeElement;
  const focused = [...listButtons].find(([, button]) => button === active)?.[0];
  if (!cards.has(defaultProvider)) defaultProvider = undefined;
  const attention = rows.find((row) => providerGroup(row, loginStates.get(row.provider.id)?.state) === 'needsAttention');
  const fallback = defaultProvider ?? attention?.provider.id ?? rows[0]?.provider.id;
  shownProvider = cards.has(selectedProvider) ? selectedProvider : fallback;
  // Let the initial checks inform the default, then preserve it across refreshes.
  if (!defaultProvider && activePage === 'providers' && !selectedProvider) {
    const checking = rows.some(({ provider, checkLogin }) => {
      const state = loginStates.get(provider.id)?.state;
      return checkLogin && (!state || state === 'checking');
    });
    if (!checking) defaultProvider = fallback;
  }

  const { sections, buttons } = renderProviderList(rows, loginStates, shownProvider, selectProvider);
  listButtons = buttons;
  list.replaceChildren(...sections, ...(unavailable ? [unavailable] : []));
  const detail = cards.get(shownProvider);
  if (detail?.parentElement !== container) container.replaceChildren(...(detail ? [detail] : []));
  const target = buttons.get(requestedFocus ?? focused);
  if (target && activePage === 'providers') {
    target.focus({ preventScroll: true });
    if (requestedFocus) target.scrollIntoView?.({ block: 'nearest' });
  }
}

function renderProviderPage() {
  const previousDeclarations = new Map(declarationCards);
  const active = document.activeElement;
  const editingPath = active && [...previousDeclarations].find(([, entry]) => entry.pathInput === active);
  const selection = editingPath && [active.selectionStart, active.selectionEnd, active.selectionDirection];
  providerCards.clear();
  declarationCards.clear();
  message('components-warning', components.error);
  const unsupported = [];

  for (const row of providers) {
    const { provider, offer } = row;
    if (row.unavailable) {
      if (offer) {
        unsupported.push({ name: provider.name, reason: text.declarationPlatformUnavailable(offer.platform || '') });
      } else if (!declarations.offers.some((item) => item.display_name?.trim().toLowerCase() === provider.name.trim().toLowerCase())) {
        unsupported.push(provider);
      }
      continue;
    }
    if (offer) {
      const previous = previousDeclarations.get(offer.id);
      const matching = previous?.offer.sha256 === offer.sha256 ? previous : undefined;
      const { card, entry } = renderDeclarationCard(offer, declarations, matching, provider, { login, changeProviderPolicy, reloadDeclaration });
      entry.row = card;
      declarationCards.set(offer.id, entry);
    } else {
      providerCards.set(provider.id, renderCatalogDetail(row, { login, changeProviderPolicy }));
    }
  }
  const wasOpen = unavailable?.open ?? false;
  unavailable = unsupported.length ? unavailableGroup(unsupported) : undefined;
  if (unavailable) unavailable.open = wasOpen;
  updateProviderPolicyControls();
  updateProviderRuntimeControls();
  renderSelection();
  const path = editingPath && declarationCards.get(editingPath[0])?.pathInput;
  if (path && selection && path.isConnected) {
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

let visited = false;

export function enterProviders(refresh) {
  if ((visited || !revision) && !isPolicyDirty()) operate('provider-policy-message', null, loadPolicy);
  if (visited) refresh({ messageId: 'components-message' });
  visited = true;
  renderSelection();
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
      renderSelection(detail);
    } else if (change === 'login') {
      renderSelection();
    }
  });
  byId('component-rows').addEventListener('focusin', () => {
    if (!selectedProvider) defaultProvider = shownProvider;
  });
  byId('refresh-components').onclick = () => refresh({ messageId: 'components-message', endpoint: 'components/check' });
}
