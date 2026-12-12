import { api } from "../../core/api.js";
import { anyChecking, connectionPoller } from "../../core/connection-poll.js";
import { el } from "../../core/dom.js";
import { pageHeader } from "../../components/page.js";
import { emptyState, errorLine } from "../../components/states.js";
import { orderedProviderIds } from "../../components/provider-badges.js";
import { connectionHash, connectionProviderId, providerHash } from "../../components/provider-connections.js";
import { canonicalProviderId, providerName } from "../../components/provider-names.js";
import { declarationCatalogNotices, declarationEditorHash, offeredDeclarations } from "./declarations.js";
import { openDeclarationPane } from "./declaration-editor.js";
import { normalizeConnections, NEW_CONNECTION } from "./helpers.js";
import { declarationProviderId, driverProvider, providerEntries } from "./providers-model.js";
import { providerList } from "./provider-list.js";
import { renderProviderPane } from "./provider-pane.js";
import { openConnectionPane } from "./connection-pane.js";

const PROVIDERS = "#/providers";
const DEFAULT_PROVIDER = "claude";
const ALL_CONNECTIONS = Symbol();
// Module state on purpose: the bump's onPreview sets it just before the hash change re-renders this page, and the next render consumes it.
let pendingPreview;

function redirectFor(rest, query, connections, config, entries) {
  const [id, resource, connId] = rest;
  if (id === "connection" && resource && rest.length === 2) {
    const conn = connections.find((conn) => conn.id === resource);
    const provider = conn ? connectionProviderId(conn, config) : query?.get("provider") || DEFAULT_PROVIDER;
    return connectionHash(resource, provider);
  }
  if (rest.length === 3 && resource === "connection" && connId !== NEW_CONNECTION) {
    const conn = connections.find((conn) => conn.id === connId);
    if (conn) {
      const provider = connectionProviderId(conn, config);
      if (provider !== id) return connectionHash(connId, provider);
    }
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
  const create = custom && resource === "new" && !query?.has("edit");
  const preview = custom && pendingPreview?.hash === location.hash ? pendingPreview.document : undefined;
  pendingPreview = undefined;
  const [connResult, secretResult, declResult] = await Promise.allSettled([
    api.connections({ cached: true }), api.secrets(), api.providerDeclarations(),
  ]);
  if (!main.isConnected) return;

  const secrets = secretResult.value?.secrets || [];
  const setSecretNames = new Set(secrets.filter((secret) => secret.set !== false).map((secret) => secret.name));
  let declarations = declResult.value || { error: declResult.reason?.message || "Could not load data declarations." };
  let connections = normalizeConnections(config, connResult.value);
  let machine = null;
  let machineError = null;
  let tools = [];
  let connectionIds;
  const declarationId = (item) => declarationProviderId(item, connectionIds);
  function collectEntries() {
    connectionIds = new Set(connections.map((conn) => connectionProviderId(conn, config)));
    const declarationsByProvider = new Map();
    for (const item of [...(declarations.bundled || []), ...(declarations.declarations || [])]) {
      const id = declarationId(item);
      if (id) declarationsByProvider.set(id, item);
    }
    return providerEntries(connections, config, declarationsByProvider, machine, tools, setSecretNames);
  }
  let entries = collectEntries();
  const redirect = redirectFor(rest, query, connections, config, entries);
  if (redirect) {
    location.replace(redirect);
    return;
  }

  const editRow = custom && !create
    ? (declarations.declarations || []).find((row) => row.id === resource && row.status !== "invalid")
      || (preview !== undefined ? (declarations.bundled || []).find((row) => row.id === resource) : undefined)
    : undefined;
  const editProvider = editRow && declarationId(editRow);
  const list = providerList(editProvider || selected);
  let order = config.settings?.provider_order || [];
  const ordered = () => orderedProviderIds(entries.keys(), { settings: { provider_order: order } });
  const updateList = () => list.update(ordered().map((id) => entries.get(id)).filter(Boolean));
  updateList();
  if (!selected && list.first() && typeof matchMedia === "function" && matchMedia("(min-width: 960px)").matches) {
    location.replace(providerHash(list.first()));
    return;
  }
  const machineRequest = Promise.allSettled([api.machine(), api.tools()]);

  const selectedEntry = entries.get(selected);
  const providerBack = selected ? providerHash(selected) : PROVIDERS;
  const connectionEditor = resource === "connection" && connId;
  const back = connectionEditor ? providerBack : editProvider ? providerHash(editProvider) : PROVIDERS;
  const backLabel = connectionEditor ? (selectedEntry?.product || providerName(selected).product)
    : entries.get(editProvider)?.product || "Providers";
  const detail = el("section", { class: "entity-detail-pane" },
    selected ? el("a", {
      class: connectionEditor ? "detail-back provider-connection-back" : "detail-back",
      href: back,
    }, `← ${backLabel}`) : null);
  const split = el("div", { class: selected ? "entity-split has-selection" : "entity-split" }, list.node, detail);
  const catalogNotices = el("div", { class: "entity-split-extra provider-catalog-notices" }, declarationCatalogNotices(declarations));
  const status = errorLine();
  status.classList.add("provider-status");
  const checkAll = el("button", { class: "btn btn-sm", type: "button", onclick: () => runCheck(ALL_CONNECTIONS,
    () => api.refreshAllConnections({ async: true })) }, "Check all");
  const actionProvider = editProvider || (!custom && selectedEntry?.id) || DEFAULT_PROVIDER;
  main.classList.add("main--split");
  main.append(pageHeader({
    title: "Providers",
    subtitle: "What runs turns, how it signs in, and what children may install.",
    actions: [checkAll, el("a", { class: "btn btn-primary", href: connectionHash(NEW_CONNECTION, actionProvider) }, "New connection")],
  }), catalogNotices, status, split);
  list.restoreScroll();

  let savingOrder = false;
  let checking = null;
  let pane;
  let editor;
  async function move(id, direction) {
    const target = list.neighbour(id, direction);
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
    entries = collectEntries();
    updateList();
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

  const declarationName = (item) => providerName(declarationId(item), { displayName: item.display_name }).product;
  if (custom) {
    if (create || editRow) {
      openDeclarationPane(detail, {
        row: editRow, preview, back, name: declarationName, templates: create ? declarations.bundled : undefined,
        onSave: (next, id) => {
          const saved = next.declarations?.find((row) => row.id === id);
          location.hash = providerHash(declarationId(saved || { id }));
        },
      });
    } else {
      detail.append(declarations.error
        ? emptyState("Declarations could not be loaded.")
        : emptyState(`No declaration named "${resource}".`));
    }
  } else if (connectionEditor) {
    editor = openConnectionPane(detail, connections, connId, {
      providerId: selected, config, secrets, setSecretNames, refresh, backHash: back,
    });
  } else if (selectedEntry) {
    pane = renderProviderPane(detail, selectedEntry, {
      checkProvider, move,
      canMove: (id, direction) => !savingOrder && list.neighbour(id, direction) !== undefined,
    });
    detail.append(...offeredDeclarations(declarations, {
      matches: (item) => declarationId(item) === selected,
      name: declarationName,
      onChange: (next) => {
        declarations = next;
        draw();
        catalogNotices.replaceChildren(...declarationCatalogNotices(next));
        if (!entries.has(selected)) location.hash = PROVIDERS;
      },
      onPreview: (id, document) => {
        const hash = declarationEditorHash(id);
        pendingPreview = { hash, document };
        location.hash = hash;
      },
    }));
  } else {
    detail.append(selected ? emptyState(`No provider named "${selected}".`) : emptyState("Select a provider."));
  }
  draw();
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
