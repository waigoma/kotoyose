import { api } from "../../api.js";
import { anyChecking, connectionPoller } from "../../connection-poll.js";
import { mountDeclarationCatalog } from "../../provider-declarations.js";
import { el, preservingFocus } from "../../dom.js";
import { orderedProviderIds } from "../../provider-ui.js";
import { parseFilterFromQuery, normalizeConnections, loadCollapsedProviders, familyForProvider, PROVIDER_FAMILIES, providersHash, connectionHash, NEW_CONNECTION } from './helpers.js';
import { collectDrivers, groupByProvider, providerSection, providersToolbar, openDriverPeek } from './catalog.js';
import { providerReorder } from './reorder.js';
import { openConnectionPeek } from './connection-peek.js';

export async function renderProviders(main, { config, rest, query, refresh }) {
  const selectedConnId = rest[0] === "connection" ? (rest[1] || null) : null;
  const selectedDriver = rest[0] && rest[0] !== "connection" ? rest[0] : null;
  const filterState = parseFilterFromQuery(query);

  // CLI のバージョン確認を伴う読み取りは、一覧の表示を待たせない。
  const machineRequest = Promise.allSettled([api.machine(), api.tools()]);
  const [connResult, secretResult] = await Promise.allSettled([
    api.connections({ cached: true }),
    api.secrets(),
  ]);
  if (!main.isConnected) return;

  const connResponse = connResult.status === "fulfilled" ? connResult.value : null;
  const secretsList = secretResult.status === "fulfilled"
    ? ((secretResult.value && secretResult.value.secrets) || [])
    : [];
  const secretNames = secretsList.map((s) => s.name);
  const setSecretNames = new Set(secretsList.filter((s) => s.set !== false).map((s) => s.name));

  const latest = {
    connections: normalizeConnections(config, connResponse),
    machine: null,
    machineError: null,
    tools: [],
  };
  const collapsedProviders = loadCollapsedProviders();
  const toolbar = el("div");
  const list = el("div", { class: "families-list" });
  const orderStatus = el("p", { class: "error provider-order-error", role: "alert" });
  const reorder = providerReorder(list, orderStatus);
  let drawn = null;

  /** 内容が変わった場合だけ一覧を描き直す。drag・保存中は false を返して後回しにする。 */
  function draw() {
    const signature = JSON.stringify([latest.connections, latest.machine, latest.tools]);
    if (signature === drawn) return true;
    if (reorder.busy()) return false;
    drawn = signature;
    const { connections, machine, tools } = latest;
    const drivers = collectDrivers(config, machine);
    const entries = groupByProvider(connections, drivers, tools, config, setSecretNames);
    const orderedIds = [...new Set([...reorder.order(), ...orderedProviderIds(entries.keys(), config)])]
      .filter((id) => id !== "print_cli" && !drivers.includes(id));
    const totalAttention = [...entries.values()].reduce((total, entry) =>
      total + entry.connections.filter((conn) => conn.attention.needsAttention).length, 0);
    const visibleIds = orderedIds.filter((id) => {
      const entry = entries.get(id);
      return entry
        && (filterState.family === "all" || familyForProvider(id) === filterState.family)
        && (!filterState.attention || entry.connections.some((conn) => conn.attention.needsAttention));
    });
    reorder.show(orderedIds, visibleIds);
    const sections = visibleIds.map((id) =>
      providerSection(entries.get(id), config, machine, machine !== null, {
        selectedConnId, selectedDriver, filterState, collapsedProviders, reorder,
      }));
    const emptyMessage = !filterState.attention ? "No providers match this filter."
      : anyChecking(connections) ? "Checking connections…" : "No connections need attention.";
    preservingFocus(toolbar, () => toolbar.replaceChildren(providersToolbar(totalAttention, filterState)));
    preservingFocus(list, () => list.replaceChildren(...(sections.length > 0
      ? sections
      : [el("div", { class: "card providers-empty-filter" },
        el("div", { class: "card-body providers-empty-filter-body" },
          el("span", { class: "muted" }, emptyMessage),
          el("a", { class: "btn btn-sm", href: providersHash({ family: filterState.family, attention: false }) }, "Show all")))])));
    return true;
  }

  const machineLoaded = machineRequest.then(([machineResult, toolsResult]) => {
    if (!main.isConnected) return;
    latest.machine = machineResult.status === "fulfilled" ? machineResult.value : null;
    latest.machineError = machineResult.status === "rejected" ? machineResult.reason : null;
    latest.tools = (toolsResult.status === "fulfilled" && toolsResult.value?.tools) || [];
    draw();
  });
  // ドライバーの詳細はマシン情報が本体なので、その場合だけ先に待つ。
  if (selectedDriver !== null) await machineLoaded;
  draw();

  const newConnFilter = { family: filterState.family, attention: filterState.attention };
  if (filterState.family !== "all") {
    const selectedFam = PROVIDER_FAMILIES.find((f) => f.key === filterState.family);
    if (selectedFam && selectedFam.defaultProvider) {
      newConnFilter.provider = selectedFam.defaultProvider;
    }
  }

  let declarations = null;
  try {
    declarations = await api.providerDeclarations();
  } catch (error) {
    declarations = { error: error.message || "Could not load data declarations.", declarations: [] };
  }
  if (!main.isConnected) return;
  const declarationHost = el("div");
  declarationHost.append(mountDeclarationCatalog(declarationHost, declarations));

  let peek = null;
  let refreshing = false;
  const refreshButton = el("button", { class: "btn btn-sm", type: "button" }, "Refresh All");
  const setRefreshing = (value) => {
    refreshing = value;
    refreshButton.disabled = value;
    refreshButton.textContent = value ? "Checking…" : "Refresh All";
  };
  const poller = connectionPoller(main, {
    apply(response) {
      latest.connections = normalizeConnections(config, response);
      peek?.update(latest.connections);
      if (refreshing && !anyChecking(latest.connections)) setRefreshing(false);
      return draw();
    },
    onError(error) {
      setRefreshing(false);
      orderStatus.textContent = `Could not update connection status: ${error.message}`;
    },
  });
  refreshButton.addEventListener("click", async () => {
    setRefreshing(true);
    orderStatus.textContent = "";
    poller.pause();
    try {
      poller.update(await api.refreshAllConnections({ async: true }));
    } catch (error) {
      setRefreshing(false);
      orderStatus.textContent = error.message;
      poller.watch(latest.connections);
    }
  });

  main.append(
    el("header", { class: "page-head" },
      el("div", {},
        el("h1", { class: "page-title" }, "Providers"),
        el("p", { class: "page-sub" },
          "Manage account logins, API keys, and endpoints as Connections, and inspect installed machine drivers.")),
      el("div", { class: "providers-header-actions" }, toolbar, refreshButton,
        el("a", { class: "btn btn-primary", href: connectionHash(NEW_CONNECTION, newConnFilter) }, "New connection"))),
    orderStatus,
    list,
    declarationHost,
  );

  if (selectedConnId !== null) {
    peek = openConnectionPeek(latest.connections, selectedConnId, secretNames, setSecretNames, refresh, filterState);
  } else if (selectedDriver !== null) {
    openDriverPeek(collectDrivers(config, latest.machine), selectedDriver, config, latest.machine, latest.machineError, filterState);
  }
  poller.watch(latest.connections);
  return poller.teardown;
}

export { PROVIDER_TO_FAMILY, PROVIDER_FAMILIES, familyForProvider, providersHash, providerHash, connectionHash, normalizeConnections, connectionAuthBadge, connectionAttention } from './helpers.js';
export { quotaDisplayLabel, renderQuotaRows, quotaSignature, renderCompactQuota } from './quota.js';
export { suggestConnectionId } from './connection-form.js';
