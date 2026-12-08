import { api } from "../../core/api.js";
import { anyChecking, connectionPoller } from "../../core/connection-poll.js";
import { el } from "../../core/dom.js";
import { pageHeader } from "../../components/page.js";
import { emptyState, errorLine } from "../../components/states.js";
import { orderedProviderIds } from "../../components/provider-badges.js";
import { connectionHash, providerHash } from "../../components/provider-connections.js";
import { canonicalProviderId, providerName } from "../../components/provider-names.js";
import { mountDeclarationCatalog } from "./declarations.js";
import { normalizeConnections, NEW_CONNECTION } from "./helpers.js";
import { connectionProvider, declarationFor, driverProvider, providerEntries } from "./providers-model.js";
import { providerList } from "./provider-list.js";
import { renderProviderPane } from "./provider-pane.js";
import { openConnectionPeek } from "./connection-peek.js";

const PROVIDERS = "#/providers";
const DEFAULT_PROVIDER = "claude";
const ALL_CONNECTIONS = Symbol();

function redirectFor(rest, query, connections, config, entries) {
  const [id, resource] = rest;
  if (id === "connection" && resource) {
    const conn = connections.find((conn) => conn.id === resource);
    const provider = conn ? connectionProvider(conn) : query?.get("provider") || DEFAULT_PROVIDER;
    return connectionHash(resource, provider);
  }
  if (id && rest.length === 1 && !entries.has(id)) {
    const provider = driverProvider(id, config, entries)
      || (entries.has(canonicalProviderId(id)) ? canonicalProviderId(id) : null);
    if (provider) return providerHash(provider);
    if (id === "cli.acp" || id === "cli.print") return PROVIDERS;
  }
  if (query?.has("family") || query?.has("attention")) return location.hash.split("?")[0];
  return null;
}

