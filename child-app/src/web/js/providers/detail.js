import { text } from '../text.js';
import { checkBox, element } from '../view.js';

export function detailSection(label, ...nodes) {
  const section = element('section', 'provider-detail-section');
  const body = element('div', 'form');
  body.append(...nodes);
  section.append(element('h3', 'card-title', label), body);
  return { section, body };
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

export function providerDetailHeading(row, mark, name, driver) {
  const title = element('div', 'provider-title');
  const nameHeading = element('h2', 'card-title', name.product);
  nameHeading.id = 'provider-detail-title';
  row.setAttribute('aria-labelledby', nameHeading.id);
  const names = element('div', 'provider-name-line');
  names.append(nameHeading);
  if (name.vendor) names.append(element('small', 'hint provider-vendor', name.vendor));
  title.append(names, element('span', 'row-sub mono', driver));
  const heading = element('div', 'provider-heading');
  heading.append(mark, title);
  return heading;
}

export function renderCatalogDetail({ provider, probe, cliAvailable, name }, { login, changeProviderPolicy }) {
  const row = element('article', 'card provider-card');
  const mark = element('span', `provider-mark is-${provider.tone}`, provider.initial);
  mark.setAttribute('aria-hidden', 'true');
  const heading = providerDetailHeading(row, mark, name, provider.driver);
  const header = element('div', 'card-head');
  header.append(heading);

  const loginPanel = element('div', 'form');
  const sdk = provider.packages.length > 0;
  const checks = element('div', 'checks');
  const adapter = checkBox(text.runTurnsHere, (enabled) => changeProviderPolicy(provider, 'adapters', enabled));
  adapter.wrapper.title = text.adapterHint;
  const quota = checkBox(text.showQuota, (enabled) => changeProviderPolicy(provider, 'logins', enabled));
  quota.wrapper.title = text.quotaHint;
  if (sdk) checks.append(adapter.wrapper);
  if (provider.quota) checks.append(quota.wrapper);
  const availability = element('p', 'hint', text.childTurnsUnavailable);
  const runtime = element('fieldset', 'form');
  const status = element('div', 'status-row');
  status.append(element('span', 'row-status', cliAvailable
    ? [text.cliFound, probe?.system_version].filter(Boolean).join(' · ')
    : text.cliNotInstalled));
  runtime.append(status);
  if (!cliAvailable && sdk) runtime.append(element('p', 'hint', text.nativeCliMissing));
  if (!sdk) runtime.append(renderManagedCli(provider, probe));

  const body = element('div', 'card-body form');
  body.append(
    detailSection(text.providerLogin, loginPanel).section,
    detailSection(text.providerInstall, runtime).section,
    detailSection(text.providerOnChild, checks, availability).section,
    detailSection(text.providerFromHost, element('p', 'hint', text.noDeclarations)).section,
  );
  row.append(header, body);
  const card = {
    row, provider, login: loginPanel, runtime, cliAvailable,
    adapter: adapter.input, quota: quota.input, unavailable: availability,
  };
  login.renderLogin(card);
  return card;
}
