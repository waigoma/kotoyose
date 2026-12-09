import { providerName } from './names.js';
import { api, closed } from '../session.js';
import { loginNeedsAttention } from './status.js';

const listeners = new Set();
const checks = new Map();
export const loginStates = new Map();
export let components = {};
export let declarations = { offers: [] };
export let providers = [];
export let loadingProviders;
export let selectedProvider;
let declarationRequest = 0;

export function observeProviders(listener) {
  listeners.add(listener);
}

function notify(change, id) {
  for (const listener of listeners) listener(change, id);
}

export function selectProvider(id) {
  if (closed) return;
  selectedProvider = id;
  notify('selection', id);
}

export function matchesLogin(provider, name) {
  const key = name.toLowerCase();
  return key === (provider.provider ?? provider.id) || (provider.aliases ?? []).includes(key);
}

function offerMatches(offer, provider) {
  const names = [provider.id, provider.provider, provider.profile, ...(provider.aliases ?? [])].filter(Boolean);
  return names.includes(offer.profile_id) || names.includes(offer.id);
}

function catalogRow(provider, probe) {
  const cliAvailable = Boolean(probe?.system_cli || probe?.managed_available);
  const unavailable = probe && (provider.packages.length
    ? !probe.turns_supported : !probe.managed_available && !(provider.local_login && probe.system_cli));
  return {
    provider, probe, cliAvailable, unavailable,
    name: providerName(provider.provider ?? provider.id, { displayName: provider.name }),
    checkLogin: !unavailable && Boolean(provider.local_login || provider.login?.status_check),
  };
}

function declarationRow(offer, catalogProvider) {
  const provider = {
    id: offer.is_native ? offer.profile_id : offer.id,
    name: offer.display_name || offer.id,
    driver: offer.policy_adapter || offer.id,
    provider: offer.quota_provider,
    aliases: offer.is_native ? catalogProvider?.aliases : [],
    login: offer.is_native ? catalogProvider?.login : undefined,
    local_login: Boolean(offer.installed && (offer.is_native || offer.local_login)),
  };
  const unavailable = !offer.capability && offer.status !== 'approved';
  return {
    name: providerName(provider.provider ?? provider.id, { displayName: provider.name }),
    provider, offer, cliAvailable: Boolean(offer.installed), unavailable,
    checkLogin: !unavailable && Boolean(provider.local_login || (offer.installed && offer.status_check)),
  };
}

function rebuildProviders() {
  const offers = new Set(declarations.offers ?? []);
  const rows = [];
  for (const provider of components.providers ?? []) {
    const offer = [...offers].find((item) => offerMatches(item, provider));
    if (offer) {
      offers.delete(offer);
      rows.push(declarationRow(offer, provider));
    } else {
      rows.push(catalogRow(provider, components.installed?.find((probe) => probe.id === provider.id)));
    }
  }
  for (const offer of offers) rows.push(declarationRow(offer));
  providers = rows;
  notify('catalog');
}

export function providersWithLoginProblems() {
  return providers.filter((row) => loginNeedsAttention(row, loginStates.get(row.provider.id)?.state));
}

export function setLoginState(id, view) {
  if (closed || JSON.stringify(loginStates.get(id)) === JSON.stringify(view)) return;
  loginStates.set(id, view);
  notify('login', id);
}

export function clearLoginState(id) {
  if (closed || !loginStates.delete(id)) return;
  notify('login', id);
}

export function checkProviderLogin(id) {
  if (closed || loginStates.get(id)?.state === 'running') return;
  if (checks.has(id)) return checks.get(id);
  setLoginState(id, { state: 'checking' });
  const previous = loginStates.get(id);
  const request = api(`login/status/${id}`, {}).then(
    (view) => {
      if (loginStates.get(id) === previous) setLoginState(id, view);
    },
    (error) => {
      if (closed || loginStates.get(id) !== previous) return;
      setLoginState(id, { state: 'failed', message: error.message });
      notify('check-error', error.message);
    },
  ).finally(() => checks.delete(id));
  checks.set(id, request);
  return request;
}

function declarationPayload(payload) {
  return { ...payload, offers: Array.isArray(payload?.offers) ? payload.offers : [] };
}

export async function loadDeclarations(view) {
  const current = ++declarationRequest;
  const payload = view ? { ...declarations, error: undefined, ...view } : await api('provider-declarations');
  if (closed || current !== declarationRequest) return;
  declarations = declarationPayload(payload);
  rebuildProviders();
}

export function loadProviders(endpoint = 'components') {
  if (closed || loadingProviders) return loadingProviders;
  loadingProviders = (async () => {
    const declarationVersion = ++declarationRequest;
    const [catalog, host] = await Promise.allSettled([api(endpoint), api('provider-declarations')]);
    if (closed) return {};
    if (catalog.status === 'fulfilled' && catalog.value) components = catalog.value;
    if (host.status === 'fulfilled' && declarationVersion === declarationRequest) {
      declarations = declarationPayload(host.value);
    }
    rebuildProviders();
    return {
      componentError: catalog.reason?.message,
      declarationError: host.reason?.message,
    };
  })().finally(() => {
    loadingProviders = undefined;
    notify('loading');
  });
  notify('loading');
  return loadingProviders;
}

export function checkProviderLogins() {
  for (const { provider, checkLogin } of providers) {
    if (checkLogin) checkProviderLogin(provider.id);
  }
}

export function resetProviders() {
  components = {};
  declarations = { offers: [] };
  loginStates.clear();
  checks.clear();
  loadingProviders = undefined;
  selectedProvider = undefined;
  rebuildProviders();
}