export async function renderProviders(main, { config, rest, query, refresh }) {
  const [selected, resource, connId] = rest;
  const custom = selected === "custom" && Boolean(resource) && !connId;
  const machineRequest = Promise.allSettled([api.machine(), api.tools()]);
  const [connResult, secretResult, declResult] = await Promise.allSettled([
    api.connections({ cached: true }), api.secrets(), api.providerDeclarations(),
  ]);
  if (!main.isConnected) return;

  const secrets = secretResult.value?.secrets || [];
  const secretNames = secrets.map((secret) => secret.name);
  const setSecretNames = new Set(secrets.filter((secret) => secret.set !== false).map((secret) => secret.name));
  let declarations = declResult.value || { error: declResult.reason?.message || "Could not load data declarations." };
  let connections = normalizeConnections(config, connResult.value);
  let machine = null;
  let machineError = null;
  let tools = [];
  let entries = providerEntries(connections, config, declarations, machine, tools, setSecretNames);
  const redirect = redirectFor(rest, query, connections, config, entries);
  if (redirect) {
    location.replace(redirect);
    return;
  }

  const list = providerList(selected);
  const selectedEntry = entries.get(selected);
  const providerBack = selected ? providerHash(selected) : PROVIDERS;
  const back = resource === "connection" ? providerBack : PROVIDERS;
  const backLabel = resource === "connection" ? (selectedEntry?.product || providerName(selected).product) : "Providers";
  const detail = el("section", { class: "entity-detail-pane" },
    selected ? el("a", {
      class: resource === "connection" ? "detail-back provider-connection-back" : "detail-back",
      href: back,
    }, `← ${backLabel}`) : null);
  const split = el("div", { class: selected ? "entity-split has-selection" : "entity-split" }, list.node, detail);
  const status = errorLine();
  status.classList.add("provider-status");
  const checkAll = el("button", { class: "btn btn-sm", type: "button", onclick: () => runCheck(ALL_CONNECTIONS,
    () => api.refreshAllConnections({ async: true })) }, "Check all");
  const actionProvider = custom ? DEFAULT_PROVIDER : selectedEntry?.id || DEFAULT_PROVIDER;
  main.classList.add("main--split");
  main.append(pageHeader({
    title: "Providers",
    subtitle: "Manage account logins, API keys, and endpoints, and inspect installed machine drivers.",
    actions: [checkAll, el("a", { class: "btn btn-primary", href: connectionHash(NEW_CONNECTION, actionProvider) }, "New connection")],
  }), status, split);

  let order = config.settings?.provider_order || [];
  let savingOrder = false;
  let checking = null;
  let pane;
  let editor;
  const ordered = () => orderedProviderIds(entries.keys(), { settings: { provider_order: order } });
  const visibleOrder = () => ordered().filter((id) => entries.has(id));
  const targetFor = (id, direction) => {
    const ids = visibleOrder();
    const from = ids.indexOf(id);
    return from < 0 ? undefined : ids[from + direction];
  };
  async function move(id, direction) {
    const target = targetFor(id, direction);
    if (savingOrder || target === undefined) return;
    const next = ordered().map((key) => key === id ? target : key === target ? id : key);
    savingOrder = true;
    try {
      await api.saveProviderOrder(next);
      order = next;
      if (split.isConnected) draw();
    } catch (error) {
      throw new Error(`Could not save provider order: ${error.message}`);
    } finally {
      savingOrder = false;
    }
  }

  function draw() {
    entries = providerEntries(connections, config, declarations, machine, tools, setSecretNames);
    list.update(visibleOrder().map((id) => entries.get(id)));
    pane?.update(entries.get(selected) || { ...selectedEntry, connections: [] }, machineError, checking);
    checkAll.disabled = Boolean(checking);
    checkAll.textContent = checking === ALL_CONNECTIONS ? "Checking…" : "Check all";
  }
  const poller = connectionPoller(split, {
    apply(response) {
      connections = normalizeConnections(config, response);
      editor?.update(connections);
      if (checking === ALL_CONNECTIONS && !anyChecking(connections)) checking = null;
      draw();
    },
    onError(error) {
      checking = null;
      status.textContent = `Could not update connection status: ${error.message}`;
      draw();
    },
  });
  async function runCheck(key, request) {
    if (checking) return;
    checking = key;
    status.textContent = "";
    draw();
    poller.pause();
    try {
      const response = await request();
      if (key !== ALL_CONNECTIONS) checking = null;
      poller.update(response);
    } catch (error) {
      if (!split.isConnected) return;
      checking = null;
      status.textContent = error.message;
      draw();
      poller.watch(connections);
    }
  }
  async function checkProvider(id) {
    let failed;
    await runCheck(id, async () => {
      const checks = await Promise.allSettled(entries.get(id).connections.map((conn) => api.probeConnection(conn.id)));
      failed = checks.find((result) => result.status === "rejected");
      return api.connections({ cached: true });
    });
    if (failed && split.isConnected && !status.textContent) status.textContent = failed.reason.message;
  }

  const onDeclarationChange = (next) => { declarations = next; draw(); };
  const declarationName = (item) => providerName(item.id, { displayName: item.display_name }).product;
  const hasCatalogNotice = declarations.error || declarations.startup_warnings?.length;
  if (custom) {
    detail.append(mountDeclarationCatalog(detail, declarations, {
      create: resource === "new", title: "Custom provider",
      matches: resource === "new" ? undefined : (item) => item.id === resource,
      name: declarationName, onChange: onDeclarationChange,
    }));
  } else if (resource === "connection" && connId) {
    editor = openConnectionPeek(detail, [...entries.values()].flatMap((entry) => entry.connections), connId, {
      providerId: selected, displayName: selectedEntry?.displayName, secretNames, setSecretNames, refresh, backHash: back,
    });
  } else if (selectedEntry) {
    const declarationCard = declarationFor(declarations, selected) || hasCatalogNotice
      ? mountDeclarationCatalog(detail, declarations, {
        title: "Offered to children", matches: (item) => canonicalProviderId(item.id) === selected,
        name: declarationName, onChange: onDeclarationChange,
      }) : null;
    pane = renderProviderPane(detail, selectedEntry, {
      declarations: declarationCard, checkProvider, move,
      canMove: (id, direction) => !savingOrder && targetFor(id, direction) !== undefined,
    });
  } else {
    detail.append(selected ? emptyState(`No provider named "${selected}".`) : emptyState("Select a provider."));
  }
  draw();
  if (!selected && list.first() && typeof matchMedia === "function" && matchMedia("(min-width: 960px)").matches) {
    location.replace(providerHash(list.first()));
    return;
  }
  machineRequest.then(([machineResult, toolsResult]) => {
    if (!split.isConnected) return;
    machine = machineResult.value || null;
    machineError = machineResult.reason;
    tools = toolsResult.value?.tools || [];
    draw();
  });
  poller.watch(connections);
  return poller.teardown;
}
