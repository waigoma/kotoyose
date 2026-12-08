import { dot } from '../console/components/badge.js';
import { text } from '../text.js';
import { button, element } from '../view.js';
import { providerBadge, providerGroup } from './status.js';

export function unavailableGroup(providers) {
  const group = element('details', 'unavailable-providers');
  group.append(element('summary', '', text.notAvailableOnChild));
  const list = element('ul', 'component-details');
  for (const provider of providers) {
    const reason = provider.reason || (provider.packages?.length ? text.childTurnsUnavailable : text.cliPlatformUnavailable);
    list.append(element('li', '', `${provider.name} — ${reason}`));
  }
  group.append(list);
  return group;
}

export function renderProviderList(rows, loginStates, selected, select) {
  const groups = { needsAttention: [], providerReady: [], providerNotSetUp: [] };
  const buttons = new Map();
  for (const row of rows) {
    const { provider } = row;
    const state = loginStates.get(provider.id)?.state;
    groups[providerGroup(row, state)].push({ row, state });
  }

  const sections = [];
  for (const [group, items] of Object.entries(groups)) {
    if (!items.length) continue;
    const section = element('section', 'provider-list-group');
    section.setAttribute('aria-label', text[group]);
    section.append(element('h2', 'provider-list-heading', text[group]));
    for (const { row, state } of items) {
      const [tone, label] = providerBadge(row, state);
      const id = row.provider.id;
      const entry = button('', () => select(id));
      entry.className = 'provider-list-button';
      if (id === selected) entry.setAttribute('aria-current', 'true');
      entry.append(dot(tone), element('span', '', row.provider.name), element('span', 'hint', label));
      buttons.set(id, entry);
      section.append(entry);
    }
    sections.push(section);
  }
  return { sections, buttons };
}
