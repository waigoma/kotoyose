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

let componentsLoading = false;
let providerVisit = 0;
const providerCards = new Map();
export const declarationCards = new Map();
let componentView = { providers: [], installed: [] };
let declarationView = { offers: [] };
const login = createLoginControls(() => [...providerCards.values(), ...declarationCards.values()], () => componentsLoading);
const reloadDeclaration = {
  current: (id) => declarationCards.get(id),
  async load(id, view) {
    await loadHostDeclarations(view);
    const current = declarationCards.get(id);
    if (current?.provider.local_login) checkLogin(current.provider.id, providerVisit);
  },
};

function matchesLogin(provider, name) {
  const key = name.toLowerCase();
  return key === (provider.provider ?? provider.id) || (provider.aliases ?? []).includes(key);
}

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

function namesOf(provider) {
  return [provider.id, provider.provider, provider.profile, ...(provider.aliases || [])].filter(Boolean);
}

function offerMatches(offer, provider) {
  const names = namesOf(provider);
  return names.includes(offer.profile_id) || names.includes(offer.id);
}

function unavailableOnThisChild(provider, probe) {
  if (!probe) return false;
  if (provider.packages.length > 0) return !probe.turns_supported;
  return !probe.managed_available;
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

function renderProviders(payload) {
  componentView = payload || componentView;
  renderProviderPage();
}

function renderProviderPage() {
  const { providers = [], installed = [], error } = componentView;
  const container = byId('component-rows');
  const previousDeclarations = new Map(declarationCards);
  const active = document.activeElement;
  const editingPath = active && [...previousDeclarations].find(([, entry]) => entry.pathInput === active);
  const selection = editingPath && [active.selectionStart, active.selectionEnd, active.selectionDirection];
  container.replaceChildren();
  providerCards.clear();
  declarationCards.clear();
  message('components-warning', error);
  const offers = Array.isArray(declarationView.offers) ? declarationView.offers : [];
  const usedOffers = new Set();
  const unavailable = [];
  const appendDeclaration = (offer, catalogProvider) => {
    const previous = previousDeclarations.get(offer.id);
    const matching = previous?.offer.sha256 === offer.sha256 ? previous : undefined;
    const { card, entry } = renderDeclarationCard(offer, declarationView, matching, catalogProvider, { login, changeProviderPolicy, reloadDeclaration });
    container.append(card);
    declarationCards.set(offer.id, entry);
  };

  for (const provider of providers) {
    const offer = offers.find((item) => !usedOffers.has(item) && offerMatches(item, provider));
    if (offer) {
      usedOffers.add(offer);
      if (!offer.capability && offer.status !== 'approved') {
        unavailable.push({ name: offer.display_name || offer.id, reason: text.declarationPlatformUnavailable(offer.platform || '') });
        continue;
      }
      appendDeclaration(offer, provider);
      continue;
    }
    const probe = installed.find((row) => row.id === provider.id);
    if (unavailableOnThisChild(provider, probe)) {
      if (!offers.some((offer) => offer.display_name?.trim().toLowerCase() === provider.name.trim().toLowerCase())) {
        unavailable.push(provider);
      }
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
    const cliAvailable = probe?.system_cli || probe?.managed_available;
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
      provider, login: loginPanel, runtime, cliAvailable,
      adapter: adapter.input, quota: quota.input, unavailable: availability,
    };
    providerCards.set(provider.id, card);
    login.renderLogin(card);
  }
  for (const offer of offers) {
    if (usedOffers.has(offer)) continue;
    if (!offer.capability && offer.status !== 'approved') {
      unavailable.push({ name: offer.display_name || offer.id, reason: text.declarationPlatformUnavailable(offer.platform || '') });
      continue;
    }
    appendDeclaration(offer);
  }
  if (unavailable.length) container.append(unavailableGroup(unavailable));
  updateProviderPolicyControls();
  updateProviderRuntimeControls();
  const path = editingPath && declarationCards.get(editingPath[0])?.pathInput;
  if (path && selection) {
    path.focus({ preventScroll: true });
    path.setSelectionRange(...selection);
  }
}

async function loadComponents(endpoint = 'components') {
  renderProviders(await api(endpoint));
}

function refreshComponents(endpoint) {
  if (componentsLoading) return;
  componentsLoading = true;
  updateProviderRuntimeControls();
  return operate('components-message', null, async () => {
    try {
      message('components-message', text.checkingComponents);
      await loadComponents(endpoint);
      message('components-message');
    } finally {
      componentsLoading = false;
      updateProviderRuntimeControls();
    }
  });
}

function renderHostDeclarations(payload) {
  declarationView = payload && typeof payload === 'object' ? payload : { offers: [] };
  const host = document.getElementById('host-declarations');
  if (host) {
    host.replaceChildren();
    const offers = Array.isArray(declarationView.offers) ? declarationView.offers : [];
    if (declarationView.error) {
      const note = element('p', 'hint', declarationView.error);
      note.setAttribute('role', 'status');
      note.setAttribute('data-error', '');
      host.append(note);
    } else if (!offers.length) {
      host.append(element('p', 'hint', text.noDeclarations));
    }
  }
  renderProviderPage();
}

async function loadHostDeclarations(view) {
  try {
    renderHostDeclarations(view ? { ...declarationView, error: undefined, ...view } : await api('provider-declarations'));
  } catch (error) {
    message('declaration-message', error.message || text.declarationLoadFailed, true);
    return;
  }
  message('declaration-message');
  if ([...declarationCards.values()].some((card) => card.adapter) && revision) {
    await operate('provider-policy-message', null, async () => {
      setAvailableAdapters((await api('policy')).available_adapters);
      updateProviderPolicyControls();
    });
  }
}

export async function enterProviders() {
  const visit = ++providerVisit;
  if (!isPolicyDirty()) operate('provider-policy-message', null, loadPolicy);
  await refreshComponents();
  await loadHostDeclarations();
  if (closed || activePage !== 'providers' || visit !== providerVisit) return;
  loadProviderLogins(visit);
}

function loadProviderLogins(visit) {
  for (const { provider, declaration, offer } of [...providerCards.values(), ...declarationCards.values()]) {
    const localCheck = provider.local_login && (declaration || provider.login?.status?.length);
    const statusCheck = declaration
      ? offer.installed && offer.status_check
      : provider.login?.status_check;
    if (localCheck || statusCheck) checkLogin(provider.id, visit);
    else if (provider.local_login) login.setLogin(provider.id, { state: 'unknown' });
  }
}

function checkLogin(provider, visit) {
  return login.checkLogin(provider, () => visit === providerVisit);
}

function updateProviderRuntimeControls() {
  login.updateControls();
  byId('refresh-components').disabled = closed || componentsLoading;
}

export function bindProviders() {
  byId('refresh-components').onclick = () => refreshComponents('components/check');
}
