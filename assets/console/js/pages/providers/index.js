import { api } from "../../api.js";
import { mountDeclarationCatalog } from "../../provider-declarations.js";
import { el } from "../../dom.js";
import { orderedProviderIds } from "../../provider-ui.js";
import { parseFilterFromQuery, normalizeConnections, loadCollapsedProviders, familyForProvider, PROVIDER_FAMILIES, providersHash, connectionHash, NEW_CONNECTION } from './helpers.js';
import { collectDrivers, groupByProvider, providerSection, providersToolbar, openDriverPeek } from './catalog.js';
import { providerReorder } from './reorder.js';
import { openConnectionPeek } from './connection-peek.js';

export async function renderProviders(main, { config, rest, query, refresh }) {
  const selectedConnId = rest[0] === "connection" ? (rest[1] || null) : null;
  const selectedDriver = rest[0] && rest[0] !== "connection" ? rest[0] : null;
  const filterState = parseFilterFromQuery(query);

  const [machineResult, connResult, secretResult, toolsResult] = await Promise.allSettled([
    api.machine(),
    api.connections(),
    api.secrets(),
    api.tools(),
  ]);
  if (!main.isConnected) return;

  const machine = machineResult.status === "fulfilled" ? machineResult.value : null;
  const machineError = machineResult.status === "rejected" ? machineResult.reason : null;
  const connResponse = connResult.status === "fulfilled" ? connResult.value : null;
  const secretsList = secretResult.status === "fulfilled"
    ? ((secretResult.value && secretResult.value.secrets) || [])
    : [];
  const toolCatalog = toolsResult.status === "fulfilled" ? toolsResult.value : null;
  const tools = toolCatalog?.tools || [];
  const catalog = toolCatalog?.connections || {};
  const secretNames = secretsList.map((s) => s.name);
  const setSecretNames = new Set(secretsList.filter((s) => s.set !== false).map((s) => s.name));

  const connections = normalizeConnections(config, connResponse);
  const drivers = collectDrivers(config, machine);
  const entries = groupByProvider(connections, drivers, tools, config, setSecretNames);
  const orderedIds = orderedProviderIds(entries.keys(), config)
    .filter((id) => id !== "print_cli" && !drivers.includes(id));
  const totalAttention = [...entries.values()].reduce((total, entry) =>
    total + entry.connections.filter((conn) => conn.attention.needsAttention).length, 0);
  const collapsedProviders = loadCollapsedProviders();
  const visibleIds = orderedIds.filter((id) => {
    const entry = entries.get(id);
    return entry
      && (filterState.family === "all" || familyForProvider(id) === filterState.family)
      && (!filterState.attention || entry.connections.some((conn) => conn.attention.needsAttention));
  });
  const list = el("div", { class: "families-list" });
  const orderStatus = el("p", { class: "error provider-order-error", role: "alert" });
  const reorder = providerReorder(list, orderStatus, orderedIds, visibleIds);
  const renderedSections = visibleIds.map((id) =>
    providerSection(entries.get(id), config, machine, !machineError, {
      selectedConnId, selectedDriver, filterState, collapsedProviders, reorder,
    }));

  const newConnFilter = { family: filterState.family, attention: filterState.attention };
  if (filterState.family !== "all") {
    const selectedFam = PROVIDER_FAMILIES.find((f) => f.key === filterState.family);
    if (selectedFam && selectedFam.defaultProvider) {
      newConnFilter.provider = selectedFam.defaultProvider;
    }
  }

  const bodyNodes = renderedSections.length > 0
    ? renderedSections
    : [
      el("div", { class: "card providers-empty-filter" },
        el("div", { class: "card-body providers-empty-filter-body" },
          el("span", { class: "muted" }, filterState.attention
            ? "No connections need attention."
            : "No providers match this filter."),
          el("a", { class: "btn btn-sm", href: providersHash({ family: filterState.family, attention: false }) }, "Show all"))),
    ];

  list.append(...bodyNodes);
  let declarations = null;
  try {
    declarations = await api.providerDeclarations();
  } catch (error) {
    declarations = { error: error.message || "Could not load data declarations.", declarations: [] };
  }
  const declarationHost = el("div");
  declarationHost.append(mountDeclarationCatalog(declarationHost, declarations));
  main.append(
    el("header", { class: "page-head" },
      el("div", {},
        el("h1", { class: "page-title" }, "Providers"),
        el("p", { class: "page-sub" },
          "Manage account logins, API keys, and endpoints as Connections, and inspect installed machine drivers.")),
      el("a", { class: "btn btn-primary", href: connectionHash(NEW_CONNECTION, newConnFilter) }, "New connection")),
    providersToolbar(totalAttention, filterState),
    el("button", { class: "btn btn-sm", type: "button", onclick: async (event) => {
      const button = event.currentTarget;
      button.disabled = true;
      try { await api.refreshAllConnections(); await refresh(); }
      catch (error) { orderStatus.textContent = error.message; button.disabled = false; }
    } }, "Refresh All"),
    orderStatus,
    list,
    declarationHost,
  );

  if (selectedConnId !== null) {
    openConnectionPeek(connections, selectedConnId, secretNames, setSecretNames, refresh, filterState, catalog);
  } else if (selectedDriver !== null) {
    openDriverPeek(drivers, selectedDriver, config, machine, machineError, filterState);
  }
}

export { PROVIDER_TO_FAMILY, PROVIDER_FAMILIES, familyForProvider, providersHash, providerHash, connectionHash, normalizeConnections, connectionAuthBadge, connectionAttention } from './helpers.js';
export { quotaDisplayLabel, renderQuotaRows, quotaSignature, renderCompactQuota } from './quota.js';
export { suggestConnectionId } from './connection-form.js';
